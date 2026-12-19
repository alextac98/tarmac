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

// RAUC 1.13's legacy JSON omits custom installation handlers. Accept only
// the default installer and the single raw root image in its json-2 output.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    update: Update,
    bundle: Protection,
    images: [Image; 1],
    #[serde(rename = "manifest-hash")]
    _hash: String,
    #[serde(rename = "meta")]
    _meta: serde::de::IgnoredAny,
}
#[derive(Deserialize)]
struct Update {
    compatible: String,
    version: String,
    build: String,
}
#[derive(Deserialize)]
struct Protection {
    format: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Image {
    slot_class: String,
    filename: String,
    checksum: String,
    size: u64,
    hooks: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Pending {
    slot: Slot,
    version: String,
}

fn version(value: &str) -> Result<Version> {
    Version::parse(value).map_err(|_| "Invalid software version.".into())
}

pub fn boot_env(name: &str) -> Result<String> {
    let result = Command::new("/usr/sbin/fw_printenv")
        .args(["-n", name])
        .output()
        .map_err(|_| "Cannot read boot state.")?;
    if !result.status.success() {
        return Err("Cannot read boot state.".into());
    }
    Ok(String::from_utf8_lossy(&result.stdout).trim().into())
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

    pub fn os_reboot_required(&self) -> bool {
        self.run.join("os-writing").exists()
            || self.run.join("os-activating").exists()
            || (self.marker().exists() && self.os_pending().exists())
    }

    pub fn os_unresolved(&self) -> bool {
        // S03trial still reboots an unconfirmed trial if its receipt is lost.
        self.os_pending().try_exists().unwrap_or(true)
            || (self.booted.as_ref().is_some_and(|boot| boot.trial)
                && !self.run.join("os-confirmed").is_file())
    }

    pub fn updates_blocked(&self) -> bool {
        self.run.join("repair").exists() || self.os_unresolved() || self.os_reboot_required()
    }

    pub fn os_enabled(&self) -> bool {
        self.booted.is_some() && self.etc.join("os-ca.pem").is_file() && !self.updates_blocked()
    }

    pub fn prepare_os(&self) -> Result<()> {
        let state = self.state()?;
        if state.development.is_some() {
            return Err("Return to stable apps before updating the OS.".into());
        }
        if !self.os_enabled()
            || (self.bench_bundle().is_none() && !self.data.join("station.conf").is_file())
            || state.pending.is_some()
        {
            return Err("Check OS trust, maintenance Wi-Fi and recovery status.".into());
        }
        Ok(())
    }

    fn validate_bundle(&self, bytes: &[u8]) -> Result<Bundle> {
        let b: Bundle = serde_json::from_slice(bytes).map_err(|_| "Unexpected RAUC manifest.")?;
        let v = version(&b.update.version)?;
        let (app, sequence) = b
            .update
            .build
            .split_once(':')
            .ok_or("Missing app compatibility information.")?;
        let state = self.state()?;
        let image = &b.images[0];
        if b.update.compatible != format!("tarmac-{}-ab1", self.board()?)
            || b.bundle.format != "verity"
            || image.slot_class != "rootfs"
            || !image.hooks.is_empty()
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
                    bundle.update.version
                ));
            }
            if matches!(ops.connected(false)?, Rejoin::Cancelled) || ops.close_cancellation() {
                return Err("Cancelled.".into());
            }
            ops.service("preflight")?;
            ops.status("Writing the inactive OS slot. Keep power connected.");
            // Replace any earlier success before RAUC starts. Power loss or
            // a killed installer can reboot us before an error can be saved.
            let interrupted = format!(
                "OS {} installation did not finish. Retry the update.",
                bundle.update.version
            );
            atomic(&self.data.join("os-result"), interrupted.as_bytes())
                .map_err(|_| "Cannot save OS progress. Check free space.")?;
            // A restarted supervisor must not reuse a slot while a terminated
            // installer is still unwinding its device mapper and loop mounts.
            atomic(&self.run.join("os-writing"), b"1").map_err(|e| e.to_string())?;
            ops.write_slot()
                .map_err(|e| format!("{e} Rebooting to recover the installer."))?;
            fs::remove_file(self.run.join("os-writing")).map_err(|e| e.to_string())?;
            ops.status("Reading back the new OS before activation.");
            check_image(
                File::open(inactive).map_err(|_| "Cannot open the new slot.")?,
                &bundle.images[0],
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
                version: bundle.update.version,
            };
            ops.service("preflight")?;
            atomic(&self.run.join("os-activating"), b"1").map_err(|e| e.to_string())?;
            atomic(&self.os_pending(), &serde_json::to_vec(&pending).unwrap())
                .map_err(|e| e.to_string())?;
            ops.status("Activating the new OS. Keep power connected through reboot.");
            ops.activate()?;
            Ok(format!(
                "Rebooting to test OS {}. Rejoin the hotspot to check the result.",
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

    pub fn boot_status(&self, env: impl Fn(&str) -> Result<String>) -> Result<String> {
        let selected = self.boot()?;
        if self.run.join("repair").exists() {
            return Ok(selected);
        }
        // A damaged receipt or full data partition must not replace the
        // verified app selection. Retain the receipt to block more updates.
        Ok(match self.boot_receipt(env) {
            Ok(message) => message.unwrap_or(selected),
            Err(e) => {
                let warning = format!("Updates paused. Check OS recovery and free space. {e}");
                if selected == "Ready" {
                    warning
                } else {
                    format!("{selected} {warning}")
                }
            }
        })
    }

    fn boot_receipt(&self, env: impl Fn(&str) -> Result<String>) -> Result<Option<String>> {
        let Some(boot) = &self.booted else {
            return Ok(None);
        };
        if boot.trial {
            if self.receipt().is_err() {
                return Ok(Some(
                    "Missing or invalid OS receipt. Keep power connected for automatic recovery."
                        .into(),
                ));
            }
            return Ok(Some("Testing the new OS. Keep power connected.".into()));
        }
        if !self.os_pending().try_exists().map_err(|e| e.to_string())? {
            return Ok(None);
        }
        let pending = self.receipt()?;
        version(&pending.version)?;
        let message = if boot.slot == pending.slot {
            if self.os_version()? != pending.version {
                return Err("OS version disagrees with the receipt.".into());
            }
            format!(
                "OS {} confirmed in slot {}.",
                pending.version,
                boot.slot.name()
            )
        } else {
            // RAUC removes the destination from BOOT_ORDER before writing.
            // Activation restores it first in the order, after setting LEFT.
            let order = env("BOOT_ORDER")?;
            let left = env(&format!("BOOT_{}_LEFT", pending.slot.name()))?;
            if order == boot.slot.name() && matches!(left.as_str(), "0" | "2") {
                format!(
                    "OS {} was not activated. Retry the update.",
                    pending.version
                )
            } else if order != format!("{} {}", pending.slot.name(), boot.slot.name()) {
                return Err("Unexpected OS boot order.".into());
            } else if matches!(left.as_str(), "1" | "2") {
                // U-Boot may have skipped a trial because saveenv failed.
                return Ok(Some(
                    "OS trial still pending. Restart on external power to retry.".into(),
                ));
            } else if left == "0" {
                atomic(&self.data.join("os-failed"), pending.version.as_bytes())
                    .map_err(|e| e.to_string())?;
                format!(
                    "OS {} did not complete. Restored OS {}.",
                    pending.version,
                    self.os_version()?
                )
            } else {
                return Err("Unexpected OS trial count.".into());
            }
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
        let state = self.state()?;
        if !boot.trial
            || boot.slot != pending.slot
            || pending.version != self.os_version()?
            || self.run.join("repair").exists()
            || !self.etc.join("os-ca.pem").is_file()
            || state.committed.is_some()
            || state.development.is_some()
            || state.pending.is_some()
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
        if (!boot.trial || !self.store.os_pending().exists())
            && boot_env(&format!("BOOT_{}_LEFT", boot.slot.name()))? != "3"
        {
            return Err("Running OS has not been confirmed.".into());
        }
        Ok(device)
    }
    fn fetch_os(&self, until: Instant) -> Result<()> {
        serde_json::from_slice::<Result<()>>(&self.worker("fetch-os", None, until)?)
            .map_err(|_| "Invalid OS download response.")?
    }
    fn info(&self) -> Result<Vec<u8>> {
        self.store.rauc(&["info", "--output-format=json-2"], 45)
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
