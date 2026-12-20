// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{
    store::{Result, Store, atomic, limited},
    update::{self, AppAction, Ops, Rejoin},
};
use openssl::{hash::MessageDigest, pkcs5::pbkdf2_hmac, rand::rand_bytes};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tarmac_registry::{BuildCode, Development, Release};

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

pub enum Action {
    App(AppAction),
    System,
}

pub fn reboot() -> Result<()> {
    unsafe { libc::sync() };
    let status = Command::new("/sbin/reboot")
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("Reboot on external power to finish the OS trial.".into())
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub os_version: Option<String>,
    pub os_slot: Option<String>,
    pub os_trusted: bool,
    pub os_preloaded: bool,
    pub os_result: Option<String>,
    pub message: String,
    pub running: Option<String>,
    pub stable: Option<String>,
    pub development: Option<Development>,
    pub restore_pending: bool,
    pub development_trusted: bool,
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
    pub wifi: Mutex<crate::wifi::Wifi>,
}

impl Controller {
    pub fn new(store: Store) -> Self {
        let mut s: Status = limited(&store.data.join("last-check.json"), 4096)
            .ok()
            .and_then(|d| serde_json::from_slice(&d).ok())
            .unwrap_or_default();
        // A development session doesn't survive boot. Its last-check message
        // may still be present long after the first "restored" boot.
        if s.development.is_some() {
            s.message.clear();
        }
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
            wifi: Mutex::default(),
        };
        c.refresh();
        c
    }

    pub fn refresh(&self) {
        let mut s = self.status.lock().unwrap();
        let state = self.store.state().ok();
        s.stable = state
            .as_ref()
            .and_then(|state| self.store.version(state).ok())
            .map(|v| v.to_string());
        let current = fs::read_link(self.store.current()).ok();
        let selected = state
            .as_ref()
            .and_then(|state| state.development.as_ref().or(state.pending.as_ref()))
            .filter(|r| current.as_ref() == Some(&self.store.apps().join(&r.id)));
        s.development = selected.and_then(|r| r.development.clone());
        s.running = selected
            .map(|r| r.version.clone())
            .or_else(|| s.stable.clone());
        if self.store.run.join("repair").exists() {
            s.running = Some("Factory recovery".into())
        }
        s.os_version = self.store.os_version().ok();
        s.os_slot = self.store.booted.as_ref().map(|b| b.slot.name().into());
        let unblocked = !self.store.updates_blocked();
        s.restore_pending = unblocked
            && s.development.is_none()
            && state.as_ref().is_some_and(|s| s.development.is_some());
        let ready =
            unblocked && state.is_some_and(|s| s.pending.is_none() && s.development.is_none());
        s.os_trusted = ready && self.store.os_enabled();
        s.os_preloaded = self.store.bench_bundle().is_some();
        s.os_result = if self.store.os_unresolved() {
            None
        } else {
            fs::read_to_string(self.store.data.join("os-result")).ok()
        };
        s.configured = self.store.data.join("station.conf").is_file();
        s.trusted = ready && self.store.key().is_file();
        s.development_trusted = ready && self.store.development_key().is_file();
    }

    pub(crate) fn operation_lock(&self) -> Result<fs::File> {
        let lock = self.store.lock()?;
        if self.store.run.join("wifi-setup").exists() {
            return Err("Wi-Fi cleanup incomplete. Restart Tarmac before continuing.".into());
        }
        Ok(lock)
    }

    pub fn network(&self, network: Option<Network>) -> Result<()> {
        let _lock = self.operation_lock()?;
        let path = self.store.data.join("station.conf");
        if let Some(n) = network {
            atomic(&path, n.config()?.as_bytes()).map_err(|_| "Could not save Wi-Fi settings.")?;
        } else if path.exists() {
            fs::remove_file(&path)
                .and_then(|_| fs::File::open(&self.store.data)?.sync_all())
                .map_err(|_| "Could not forget network.")?;
        }
        self.wifi.lock().unwrap().reset_test();
        self.refresh();
        Ok(())
    }

    pub fn start_trial(self: &Arc<Self>) -> Result<()> {
        if !self.store.booted.as_ref().is_some_and(|b| b.trial) || !self.store.os_pending().exists()
        {
            return Ok(());
        }
        let lock = self.store.lock()?;
        let this = self.clone();
        {
            let mut s = self.status.lock().unwrap();
            s.busy = true;
            s.finalizing = true;
        }
        thread::Builder::new()
            .name("os-trial".into())
            .spawn(move || {
                let _hold = lock;
                let until = Instant::now() + Duration::from_secs(70);
                thread::sleep(Duration::from_secs(10));
                while Instant::now() < until {
                    if this.service("os-health").is_ok() {
                        thread::sleep(Duration::from_secs(4));
                        if let Ok(msg) = this.store.confirm_os(&*this) {
                            this.status(&msg);
                            this.refresh();
                            let mut s = this.status.lock().unwrap();
                            s.busy = false;
                            s.finalizing = false;
                            return;
                        }
                    }
                    thread::sleep(Duration::from_secs(2));
                }
                this.status("OS health check failed. Rebooting for recovery.");
                let _ = reboot();
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn start(self: &Arc<Self>, action: Action, time: u64) -> Result<()> {
        let os = matches!(action, Action::System);
        let lock = self.operation_lock()?;
        if self.store.marker().exists() {
            return Err("Restart on external power to recover an interrupted session.".into());
        }
        match &action {
            Action::System => self.store.prepare_os()?,
            Action::App(app) => self.store.prepare(&self.store.state()?, app)?,
        }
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
                let result = match action {
                    Action::System => this.store.update_os(&*this),
                    Action::App(app) => this.store.update(&*this, &app),
                };
                this.status(&result.unwrap_or_else(|e| e));
                this.refresh();
                if os && this.store.os_reboot_required() {
                    thread::sleep(Duration::from_secs(3));
                    if let Err(e) = reboot() {
                        this.status(&e);
                    }
                    return;
                }
                let mut s = this.status.lock().unwrap();
                s.busy = false;
                s.finalizing = false;
                s.challenge = None;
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

    pub fn worker(
        &self,
        action: &str,
        build: Option<&BuildCode>,
        until: Instant,
    ) -> Result<Vec<u8>> {
        let result = self.store.run.join("fetch.json");
        let _ = fs::remove_file(&result);
        let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        cmd.arg(action);
        if let Some(code) = build {
            cmd.arg(code.to_string());
        }
        update::kill_with_parent(&mut cmd);
        update::bounded(&mut cmd, until, || self.status.lock().unwrap().cancelled)?;
        let bytes = limited(&result, 4096).map_err(|_| "No registry response.")?;
        Ok(bytes)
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
    fn download(&self, action: &AppAction, until: Instant) -> Result<Release> {
        let bytes = match action {
            AppAction::Check => self.worker("check", None, until)?,
            AppAction::Install => self.worker("fetch", None, until)?,
            AppAction::Development(code) => self.worker("fetch-dev", Some(code), until)?,
            AppAction::Restore => return Err("Return to stable is offline.".into()),
        };
        let release = serde_json::from_slice::<Result<Release>>(&bytes)
            .map_err(|_| "Invalid registry response.")??;
        if matches!(action, AppAction::Check) && self.store.newer(&self.store.state()?, &release)? {
            self.status.lock().unwrap().available = Some(release.version.clone());
        }
        Ok(release)
    }

    fn connected(&self, trial: bool) -> Result<Rejoin> {
        if trial {
            self.refresh();
        }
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
