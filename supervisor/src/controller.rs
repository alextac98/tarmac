// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{
    store::{Result, Store, atomic, limited},
    update::{self, Ops, Rejoin},
};
use openssl::{hash::MessageDigest, pkcs5::pbkdf2_hmac, rand::rand_bytes};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    os::unix::process::CommandExt,
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tarmac_registry::Release;

pub fn nonce() -> Result<String> {
    let mut bytes = [0u8; 32];
    rand_bytes(&mut bytes).map_err(|e| e.to_string())?;
    Ok(hex(&bytes))
}
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    for b in bytes {
        write!(s, "{b:02x}").unwrap()
    }
    s
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Network {
    ssid: String,
    password: String,
}
impl Network {
    pub fn config(&self) -> Result<String> {
        if self.ssid.is_empty()
            || self.ssid.len() > 32
            || self.ssid.chars().any(char::is_control)
            || !(8..=63).contains(&self.password.len())
            || !self.password.bytes().all(|c| (32..=126).contains(&c))
        {
            return Err(
                "Use a 1–32 byte network name and 8–63 printable ASCII password characters.".into(),
            );
        }
        // Both fields are hex: neither shell nor supplicant syntax can be injected.
        let mut psk = [0; 32];
        pbkdf2_hmac(
            self.password.as_bytes(),
            self.ssid.as_bytes(),
            4096,
            MessageDigest::sha1(),
            &mut psk,
        )
        .map_err(|_| "Cannot derive Wi-Fi key.")?;
        Ok(format!(
            "country=US\nctrl_interface=/run/wpa_supplicant\nnetwork={{\n    ssid={}\n    key_mgmt=WPA-PSK\n    proto=RSN\n    psk={}\n}}\n",
            hex(self.ssid.as_bytes()),
            hex(&psk)
        ))
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Status {
    pub message: String,
    pub running: Option<String>,
    pub available: Option<String>,
    pub last_check: Option<u64>,
    pub configured: bool,
    pub trusted: bool,
    pub busy: bool,
    #[serde(default)]
    pub finalizing: bool,
    pub challenge: Option<String>,
    #[serde(skip)]
    pub cancelled: bool,
    #[serde(skip)]
    pub confirmed: Option<Instant>,
}

pub struct Controller {
    pub store: Store,
    pub status: Mutex<Status>,
}

impl Controller {
    pub fn new(store: Store) -> Self {
        let mut s: Status = limited(&store.data.join("last-check.json"), 4096)
            .ok()
            .and_then(|d| serde_json::from_slice(&d).ok())
            .unwrap_or_default();
        if let Ok(line) = fs::read_to_string(store.run.join("status.txt"))
            && (line.trim() != "Ready" || s.message.is_empty())
        {
            s.message = line;
        }
        s.busy = false;
        s.finalizing = false;
        s.challenge = None;
        let c = Self {
            store,
            status: Mutex::new(s),
        };
        c.refresh();
        c
    }

    pub fn refresh(&self) {
        let mut s = self.status.lock().unwrap();
        s.running = self
            .store
            .state()
            .ok()
            .and_then(|state| self.store.version(&state).ok())
            .map(|v| v.to_string());
        if self.store.run.join("repair").exists() {
            s.running = Some("Factory recovery".into())
        }
        s.configured = self.store.data.join("station.conf").is_file();
        s.trusted = self.store.key().is_file() && !self.store.run.join("repair").exists();
    }

    pub fn network(&self, network: Option<Network>) -> Result<()> {
        let _lock = self.store.lock()?;
        let path = self.store.data.join("station.conf");
        if let Some(n) = network {
            atomic(&path, n.config()?.as_bytes()).map_err(|_| "Could not save Wi-Fi settings.")?;
        } else if path.exists() {
            fs::remove_file(&path)
                .and_then(|_| fs::File::open(&self.store.data)?.sync_all())
                .map_err(|_| "Could not forget network.")?;
        }
        self.refresh();
        Ok(())
    }

    pub fn start(self: &Arc<Self>, install: bool, time: u64) -> Result<()> {
        let lock = self.store.lock()?;
        if self.store.marker().exists() {
            return Err("Restart on external power to recover an interrupted session.".into());
        }
        self.store.prepare(&self.store.state()?)?;
        if !(1_735_689_600..4_102_444_800).contains(&time) {
            return Err("Check the date and time on this phone.".into());
        }
        {
            let mut s = self.status.lock().unwrap();
            s.busy = true;
            s.finalizing = false;
            s.cancelled = false;
            s.available = None;
            s.challenge = None;
            s.last_check = Some(time);
            s.message = "Starting maintenance…".into();
        }
        let this = self.clone();
        thread::Builder::new()
            .name("maintenance".into())
            .spawn(move || {
                let _hold = lock;
                // Give the caller a chance to receive the HTTP acceptance response.
                thread::sleep(Duration::from_millis(750));
                let result = this.store.update(&*this, install);
                this.status(&result.unwrap_or_else(|e| e));
                this.refresh();
                let mut s = this.status.lock().unwrap();
                s.busy = false;
                s.finalizing = false;
                s.challenge = None;
                if install {
                    s.available = None;
                }
                if let Ok(bytes) = serde_json::to_vec(&*s) {
                    let _ = atomic(&this.store.data.join("last-check.json"), &bytes);
                }
            })
            .map_err(|_| {
                self.status.lock().unwrap().busy = false;
                "Cannot start maintenance.".to_string()
            })?;
        Ok(())
    }

    pub fn cancel(&self) -> Result<()> {
        let mut s = self.status.lock().unwrap();
        if !s.busy || s.finalizing {
            return Err("No cancellable update in progress.".into());
        }
        s.cancelled = true;
        Ok(())
    }

    pub fn confirm(&self, challenge: &str) -> Result<()> {
        let mut s = self.status.lock().unwrap();
        if s.challenge.as_deref() != Some(challenge) {
            return Err("Expired maintenance challenge.".into());
        }
        s.confirmed = Some(Instant::now());
        Ok(())
    }
}

impl Ops for Controller {
    fn cancelled(&self) -> bool {
        self.status.lock().unwrap().cancelled
    }
    fn close_cancellation(&self) -> bool {
        let mut s = self.status.lock().unwrap();
        s.finalizing = true;
        s.cancelled
    }
    fn set_time(&self) -> Result<()> {
        let time = self
            .status
            .lock()
            .unwrap()
            .last_check
            .ok_or("Missing owner timestamp.")?;
        let clock = libc::timespec {
            tv_sec: time as _,
            tv_nsec: 0,
        };
        // This clock is supplied by the authenticated owner. Normal TLS validation stays enabled.
        if unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &clock) } != 0 {
            return Err("Could not set the system clock.".into());
        }
        Ok(())
    }
    fn status(&self, message: &str) {
        self.status.lock().unwrap().message = message.to_string();
        let _ = atomic(&self.store.run.join("status.txt"), message.as_bytes());
    }
    fn service(&self, action: &str) -> Result<()> {
        update::service(action)
    }
    fn self_test(&self, dir: &Path) -> Result<()> {
        update::self_test(dir)
    }
    fn download(&self, install: bool, until: Instant) -> Result<Release> {
        let result = self.store.run.join("fetch.json");
        let _ = fs::remove_file(&result);
        let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        cmd.arg(if install { "fetch" } else { "check" });
        // A restarted supervisor may immediately reuse staging. Terminate the
        // writer if its parent disappears, including a death before prctl.
        let parent = std::process::id() as libc::pid_t;
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::ECHILD));
                }
                Ok(())
            });
        }
        update::bounded(&mut cmd, until, || self.status.lock().unwrap().cancelled)?;
        let bytes = limited(&result, 4096).map_err(|_| "No registry response.")?;
        let release = serde_json::from_slice::<Result<Release>>(&bytes)
            .map_err(|_| "Invalid registry response.")??;
        if self.store.newer(&self.store.state()?, &release)? {
            self.status.lock().unwrap().available = Some(release.version.clone());
        }
        Ok(release)
    }

    fn connected(&self, trial: bool) -> Result<Rejoin> {
        let challenge = nonce()?;
        {
            let mut s = self.status.lock().unwrap();
            s.challenge = Some(challenge);
            s.confirmed = None;
        }
        let start = Instant::now();
        let timeout = Duration::from_secs(if trial { 60 } else { 120 });
        let result = loop {
            let (connected, cancelled) = {
                let s = self.status.lock().unwrap();
                (
                    s.confirmed
                        .is_some_and(|at| at.elapsed() < Duration::from_secs(10)),
                    s.cancelled,
                )
            };
            if cancelled {
                break Ok(Rejoin::Cancelled);
            }
            if start.elapsed() >= timeout {
                break Err(if trial {
                    "Health or client check timed out."
                } else {
                    "Owner did not reconnect. Update skipped."
                }
                .to_string());
            }
            if connected
                && (!trial
                    || (start.elapsed() >= Duration::from_secs(8)
                        && self.service("health").is_ok()))
            {
                break Ok(Rejoin::Confirmed);
            }
            thread::sleep(Duration::from_secs(1));
        };
        self.status.lock().unwrap().challenge = None;
        result
    }
}
