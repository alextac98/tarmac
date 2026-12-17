// SPDX-License-Identifier: GPL-3.0-or-later
//! One signed SquashFS per OS slot. The bootloader is the authority on which
//! slot will run. The persistent receipt is for trial identity and feedback.
use crate::{
    store::{Result, Store, atomic, limited},
    update::{self, Ops, Rejoin},
};
use openssl::hash::{Hasher, MessageDigest};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Debug, PartialEq, Eq, Clone, Copy, Serialize, Deserialize)]
pub enum Slot {
    A,
    B,
}
impl Slot {
    pub fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Boot {
    pub slot: Slot,
    pub trial: bool,
    root: String,
}

impl Boot {
    pub fn parse(args: &str) -> Option<Self> {
        let arg = |name: &str| {
            let mut values = args
                .split_ascii_whitespace()
                .filter_map(|s| s.strip_prefix(name));
            let first = values.next()?;
            values.next().is_none().then_some(first)
        };
        Some(Self {
            slot: match arg("rauc.slot=")? {
                "A" => Slot::A,
                "B" => Slot::B,
                _ => return None,
            },
            trial: match arg("tarmac.boot=")? {
                "trial" => true,
                "stable" => false,
                _ => return None,
            },
            root: arg("root=")?.into(),
        })
    }

    // Refuse conflicting boot arguments, changed partition numbering or a
    // mounted destination before running any RAUC command that can write.
    fn inactive(&self) -> Result<PathBuf> {
        let config = fs::read_to_string("/etc/rauc/system.conf")
            .map_err(|_| "Missing slot configuration.")?;
        let device = |slot: Slot| -> Result<PathBuf> {
            let name = format!("bootname={}", slot.name());
            config
                .split('[')
                .find(|group| group.lines().any(|l| l == name))
                .and_then(|g| g.lines().find_map(|l| l.strip_prefix("device=")))
                .map(PathBuf::from)
                .ok_or("Missing OS slot.".into())
        };
        let active = device(self.slot)?;
        let inactive = device(self.slot.other())?;
        let block = |path: &Path| {
            fs::metadata(path)
                .ok()
                .filter(|m| m.file_type().is_block_device())
                .map(|m| m.rdev())
                .ok_or("OS block device unavailable.")
        };
        let dest = block(&inactive)?;
        let mounts =
            fs::read_to_string("/proc/self/mountinfo").map_err(|_| "Cannot inspect mounts.")?;
        let dev = format!("{}:{}", libc::major(dest), libc::minor(dest));
        if active != Path::new(&self.root)
            || block(&active)? != fs::metadata("/").map_err(|_| "Missing root.")?.dev()
            || mounts
                .lines()
                .any(|l| l.split_whitespace().nth(2) == Some(&dev))
        {
            return Err("OS slot mismatch or destination in use.".into());
        }
        Ok(inactive)
    }
}

#[derive(Deserialize)]
struct Bundle {
    compatible: String,
    version: String,
    build: String,
    format: String,
    hooks: Vec<String>,
    images: [Images; 1],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Images {
    rootfs: Image,
}
#[derive(Deserialize)]
struct Image {
    filename: String,
    checksum: String,
    size: u64,
    hooks: Vec<String>,
    variant: Option<String>,
    artifact: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Pending {
    slot: Slot,
    version: String,
}

fn version(value: &str) -> Result<Version> {
    Version::parse(value).map_err(|_| "Invalid software version.".into())
}

fn check_image(mut file: File, image: &Image) -> Result<()> {
    let mut hash =
        Hasher::new(MessageDigest::sha256()).map_err(|_| "Cannot initialize verification.")?;
    let size = io::copy(&mut (&mut file).take(image.size), &mut hash)
        .map_err(|_| "Cannot read back OS slot.")?;
    let digest = hash.finish().map_err(|_| "Cannot verify OS slot.")?;
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    if size != image.size || hex != image.checksum {
        return Err("OS readback failed. The running slot is unchanged.".into());
    }
    Ok(())
}

impl Store {
    pub fn os_version(&self) -> Result<String> {
        fs::read_to_string(self.etc.join("os-version"))
            .map(|s| s.trim().into())
            .map_err(|_| "No OS version.".into())
    }

    pub fn board(&self) -> Result<String> {
        fs::read_to_string(self.etc.join("board"))
            .map(|s| s.trim().into())
            .map_err(|_| "No board identifier.".into())
    }

    pub fn os_pending(&self) -> PathBuf {
        self.data.join("os-pending.json")
    }
    pub fn bundle(&self) -> PathBuf {
        self.data.join("os.raucb")
    }

    // Only an image builder can opt into a preloaded bench trial. Never
    // select an unsigned source path from HTTP, FAT, or the data partition.
    pub fn bench_bundle(&self) -> Option<PathBuf> {
        let path = self.etc.join("bench.raucb");
        path.is_file().then_some(path)
    }

    fn receipt(&self) -> Result<Pending> {
        limited(&self.os_pending(), 4096)
            .ok()
            .and_then(|d| serde_json::from_slice(&d).ok())
            .ok_or("Missing or invalid OS receipt.".into())
    }

    pub fn os_enabled(&self) -> bool {
        self.booted.is_some()
            && self.etc.join("os-ca.pem").is_file()
            && !self.run.join("repair").exists()
            && !self.os_pending().exists()
            && !self.run.join("os-activating").exists()
    }

    pub fn prepare_os(&self) -> Result<()> {
        if !self.os_enabled()
            || (self.bench_bundle().is_none() && !self.data.join("station.conf").is_file())
            || self.state()?.pending.is_some()
        {
            return Err("Check OS trust, maintenance Wi-Fi and recovery status.".into());
        }
        Ok(())
    }

    fn validate_bundle(&self, bytes: &[u8]) -> Result<Bundle> {
        let b: Bundle = serde_json::from_slice(bytes).map_err(|_| "Unexpected RAUC manifest.")?;
        let v = version(&b.version)?;
        let (app, sequence) = b
            .build
            .split_once(':')
            .ok_or("Missing app compatibility information.")?;
        let state = self.state()?;
        let image = &b.images[0].rootfs;
        if b.compatible != format!("tarmac-{}-ab1", self.board()?)
            || b.format != "verity"
            || !b.hooks.is_empty()
            || !image.hooks.is_empty()
            || image.variant.is_some()
            || image.artifact.is_some()
            || image.filename != "rootfs.squashfs"
            || !(1..=128 * 1024 * 1024).contains(&image.size)
            || image.checksum.len() != 64
        {
            return Err("Unexpected OS image or board.".into());
        }
        if !v.pre.is_empty()
            || !v.build.is_empty()
            || v.cmp_precedence(&version(&self.os_version()?)?).is_le()
            || version(app)?.cmp_precedence(&self.version(&state)?).is_lt()
            || sequence
                .parse::<u64>()
                .map_err(|_| "Invalid app sequence.")?
                < self.floor(&state)?
        {
            return Err("No newer compatible OS. Both OS and app versions are protected.".into());
        }
        if self.data.join("os-failed").exists() {
            let failed = fs::read_to_string(self.data.join("os-failed"))
                .map_err(|_| "Cannot read OS recovery record.")?;
            if v <= version(failed.trim())? {
                return Err("This OS failed its boot trial. Wait for a newer release.".into());
            }
        }
        Ok(b)
    }

    fn rauc(&self, args: &[&str], seconds: u64) -> Result<Vec<u8>> {
        let log = self.run.join("rauc.out");
        let output = File::create(&log).map_err(|_| "Cannot capture RAUC result.")?;
        let mut command = Command::new("/usr/bin/rauc");
        command
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .args(args)
            .stdout(Stdio::from(output));
        if args[0] == "install" || args[0] == "info" {
            command.arg(self.bench_bundle().unwrap_or_else(|| self.bundle()));
        }
        update::kill_with_parent(&mut command);
        update::bounded(
            &mut command,
            Instant::now() + Duration::from_secs(seconds),
            || false,
        )
        .map_err(|e| format!("RAUC {} failed. {e}", args[0]))?;
        if args[0] == "info" {
            limited(&log, 65536).map_err(|_| "Invalid RAUC response.".into())
        } else {
            Ok(vec![])
        }
    }

    /// Executed under the maintenance lock. The network is down and the
    /// authenticated owner has rejoined before any slot is written.
    pub fn update_os(&self, ops: &impl SystemOps) -> Result<String> {
        self.prepare_os()?;
        let boot = self.booted.as_ref().ok_or("Unknown boot slot.")?;
        let inactive = ops.destination(boot)?;
        let marker = self.run.join("os-update");
        atomic(&marker, b"1").map_err(|e| e.to_string())?;
        atomic(&self.marker(), b"1").map_err(|e| e.to_string())?;
        let result = (|| {
            ops.service("enter").map_err(|_| {
                "Maintenance unavailable. Use external power, unplug USB data and end projection."
            })?;
            if ops.cancelled() {
                return Err("Cancelled.".into());
            }
            ops.set_time()?;
            if self.bundle().try_exists().map_err(|e| e.to_string())? {
                fs::remove_file(self.bundle())
                    .map_err(|_| "Cannot clear incomplete OS download.")?;
            }
            let bench = self.bench_bundle().is_some();
            if !bench {
                ops.status("Downloading the signed OS. Rejoin the hotspot when it returns.");
                let until = Instant::now() + Duration::from_secs(260);
                let download = ops.service("online").and_then(|_| ops.fetch_os(until));
                ops.service("offline")?;
                download?;
            }
            if ops.cancelled() {
                return Err("Cancelled.".into());
            }
            ops.status("Verifying the OS signature and board.");
            let info = ops.info().map_err(|_| {
                "OS verification failed. Check the phone clock and the release signing certificate."
            })?;
            let bundle = self.validate_bundle(&info)?;
            if bench {
                ops.status("Confirming the owner connection for the bench update.");
            } else {
                ops.status(&format!(
                    "Reconnect to install OS {} and reboot.",
                    bundle.version
                ));
            }
            if matches!(ops.connected(false)?, Rejoin::Cancelled) || ops.close_cancellation() {
                return Err("Cancelled.".into());
            }
            ops.service("preflight")?;
            ops.status("Writing the inactive OS slot. Keep power connected.");
            // A restarted supervisor must not reuse a slot while a terminated
            // installer is still unwinding its device mapper and loop mounts.
            atomic(&self.run.join("os-writing"), b"1").map_err(|e| e.to_string())?;
            let write = ops.write_slot();
            fs::remove_file(self.run.join("os-writing")).map_err(|e| e.to_string())?;
            write?;
            ops.status("Reading back the new OS before activation.");
            check_image(
                File::open(inactive).map_err(|_| "Cannot open the new slot.")?,
                &bundle.images[0].rootfs,
            )?;
            let next = boot.slot.other();
            // Discard only the replaced slot's app overrides. The fallback
            // slot retains its exact working generation and replay floor.
            let retired = self.slot_dir(next);
            if retired.try_exists().map_err(|e| e.to_string())? {
                fs::remove_dir_all(retired).map_err(|_| "Cannot retire old slot state.")?;
            }
            let pending = Pending {
                slot: next,
                version: bundle.version,
            };
            ops.service("preflight")?;
            atomic(&self.run.join("os-activating"), b"1").map_err(|e| e.to_string())?;
            atomic(&self.os_pending(), &serde_json::to_vec(&pending).unwrap())
                .map_err(|e| e.to_string())?;
            ops.status("Activating the new OS. Keep power connected through reboot.");
            ops.activate()?;
            Ok(format!(
                "Rebooting to test OS {}. Rejoin the hotspot and sign in again.",
                pending.version
            ))
        })();
        let _ = fs::remove_file(self.bundle());
        // Even if the activation command died just after saving BOOT_ORDER,
        // a cold boot is the only reliable way to resolve the transaction.
        if self.os_pending().exists() || self.run.join("os-writing").exists() {
            return result;
        }
        let _ = fs::remove_file(self.run.join("os-activating"));
        ops.service("leave")?;
        fs::remove_file(self.marker()).map_err(|e| e.to_string())?;
        let _ = fs::remove_file(marker);
        result
    }

    pub fn boot_receipt(&self) -> Result<Option<String>> {
        let Some(boot) = &self.booted else {
            return Ok(None);
        };
        if boot.trial {
            return Ok(Some("Testing the new OS. Keep power connected.".into()));
        }
        if !self.os_pending().try_exists().map_err(|e| e.to_string())? {
            return Ok(None);
        }
        let pending = self.receipt()?;
        let message = if boot.slot == pending.slot && self.os_version()? == pending.version {
            format!("OS {} confirmed.", pending.version)
        } else {
            atomic(&self.data.join("os-failed"), pending.version.as_bytes())
                .map_err(|e| e.to_string())?;
            format!(
                "OS {} did not complete. Restored OS {}.",
                pending.version,
                self.os_version()?
            )
        };
        self.complete_os(&message)?;
        Ok(Some(message))
    }

    fn complete_os(&self, message: &str) -> Result<()> {
        atomic(&self.data.join("os-result"), message.as_bytes()).map_err(|e| e.to_string())?;
        fs::remove_file(self.os_pending())
            .and_then(|_| File::open(&self.data)?.sync_all())
            .map_err(|e| e.to_string())
    }

    pub fn confirm_os(&self, ops: &impl SystemOps) -> Result<String> {
        let boot = self.booted.as_ref().ok_or("Missing trial slot.")?;
        let pending = self.receipt()?;
        if !boot.trial
            || boot.slot != pending.slot
            || pending.version != self.os_version()?
            || self.run.join("repair").exists()
            || !self.etc.join("os-ca.pem").is_file()
            || self.state()?.committed.is_some()
        {
            return Err("OS trial does not match the staged release.".into());
        }
        ops.destination(boot)?;
        ops.service("os-health")?;
        ops.mark_good()?;
        let msg = format!(
            "OS {} confirmed in slot {}.",
            pending.version,
            boot.slot.name()
        );
        atomic(&self.run.join("os-confirmed"), b"1").map_err(|e| e.to_string())?;
        self.complete_os(&msg)?;
        Ok(msg)
    }
}

pub trait SystemOps: Ops {
    fn destination(&self, boot: &Boot) -> Result<PathBuf>;
    fn fetch_os(&self, until: Instant) -> Result<()>;
    fn info(&self) -> Result<Vec<u8>>;
    fn write_slot(&self) -> Result<()>;
    fn activate(&self) -> Result<()>;
    fn mark_good(&self) -> Result<()>;
}

impl SystemOps for crate::Controller {
    fn destination(&self, boot: &Boot) -> Result<PathBuf> {
        let device = boot.inactive()?;
        if !boot.trial || !self.store.os_pending().exists() {
            let result = Command::new("/usr/sbin/fw_printenv")
                .args(["-n", &format!("BOOT_{}_LEFT", boot.slot.name())])
                .output()
                .map_err(|_| "Cannot read boot state.")?;
            if !result.status.success() || result.stdout.trim_ascii() != b"3" {
                return Err("Running OS has not been confirmed.".into());
            }
        }
        Ok(device)
    }
    fn fetch_os(&self, until: Instant) -> Result<()> {
        serde_json::from_slice::<Result<()>>(&self.worker("fetch-os", until)?)
            .map_err(|_| "Invalid OS download response.")?
    }
    fn info(&self) -> Result<Vec<u8>> {
        self.store.rauc(&["info", "--output-format=json"], 45)
    }
    fn write_slot(&self) -> Result<()> {
        self.store.rauc(&["install"], 180).map(|_| ())
    }
    fn activate(&self) -> Result<()> {
        self.store
            .rauc(&["status", "mark-active", "other"], 15)
            .map(|_| ())
    }
    fn mark_good(&self) -> Result<()> {
        self.store.rauc(&["status", "mark-good", "booted"], 15)?;
        // Hand back the inherited BCM watchdog only after durable confirmation.
        fs::write("/dev/watchdog0", b"V").map_err(|_| "Cannot release trial watchdog.".into())
    }
}
