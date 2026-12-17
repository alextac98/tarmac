// SPDX-License-Identifier: GPL-3.0-or-later
use crate::{
    controller::Controller,
    store::{Result, State, Store},
    update::{Ops, Rejoin},
};
use openssl::{
    pkey::{PKey, Private},
    sign::Signer,
};
use std::{
    cell::{Cell, RefCell},
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    time::Instant,
};
use tarmac_registry::{BINARIES, MANIFEST, Release, SIGNATURE};

pub struct Fixture {
    pub store: Store,
    _temp: tempfile::TempDir,
    key: PKey<Private>,
    seq: Cell<u64>,
    calls: RefCell<Vec<String>>,
    fault: Cell<&'static str>,
    cancel_at: Cell<&'static str>,
    cancel: Cell<bool>,
}
impl Fixture {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path();
        let store = Store {
            data: path.join("data"),
            run: path.join("run"),
            factory: path.join("factory"),
            etc: path.join("etc"),
        };
        let key = PKey::generate_ed25519().unwrap();
        for dir in [&store.data, &store.run, &store.factory, &store.etc] {
            fs::create_dir(dir).unwrap();
        }
        fs::write(store.key(), key.public_key_to_pem().unwrap()).unwrap();
        fs::write(store.etc.join("sequence"), b"0\n").unwrap();
        fs::write(store.etc.join("version"), b"0.1.0-dev\n").unwrap();
        fs::write(store.data.join("station.conf"), b"dummy").unwrap();
        fs::write(store.data.join("keep"), b"identity").unwrap();
        store.boot().unwrap();
        Self {
            store,
            _temp: temp,
            key,
            seq: Cell::new(1),
            calls: RefCell::new(Vec::new()),
            fault: Cell::new(""),
            cancel_at: Cell::new(""),
            cancel: Cell::new(false),
        }
    }
    fn event(&self, action: &str) -> Result<()> {
        self.calls.borrow_mut().push(action.into());
        if self.cancel_at.get() == action {
            self.cancel.set(true);
        }
        if self.fault.get() == action {
            self.fault.set("");
            return Err(format!("Failed {action}"));
        }
        Ok(())
    }
    fn selected(&self, version: u64) {
        let s = self.store.state().unwrap();
        assert_eq!(s.committed.as_ref().map_or(0, |r| r.sequence), version);
        assert!(s.pending.is_none());
        assert_eq!(
            fs::read_link(self.store.current()).unwrap(),
            self.store.target(s.committed.as_ref()).unwrap()
        );
        assert_eq!(fs::read(self.store.data.join("keep")).unwrap(), b"identity");
        assert!(!self.store.marker().exists());
    }
    fn attempt(&self) -> Result<String> {
        self.store.update(self, true)
    }
}

impl Ops for Fixture {
    fn service(&self, action: &str) -> Result<()> {
        self.event(action)
    }
    fn cancelled(&self) -> bool {
        self.cancel.get()
    }
    fn close_cancellation(&self) -> bool {
        self.cancelled()
    }
    fn set_time(&self) -> Result<()> {
        self.event("time")
    }
    fn status(&self, _: &str) {}
    fn self_test(&self, dir: &Path) -> Result<()> {
        tarmac_registry::verify(&self.store.key(), dir)?;
        self.event("self-test")
    }
    fn connected(&self, trial: bool) -> Result<Rejoin> {
        if trial && self.fault.get() == "cancel" {
            self.cancel.set(true);
            return Ok(Rejoin::Cancelled);
        }
        self.event(if trial { "health" } else { "rejoin" })?;
        Ok(Rejoin::Confirmed)
    }
    fn download(&self, install: bool, _: Instant) -> Result<Release> {
        self.event("download")?;
        let seq = self.seq.get();
        let tmp = tempfile::tempdir().unwrap();
        let dir = if install {
            self.store.staging()
        } else {
            tmp.path().to_owned()
        };
        for bin in BINARIES {
            fs::write(dir.join(bin), format!("{bin} {seq}")).unwrap();
            fs::set_permissions(dir.join(bin), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let bytes = tarmac_registry::manifest(&dir, &format!("1.0.{seq}"), seq)?;
        let signature = Signer::new_without_digest(&self.key)
            .unwrap()
            .sign_oneshot_to_vec(&bytes)
            .unwrap();
        fs::write(dir.join(MANIFEST), bytes).unwrap();
        fs::write(dir.join(SIGNATURE), signature).unwrap();
        let release = tarmac_registry::verify(&self.store.key(), &dir)?;
        if self.fault.get() == "tamper" {
            fs::write(dir.join(BINARIES[2]), b"bad").unwrap()
        }
        Ok(release)
    }
}

#[test]
fn successful_trials_pin_one_generation_and_keep_only_recent_generations() {
    let f = Fixture::new();
    for seq in 1..=4 {
        f.seq.set(seq);
        f.attempt().unwrap();
        f.selected(seq);
        assert!(
            f.store
                .state()
                .unwrap()
                .previous
                .as_ref()
                .map_or(0, |r| r.sequence)
                == seq - 1
        );
        assert!(fs::read_dir(f.store.apps()).unwrap().count() <= 3);
        fs::remove_file(f.store.current()).unwrap();
        f.store.boot().unwrap();
        f.selected(seq);
    }
    assert_eq!(f.attempt().unwrap(), "Already up to date.");
    f.seq.set(1);
    assert!(f.attempt().is_err());
    f.selected(4);
}

#[test]
fn check_only_never_stops_apps_or_writes_payloads() {
    let f = Fixture::new();
    assert!(f.store.update(&f, false).unwrap().contains("available"));
    assert_eq!(
        &*f.calls.borrow(),
        &["enter", "time", "online", "download", "offline", "leave"]
    );
    assert!(!f.store.apps().exists());
    assert!(!f.store.staging().exists());
    f.selected(0);
}

#[test]
fn failures_keep_the_last_committed_generation_and_restore_ap() {
    for fault in [
        "enter",
        "time",
        "online",
        "download",
        "offline",
        "tamper",
        "rejoin",
        "self-test",
        "stop",
        "start",
        "health",
        "cancel",
    ] {
        let f = Fixture::new();
        f.attempt().unwrap();
        f.seq.set(2);
        f.calls.borrow_mut().clear();
        f.fault.set(fault);
        assert!(f.attempt().is_err(), "{fault}");
        f.selected(1);
        let calls = f.calls.take();
        assert_eq!(calls.last().unwrap(), "leave");
        if fault == "enter" {
            assert_eq!(calls, ["enter", "leave"]);
        }
        if matches!(fault, "download" | "online") {
            assert!(calls.iter().any(|s| s == "offline"))
        }
        if fault == "tamper" {
            assert!(!calls.iter().any(|s| s == "self-test" || s == "stop"))
        }
        if fault == "health" || fault == "self-test" {
            assert!(f.attempt().unwrap_err().contains("failed a previous trial"));
            f.selected(1);
        }
        if fault == "cancel" {
            f.fault.set("");
            f.cancel.set(false);
            f.attempt().unwrap();
            f.selected(2);
        }
    }
}

#[test]
fn a_real_failure_is_quarantined_even_when_cancel_arrives_during_the_call() {
    for action in ["stop", "start", "health"] {
        let f = Fixture::new();
        f.fault.set(action);
        f.cancel_at.set(action);
        assert!(
            f.attempt()
                .unwrap_err()
                .contains(&format!("Failed {action}"))
        );
        assert!(f.cancelled());
        f.selected(0);
        assert!(f.store.state().unwrap().failed.is_some());
        f.cancel.set(false);
        f.cancel_at.set("");
        assert!(f.attempt().unwrap_err().contains("failed a previous trial"));
    }
}

#[test]
fn accepted_cancel_on_success_never_commits_or_quarantines() {
    for action in ["rejoin", "health"] {
        let f = Fixture::new();
        f.cancel_at.set(action);
        assert!(f.attempt().unwrap_err().contains("Cancelled"));
        f.selected(0);
        assert!(f.store.state().unwrap().failed.is_none());
        if action == "rejoin" {
            assert!(!f.calls.borrow().iter().any(|s| s == "self-test"));
        }
    }
    let f = Fixture::new();
    f.cancel_at.set("offline");
    assert_eq!(f.store.update(&f, false).unwrap_err(), "Cancelled.");
    f.selected(0);
}

#[test]
fn reboot_during_trial_never_retries_the_uncommitted_release() {
    let f = Fixture::new();
    f.attempt().unwrap();
    let mut s = f.store.state().unwrap();
    f.seq.set(2);
    f.store.begin_staging(&s).unwrap();
    let trial = f.download(true, Instant::now()).unwrap();
    let dir = f.store.finish_staging(&trial).unwrap();
    s.pending = Some(trial.clone());
    f.store.save(&s).unwrap();
    f.store.select(&dir).unwrap();
    assert!(f.store.boot().unwrap().contains("interrupted"));
    f.selected(1);
    assert_eq!(f.store.state().unwrap().failed.as_ref(), Some(&trial.id));
    f.store.boot().unwrap();
    f.selected(1);
}

#[test]
fn corrupt_state_payload_or_new_factory_falls_back_and_disables_updates() {
    for issue in [
        "state",
        "payload",
        "permission",
        "version",
        "sequence",
        "missing",
        "traversal",
    ] {
        let f = Fixture::new();
        f.attempt().unwrap();
        let store = &f.store;
        match issue {
            "state" => fs::write(store.data.join("state.json"), b"{").unwrap(),
            "payload" => fs::write(store.current().join("aa-phone"), b"tampered").unwrap(),
            "permission" => fs::set_permissions(
                store.current().join("aa-phone"),
                fs::Permissions::from_mode(0o644),
            )
            .unwrap(),
            "version" => fs::write(store.etc.join("version"), "2.0.0").unwrap(),
            "sequence" => fs::write(store.etc.join("sequence"), "9").unwrap(),
            "missing" => fs::remove_file(store.data.join("state.json")).unwrap(),
            _ => {
                let mut s = store.state().unwrap();
                s.committed.as_mut().unwrap().id = "../x".into();
                store.save(&s).unwrap();
            }
        }
        assert!(
            store.boot().unwrap().starts_with("Factory recovery"),
            "{issue}"
        );
        assert_eq!(fs::read_link(store.current()).unwrap(), store.factory);
        assert!(f.attempt().is_err());
    }
}

#[test]
fn only_one_job_and_no_network_without_a_pinned_key() {
    let f = Fixture::new();
    let lock = f.store.lock().unwrap();
    assert!(f.store.lock().is_err());
    drop(lock);
    f.store.lock().unwrap();
    fs::remove_file(f.store.key()).unwrap();
    assert!(f.attempt().is_err());
    assert!(f.calls.borrow().is_empty());
    let c = Controller::new(f.store);
    assert!(!c.status.lock().unwrap().trusted);
    assert!(c.confirm("stale").is_err());
}

#[test]
fn resume_does_not_interrupt_projection_before_admission() {
    let f = Fixture::new();
    fs::write(f.store.marker(), "1").unwrap();
    f.store.resume(&f).unwrap();
    assert!(f.calls.borrow().is_empty());
    fs::write(f.store.marker(), "1").unwrap();
    fs::write(f.store.run.join("entered"), "1").unwrap();
    f.store.resume(&f).unwrap();
    assert_eq!(&*f.calls.borrow(), &["offline", "stop", "start", "leave"]);
    f.selected(0);
}

#[test]
fn no_replay_by_sequence_or_semver() {
    let f = Fixture::new();
    let r = f.download(false, Instant::now()).unwrap();
    let s = State {
        committed: Some(r.clone()),
        ..State::default()
    };
    assert!(!f.store.newer(&s, &r).unwrap());
    assert!(
        f.store
            .newer(
                &s,
                &Release {
                    sequence: 2,
                    version: "0.8.0".into(),
                    ..r.clone()
                }
            )
            .is_err()
    );
    assert!(
        f.store
            .newer(
                &s,
                &Release {
                    version: "2.0.0".into(),
                    ..r
                }
            )
            .is_err()
    );
}
