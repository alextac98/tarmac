// SPDX-License-Identifier: GPL-3.0-or-later
use crate::store::{Result, State, Store, atomic};
use std::{
    fs,
    os::fd::AsRawFd,
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tarmac_registry::{BuildCode, Release};

pub enum AppAction {
    Check,
    Install,
    Development(BuildCode),
    Restore,
}

impl AppAction {
    pub fn stages(&self) -> bool {
        matches!(self, Self::Install | Self::Development(_))
    }
}

pub enum Rejoin {
    Confirmed,
    Cancelled,
}

/// No URLs, executable names, service actions or filesystem paths come from HTTP.
pub trait Ops {
    fn set_time(&self) -> Result<()>;
    fn cancelled(&self) -> bool;
    /// Stop accepting cancellations and return whether one was already accepted.
    fn close_cancellation(&self) -> bool;
    fn status(&self, message: &str);
    fn service(&self, action: &str) -> Result<()>;
    fn download(&self, action: &AppAction, until: Instant) -> Result<Release>;
    fn connected(&self, trial: bool) -> Result<Rejoin>;
    fn self_test(&self, dir: &Path) -> Result<()>;
}

impl Store {
    pub fn update(&self, ops: &impl Ops, action: &AppAction) -> Result<String> {
        let state = self.state()?;
        self.prepare(&state, action)?;

        atomic(&self.marker(), b"1").map_err(|e| e.to_string())?;
        let mut result = self.with_exclusive_radio(ops, state, action);
        // Checks and early exits can reach cleanup without a trial.
        if ops.close_cancellation() && result.is_ok() {
            result = Err("Cancelled.".into());
        }
        // A rollback stop can fail before creating apps-stopped. The trial
        // journal still requires recovery. If the retry fails, leave the
        // marker and watchdog armed for supervisor restart or cold boot.
        let pending = action.stages() && result.is_err() && self.state()?.pending.is_some();
        if pending || self.run.join("apps-stopped").exists() {
            ops.service("stop")?;
            let recovery = self.boot()?;
            ops.service("start")?;
            if pending {
                result = Err(recovery);
            }
        }
        let left = ops.service("leave");
        if left.is_ok() {
            fs::remove_file(self.marker()).map_err(|e| e.to_string())?;
        }
        if action.stages() {
            let _ = fs::remove_dir_all(self.staging());
        }
        left.map_err(|_| {
            "Hotspot recovery failed. Reboot with the data cable disconnected.".to_string()
        })?;
        result
    }

    fn with_exclusive_radio(
        &self,
        ops: &impl Ops,
        mut state: State,
        action: &AppAction,
    ) -> Result<String> {
        ops.service("enter").map_err(
            |_| "Maintenance unavailable. Use external power, unplug USB data and end projection.",
        )?;
        if ops.cancelled() {
            return Err("Cancelled.".into());
        }
        if matches!(action, AppAction::Restore) {
            return self.restore(ops, &state);
        }
        ops.set_time()?;
        if action.stages() {
            self.begin_staging(&state)?;
        }
        ops.status("Connecting to maintenance Wi-Fi…");
        // Reserve the full 30-second offline action plus five seconds of
        // scheduling margin before the 120-second station watchdog fires.
        let until = Instant::now() + Duration::from_secs(85);
        let result = ops.service("online").and_then(|_| {
            ops.status(if action.stages() {
                "Checking and downloading signed release…"
            } else {
                "Checking stable channel…"
            });
            ops.download(action, until)
        });
        ops.status("Restoring the Tarmac hotspot…");
        ops.service("offline")?;
        let release = result?;
        if !self.eligible(&state, action, &release)? {
            return Ok("Already up to date.".into());
        }
        if !action.stages() {
            return Ok(format!("Version {} is available.", release.version));
        }
        let dir = self.finish_staging(&release)?;
        ops.status("Reconnect to the Tarmac hotspot to continue.");
        if matches!(ops.connected(false)?, Rejoin::Cancelled) || ops.cancelled() {
            return Err("Cancelled.".into());
        }
        ops.status("Testing the signed applications…");
        if let Err(err) = ops.self_test(&dir) {
            state.quarantine(release);
            self.save(&state)?;
            return Err(err);
        }
        if ops.cancelled() {
            return Err("Cancelled.".into());
        }
        self.trial(ops, state, release, &dir)
    }

    /// A local return never associates, downloads, or reactivates development
    /// on failure. Boot uses this same verified stable target after power loss.
    fn restore(&self, ops: &impl Ops, state: &State) -> Result<String> {
        ops.status("Confirming the owner connection to return to stable apps…");
        if matches!(ops.connected(false)?, Rejoin::Cancelled) || ops.close_cancellation() {
            return Err("Cancelled.".into());
        }
        let stable = self.target(state.committed.as_ref())?;
        ops.service("preflight")?;
        ops.status("Restoring stable apps…");
        ops.service("stop")?;
        self.select(&stable)?;
        let saved = self.save(&State {
            development: None,
            ..state.clone()
        });
        ops.service("start")?;
        saved.map_err(|e| format!("Stable apps selected. Check storage. {e}"))?;
        ops.status("Checking stable services and owner connection…");
        ops.connected(true)
            .map_err(|e| format!("Stable apps selected. {e}"))?;
        Ok(format!("Restored stable apps {}.", self.version(state)?))
    }

    fn trial(
        &self,
        ops: &impl Ops,
        mut state: State,
        release: Release,
        dir: &Path,
    ) -> Result<String> {
        let previous = self.target(state.committed.as_ref())?;
        ops.service("preflight")?;
        self.save(&State {
            pending: Some(release.clone()),
            ..state.clone()
        })?;
        ops.status("Starting trial. Keep the device powered.");
        let health = (|| -> Result<Rejoin> {
            ops.service("stop")?;
            self.select(dir)?;
            ops.service("start")?;
            ops.status("Checking services and owner connection…");
            ops.connected(true)
        })();
        // Freeze before commit or rollback. A real failure takes precedence
        // even if the owner pressed Cancel while a service was starting.
        let requested = ops.close_cancellation();
        let cancelled = match &health {
            Ok(Rejoin::Confirmed) => requested,
            Ok(Rejoin::Cancelled) => true,
            Err(_) => false,
        };
        let attempt = health.and_then(|_| {
            if cancelled {
                return Err("Cancelled.".into());
            }
            let mut next = state.clone();
            if release.development.is_some() {
                next.development = Some(release.clone());
            } else {
                next.previous = next.committed.replace(release.clone());
                next.failed = None;
            }
            self.save(&next)
        });
        if let Err(error) = attempt {
            ops.status("Restoring the previous version…");
            ops.service("stop")?;
            self.select(&previous)?;
            ops.service("start")?;
            if !cancelled {
                state.quarantine(release);
            }
            self.save(&state)?;
            return Err(format!("Previous version restored. {error}"));
        }
        if let Some(dev) = release.development {
            Ok(format!(
                "Testing PR #{} until you return to stable or reboot.",
                dev.pr
            ))
        } else {
            Ok(format!("Installed version {}.", release.version))
        }
    }

    // An unexpected supervisor exit leaves a runtime marker. Reconcile before
    // exposing the listener again, even if the device itself never rebooted.
    pub fn resume(&self, ops: &impl Ops) -> Result<()> {
        if self.run.join("wifi-setup").exists() {
            let _lock = self.lock()?;
            // The helper serializes against a surviving shell. If cleanup
            // fails, keep HTTPS available to explain how to recover.
            if let Err(err) = ops.service("wifi-cleanup") {
                eprintln!("Wi-Fi recovery failed: {err}");
            }
        }
        if !self.marker().try_exists().map_err(|e| e.to_string())? {
            return Ok(());
        }
        let _lock = self.lock()?;
        let _ = fs::remove_file(self.run.join("os-update"));
        let _ = fs::remove_file(self.bundle());
        if !["entered", "station", "apps-stopped"]
            .iter()
            .any(|p| self.run.join(p).exists())
            && self.state().is_ok_and(|s| s.pending.is_none())
        {
            return fs::remove_file(self.marker()).map_err(|e| e.to_string());
        }
        ops.service("offline")?;
        ops.service("stop")?;
        let msg = self.boot()?;
        ops.service("start")?;
        ops.service("leave")?;
        fs::remove_file(self.marker()).map_err(|e| e.to_string())?;
        ops.status(&msg);
        Ok(())
    }

    /// Check the requested channel both before downloading any executables
    /// and when accepting the worker's reply.
    pub fn eligible(&self, state: &State, action: &AppAction, release: &Release) -> Result<bool> {
        match action {
            AppAction::Check | AppAction::Install => self.newer(state, release),
            AppAction::Development(code) => {
                if release.development.as_ref() != Some(&code.source) || release.sequence != 0 {
                    return Err("Unexpected development build.".into());
                }
                if state.failed_development.as_ref() == Some(&release.id) {
                    return Err("This development build failed a previous trial.".into());
                }
                Ok(true)
            }
            AppAction::Restore => Err("Return to stable is offline.".into()),
        }
    }

    /// Short-lived child so the parent can enforce a single hard deadline for
    /// association, token, registry, redirects and all layer requests.
    pub fn fetch(&self, action: &AppAction) -> Result<Release> {
        let state = self.state()?;
        let candidate = match action {
            AppAction::Development(code) => {
                tarmac_registry::check_development(&self.development_key(), code)?
            }
            AppAction::Check | AppAction::Install => {
                tarmac_registry::check(&self.key(), self.floor(&state)?)?
            }
            AppAction::Restore => return Err("Return to stable is offline.".into()),
        };
        let release = candidate.release().clone();
        if self.eligible(&state, action, &release)? && action.stages() {
            candidate.stage(&self.staging())?;
        }
        Ok(release)
    }
}

pub fn kill_with_parent(cmd: &mut Command) {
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
}

pub fn bounded(cmd: &mut Command, until: Instant, mut cancel: impl FnMut() -> bool) -> Result<()> {
    if Instant::now() >= until {
        return Err("Operation timed out.".into());
    }
    let mut child = cmd
        .process_group(0)
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return if status.success() {
                Ok(())
            } else {
                Err(format!("Process ended with {status}"))
            };
        }
        let cancelled = cancel();
        if cancelled || Instant::now() >= until {
            // The leader is still unreaped so its group id cannot be recycled.
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
            let _ = child.wait();
            return Err(if cancelled {
                "Cancelled."
            } else {
                "Operation timed out."
            }
            .into());
        }
        thread::sleep(Duration::from_millis(80));
    }
}

pub fn service(action: &str) -> Result<()> {
    let secs = match action {
        "wifi-scan" => 25,
        "wifi-test" => 55,
        "online" => 48,
        "offline" | "leave" | "wifi-cleanup" => 30,
        "enter" | "stop" | "start" => 15,
        "health" | "preflight" => 4,
        "os-health" => 9,
        _ => return Err("Unknown system operation.".into()),
    };
    let mut cmd = Command::new("/usr/sbin/tarmac-services");
    cmd.arg(action)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .stdout(Stdio::null());
    bounded(&mut cmd, Instant::now() + Duration::from_secs(secs), || {
        false
    })
    .map_err(|e| format!("Service {action} failed. {e}"))
}

pub fn self_test(dir: &Path) -> Result<()> {
    for bin in ["tarmac-settings", "tarmac-dashboard", "catplay-aa-rx"] {
        // Use an already opened file, so the child need not traverse private /data.
        let file = fs::File::open(dir.join(bin)).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(format!("/proc/self/fd/{}", file.as_raw_fd()));
        cmd.env_clear()
            .env("PATH", "/usr/bin:/bin")
            .current_dir("/")
            .arg("--self-test")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // Only async-signal-safe calls between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setgroups(0, std::ptr::null()) != 0
                    || libc::setgid(65534) != 0
                    || libc::setuid(65534) != 0
                    || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        bounded(&mut cmd, Instant::now() + Duration::from_secs(12), || false)
            .map_err(|_| format!("{bin} failed its self-test."))?;
    }
    Ok(())
}
