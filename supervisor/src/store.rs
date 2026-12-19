// SPDX-License-Identifier: GPL-3.0-or-later
//! Exactly one durable record selects a complete, signed application generation.
//! The runtime pointer is on tmpfs and never decides what to boot.
use crate::update::AppAction;
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
};
use tarmac_registry::Release;

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone)]
pub struct Store {
    pub booted: Option<crate::os::Boot>,
    pub data: PathBuf,
    pub run: PathBuf,
    pub etc: PathBuf,
    pub factory: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub committed: Option<Release>,
    pub previous: Option<Release>,
    pub pending: Option<Release>,
    pub failed: Option<String>,
    // A successful development trial is active only until the next boot.
    // Neither field participates in stable selection or replay protection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub development: Option<Release>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed_development: Option<String>,
}

impl State {
    fn releases(&self) -> impl Iterator<Item = &Release> {
        self.committed
            .iter()
            .chain(&self.previous)
            .chain(&self.pending)
            .chain(&self.development)
    }

    pub fn quarantine(&mut self, release: Release) {
        if release.development.is_some() {
            self.failed_development = Some(release.id);
        } else {
            self.failed = Some(release.id);
        }
    }
}

pub fn atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().unwrap();
    let tmp = parent.join(format!(
        ".{}.new",
        path.file_name().unwrap().to_string_lossy()
    ));
    let _ = fs::remove_file(&tmp);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    fs::rename(tmp, path)?;
    File::open(parent)?.sync_all()
}

pub fn limited(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    File::open(path)?.take(max + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > max {
        return Err(io::Error::other("oversized local file"));
    }
    Ok(buf)
}

fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Store {
    pub fn system() -> Self {
        Self {
            booted: fs::read_to_string("/proc/cmdline")
                .ok()
                .and_then(|s| crate::os::Boot::parse(&s)),
            data: "/data/tarmac".into(),
            run: "/run/tarmac".into(),
            etc: "/etc/tarmac".into(),
            factory: "/usr/share/carfluxoid/bin".into(),
        }
    }

    pub fn key(&self) -> PathBuf {
        self.etc.join("release.pub")
    }
    pub fn development_key(&self) -> PathBuf {
        self.etc.join("development.pub")
    }
    pub fn staging(&self) -> PathBuf {
        self.data.join("staging")
    }
    pub fn slot_dir(&self, slot: crate::os::Slot) -> PathBuf {
        self.data.join(format!("app-{}", slot.name()))
    }
    fn generation(&self) -> PathBuf {
        self.booted
            .as_ref()
            .map(|b| self.slot_dir(b.slot))
            .unwrap_or_else(|| self.data.clone())
    }
    pub fn apps(&self) -> PathBuf {
        self.generation().join("apps")
    }
    pub fn current(&self) -> PathBuf {
        self.run.join("current")
    }
    pub fn marker(&self) -> PathBuf {
        self.run.join("maintenance")
    }

    pub fn lock(&self) -> Result<File> {
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.run.join("maintenance.lock"))
            .map_err(|e| e.to_string())?;
        f.try_lock()
            .map_err(|_| "Another operation is in progress.".to_string())?;
        Ok(f)
    }

    pub fn state(&self) -> Result<State> {
        let state = match limited(&self.generation().join("state.json"), 4096) {
            Ok(bytes) => {
                serde_json::from_slice::<State>(&bytes).map_err(|_| "Invalid update record.")?
            }
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    && !self.apps().try_exists().map_err(|e| e.to_string())? =>
            {
                return Ok(State::default());
            }
            Err(_) => return Err("Update record unavailable. Inspect the data partition.".into()),
        };
        if state
            .committed
            .iter()
            .chain(&state.previous)
            .any(|r| r.development.is_some())
            || state
                .development
                .as_ref()
                .is_some_and(|r| r.development.is_none() || state.pending.is_some())
        {
            return Err("Conflicting update channels in release record.".into());
        }
        for r in state.releases() {
            let valid_channel = match &r.development {
                Some(dev) => r.sequence == 0 && dev.valid(),
                None => r.sequence > 0,
            };
            if !valid_id(&r.id) || Version::parse(&r.version).is_err() || !valid_channel {
                return Err("Invalid release record.".into());
            }
        }
        Ok(state)
    }

    pub fn save(&self, state: &State) -> Result<()> {
        let bytes = serde_json::to_vec(state).map_err(|e| e.to_string())?;
        atomic(&self.generation().join("state.json"), &bytes)
            .map_err(|e| format!("Cannot persist update state: {e}"))
    }

    pub fn version(&self, state: &State) -> Result<Version> {
        let v = match &state.committed {
            Some(r) => r.version.clone(),
            None => fs::read_to_string(self.etc.join("version"))
                .map_err(|_| "Missing factory version.")?,
        };
        Version::parse(v.trim()).map_err(|_| "Invalid running version.".into())
    }

    pub fn floor(&self, state: &State) -> Result<u64> {
        let n = fs::read_to_string(self.etc.join("sequence"))
            .map_err(|_| "Missing factory release sequence.")?
            .trim()
            .parse::<u64>()
            .map_err(|_| "Bad factory release sequence.")?;
        Ok(n.max(state.committed.as_ref().map_or(0, |r| r.sequence)))
    }

    pub fn newer(&self, state: &State, release: &Release) -> Result<bool> {
        if state.pending.is_some() {
            return Err("A previous trial still needs recovery.".into());
        }
        if release.development.is_some() || !valid_id(&release.id) {
            return Err("Invalid release identifier.".into());
        }
        let version = Version::parse(&release.version).map_err(|_| "Invalid release version.")?;
        let current = self.version(state)?;
        let floor = self.floor(state)?;
        if floor == release.sequence
            && (state.committed.as_ref() == Some(release)
                || state.committed.is_none() && current == version)
        {
            return Ok(false);
        }
        if release.sequence <= floor
            || version.cmp_precedence(&current).is_le()
            || version
                .cmp_precedence(&self.version(&State::default())?)
                .is_le()
        {
            return Err("Refusing an older or conflicting release.".into());
        }
        if state.failed.as_ref() == Some(&release.id) {
            return Err("This release failed a previous trial. Wait for a new build.".into());
        }
        Ok(true)
    }

    pub fn target(&self, release: Option<&Release>) -> Result<PathBuf> {
        let Some(r) = release else {
            return Ok(self.factory.clone());
        };
        if !valid_id(&r.id) {
            return Err("Invalid release directory.".into());
        }
        // A replacement factory image may retain the old data partition.
        // A signature alone cannot authorize going below either factory floor.
        if !self.newer(&State::default(), r)? {
            return Err("Stored release superseded by factory image.".into());
        }
        let dir = self.apps().join(&r.id);
        if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir())
            || tarmac_registry::verify(&self.key(), &dir)? != *r
        {
            return Err("Installed files do not match the signed release.".into());
        }
        // Signature verification covers bytes, not filesystem permissions.
        // Treat a damaged execute bit like other corruption during boot.
        for bin in tarmac_registry::BINARIES {
            if !fs::metadata(dir.join(bin)).is_ok_and(|m| m.permissions().mode() & 0o111 != 0) {
                return Err(format!("Stored application {bin} is not executable."));
            }
        }
        Ok(dir)
    }

    pub fn select(&self, dir: &Path) -> Result<()> {
        let tmp = self.run.join("current.new");
        let _ = fs::remove_file(&tmp);
        symlink(dir, &tmp)
            .and_then(|_| fs::rename(&tmp, self.current()))
            .map_err(|e| format!("Cannot select application: {e}"))
    }

    /// Recover before starting any service. A full data partition must not prevent boot.
    pub fn boot(&self) -> Result<String> {
        let result = (|| {
            if self.etc.join("os-version").exists() && self.booted.is_none() {
                return Err("Unrecognized boot slot.".into());
            }
            if !self.generation().is_dir() {
                fs::create_dir_all(self.generation())
                    .and_then(|_| File::open(&self.data)?.sync_all())
                    .map_err(|e| e.to_string())?;
            }
            let mut state = self.state()?;
            let dir = self.target(state.committed.as_ref())?;
            self.select(&dir)?;
            let message = if let Some(trial) = state.pending.take() {
                state.quarantine(trial);
                "Restored previous version after an interrupted update."
            } else if state.development.take().is_some() {
                "Development test ended. Restored stable apps."
            } else {
                return Ok("Ready".into());
            };
            if self.save(&state).is_err() {
                return Ok("Restored previous version. Free space before updating.".into());
            }
            Ok(message.into())
        })();
        if let Err(msg) = result {
            self.select(&self.factory)?;
            atomic(&self.run.join("repair"), b"1").map_err(|e| e.to_string())?;
            return Ok(format!("Factory recovery. {msg}"));
        }
        result
    }

    pub fn prepare(&self, state: &State, action: &AppAction) -> Result<()> {
        if self.updates_blocked() || state.pending.is_some() {
            return Err("Resolve local recovery before updating.".into());
        }
        let stable = self.target(state.committed.as_ref())?;
        let selected = fs::read_link(self.current()).ok();
        if matches!(action, AppAction::Restore) {
            let dev = state
                .development
                .as_ref()
                .ok_or("No active development test.")?;
            // A previous return may have selected stable but failed to
            // persist the cleared record. Allow the owner to retry offline.
            if selected != Some(stable) && selected != Some(self.apps().join(&dev.id)) {
                return Err("Check the running version and available storage.".into());
            }
            return Ok(());
        }
        if state.development.is_some() {
            return Err("Return to stable apps before another update.".into());
        }
        if selected != Some(stable) {
            return Err("Running version disagrees with the update record.".into());
        }
        self.floor(state)?;
        self.version(&State::default())?;
        if matches!(action, AppAction::Development(_)) {
            if !self.development_key().is_file() {
                return Err("This image has no trusted development key.".into());
            }
        } else if !self.key().is_file() {
            return Err("This image has no trusted release key.".into());
        }
        if !self.data.join("station.conf").is_file() {
            return Err("Save a maintenance network first.".into());
        }
        Ok(())
    }

    /// Only remove incomplete or retired generations. Never remove the rollback target.
    pub fn begin_staging(&self, state: &State) -> Result<()> {
        self.save(state)?;
        let work = || -> io::Result<()> {
            fs::create_dir_all(self.apps())?;
            for entry in fs::read_dir(self.apps())? {
                let entry = entry?;
                let id = entry.file_name();
                let Some(s) = id.to_str() else { continue };
                if valid_id(s) && !state.releases().any(|r| r.id == s) {
                    fs::remove_dir_all(entry.path())?;
                }
            }
            if self.staging().try_exists()? {
                fs::remove_dir_all(self.staging())?
            }
            fs::create_dir(self.staging())?;
            File::open(&self.data)?.sync_all()
        };
        work().map_err(|e| format!("Cannot prepare storage: {e}"))
    }

    pub fn finish_staging(&self, r: &Release) -> Result<PathBuf> {
        let stage = self.staging();
        let key = if r.development.is_some() {
            self.development_key()
        } else {
            self.key()
        };
        if !valid_id(&r.id)
            || tarmac_registry::verify_for(&key, &stage, r.development.as_ref())? != *r
        {
            return Err("Staged release changed before activation.".into());
        }
        let dest = self.apps().join(&r.id);
        let work = || -> io::Result<()> {
            for entry in fs::read_dir(&stage)? {
                File::open(entry?.path())?.sync_all()?;
            }
            File::open(&stage)?.sync_all()?;
            fs::rename(&stage, &dest)?;
            File::open(self.apps())?.sync_all()?;
            File::open(&self.data)?.sync_all()
        };
        work().map_err(|e| format!("Cannot persist release: {e}"))?;
        Ok(dest)
    }
}
