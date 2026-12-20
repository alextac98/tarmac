// SPDX-License-Identifier: GPL-3.0-or-later
//! Only the dashboard can issue a pairing code or forget all browsers. The
//! private socket lives in the supervisor's root-only runtime directory.
use super::{Duration, Instant, Owner, Result, atomic, limited, nonce};
use openssl::sha::Sha256;
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
};

const MAX_PHONES: usize = 16;
const PAIRING_LIFETIME: Duration = Duration::from_secs(120);
pub(super) const RECOVERY_SECONDS: u32 = 1800;
pub(super) const TRUST_SECONDS: u32 = 365 * 24 * 60 * 60;

#[derive(Default)]
enum Pairing {
    #[default]
    Idle,
    Pending(String, Instant, UnixStream),
    Paired,
}

#[derive(Default)]
pub(super) struct Session {
    pub recovery: Option<(String, Instant)>,
    pub attempt: Option<Instant>,
    pairing: Pairing,
    trusted: Vec<[u8; 32]>,
}

impl Session {
    pub fn load(data: &Path) -> Self {
        // Missing or unreadable trust data must never prevent code recovery.
        let trusted = limited(&data.join("trusted-browsers.json"), 4096)
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<[u8; 32]>>(&b).ok())
            .filter(|v| v.len() <= MAX_PHONES)
            .unwrap_or_default();
        Self {
            trusted,
            ..Self::default()
        }
    }

    fn save(&mut self, data: &Path, next: Vec<[u8; 32]>) -> Result<()> {
        let bytes = serde_json::to_vec(&next).map_err(|e| e.to_string())?;
        atomic(&data.join("trusted-browsers.json"), &bytes)
            .map_err(|_| "Could not save trusted phones. Check the SD card.")?;
        self.trusted = next;
        Ok(())
    }

    fn pending(&mut self) -> Option<&str> {
        // The dashboard keeps this connection open, without writing again,
        // only while displaying the code. EOF or a socket error cancels it.
        let Pairing::Pending(code, since, socket) = &mut self.pairing else {
            return None;
        };
        (since.elapsed() < PAIRING_LIFETIME
            && socket
                .read(&mut [0])
                .is_err_and(|e| e.kind() == ErrorKind::WouldBlock))
        .then_some(code.as_str())
    }
}

impl Owner {
    // Bind the digest to this device's recovery code. Re-provisioning the
    // code invalidates previously issued browser tokens on the next boot.
    fn digest(&self, token: &str) -> [u8; 32] {
        let mut sha = Sha256::new();
        sha.update(&self.code);
        sha.update(token.as_bytes());
        sha.finish()
    }

    pub(super) fn access(&self, session: &Session, token: Option<&str>) -> &'static str {
        if let Some(token) = token {
            if session.recovery.as_ref().is_some_and(|(cookie, since)| {
                cookie == token && since.elapsed() < Duration::from_secs(RECOVERY_SECONDS.into())
            }) {
                return "temporary";
            }
            if session.trusted.contains(&self.digest(token)) {
                return "trusted";
            }
        }
        "guest"
    }

    pub(super) fn redeem(
        &self,
        session: &mut Session,
        body: &[u8],
        old: Option<&str>,
    ) -> Result<Option<String>> {
        if !session.pending().is_some_and(|code| {
            code.len() == body.len() && openssl::memcmp::eq(code.as_bytes(), body)
        }) {
            return Ok(None);
        }
        let token = nonce()?;
        let mut next = session.trusted.clone();
        if let Some(old) = old {
            let old = self.digest(old);
            next.retain(|digest| *digest != old);
        }
        if next.len() == MAX_PHONES {
            next.remove(0);
        }
        next.push(self.digest(&token));
        session.save(&self.controller.store.data, next)?;
        if session
            .recovery
            .as_ref()
            .is_some_and(|(cookie, _)| Some(cookie.as_str()) == old)
        {
            session.recovery = None;
        }
        session.pairing = Pairing::Paired;
        Ok(Some(token))
    }

    pub(super) fn sign_out(&self, session: &mut Session, token: &str) -> Result<()> {
        let digest = self.digest(token);
        let mut next = session.trusted.clone();
        if let Some(index) = next.iter().position(|d| *d == digest) {
            next.remove(index);
            session.save(&self.controller.store.data, next)?;
        } else {
            session.recovery = None;
        }
        Ok(())
    }

    fn start_pairing(&self, mut socket: UnixStream) -> Result<()> {
        let code = nonce()?[..32].to_owned();
        socket.set_nonblocking(true).map_err(|e| e.to_string())?;
        let mut session = self.session.lock().unwrap();
        socket
            .write_all(code.as_bytes())
            .map_err(|e| e.to_string())?;
        session.pairing = Pairing::Pending(code, Instant::now(), socket);
        Ok(())
    }

    fn dashboard(&self, command: u8) -> Result<String> {
        let mut session = self.session.lock().unwrap();
        match command {
            b'S' => {
                return Ok(if session.pending().is_some() {
                    "pending"
                } else if matches!(session.pairing, Pairing::Paired) {
                    "paired"
                } else {
                    "expired"
                }
                .into());
            }
            b'F' => {
                session.pairing = Pairing::Idle;
                session.recovery = None;
                session.save(&self.controller.store.data, Vec::new())?;
            }
            _ => return Err("Unknown dashboard request.".into()),
        }
        Ok("ok".into())
    }

    // The local dashboard has the same network editor as a trusted browser.
    // Never return keys or accept update operations on this socket.
    fn dashboard_network(&self, command: u8, socket: &mut UnixStream) -> Result<String> {
        match command {
            b'I' => return self.controller.wifi_status(),
            b'A' => self.controller.scan_wifi()?,
            b'T' => self.controller.test_wifi(None)?,
            b'N' => {
                return Ok(if self.controller.status.lock().unwrap().configured {
                    "saved"
                } else {
                    "empty"
                }
                .into());
            }
            b'D' => self.controller.network(None)?,
            b'W' | b'J' => {
                let mut length = [0];
                socket
                    .read_exact(&mut length)
                    .map_err(|_| "Missing length")?;
                let mut body = vec![0; length[0] as usize];
                socket
                    .read_exact(&mut body)
                    .map_err(|_| "Missing network")?;
                let network = serde_json::from_slice(&body).map_err(|_| "Invalid network")?;
                if command == b'J' {
                    self.controller.test_wifi(Some(network))?;
                } else {
                    self.controller.network(Some(network))?;
                }
            }
            _ => return Err("Unknown dashboard request.".into()),
        }
        Ok("ok".into())
    }

    pub(super) fn serve_dashboard(&self) -> std::io::Result<()> {
        let path = self.controller.store.run.join("trust.sock");
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(path)?;
        for client in listener.incoming() {
            let Ok(mut client) = client else {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            };
            let timeout = Some(Duration::from_secs(1));
            if client.set_read_timeout(timeout).is_err()
                || client.set_write_timeout(timeout).is_err()
            {
                continue;
            }
            let mut command = [0];
            if client.read_exact(&mut command).is_err() {
                continue;
            }
            if command[0] == b'P' {
                let _ = self.start_pairing(client);
            } else if matches!(command[0], b'N' | b'W' | b'D' | b'I' | b'A' | b'T' | b'J') {
                let reply = self
                    .dashboard_network(command[0], &mut client)
                    .unwrap_or_else(|_| "error".into());
                let _ = client.write_all(reply.as_bytes());
            } else if let Ok(reply) = self.dashboard(command[0]) {
                let _ = client.write_all(reply.as_bytes());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
impl Owner {
    pub(super) fn test_pairing(&self) -> (String, UnixStream) {
        let (server, mut dashboard) = UnixStream::pair().unwrap();
        self.start_pairing(server).unwrap();
        let mut code = [0; 32];
        dashboard.read_exact(&mut code).unwrap();
        (String::from_utf8(code.to_vec()).unwrap(), dashboard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{controller::Controller, tests::Fixture};
    use std::{
        os::unix::fs::PermissionsExt,
        sync::{Arc, Mutex},
    };

    fn owner(fixture: &Fixture) -> Owner {
        Owner {
            code: b"test-recovery-code-only".to_vec(),
            session: Mutex::new(Session::load(&fixture.store.data)),
            controller: Arc::new(Controller::new(fixture.store.clone())),
        }
    }

    fn redeem(owner: &Owner, code: &str) -> Option<String> {
        owner
            .redeem(&mut owner.session.lock().unwrap(), code.as_bytes(), None)
            .unwrap()
    }

    fn access(owner: &Owner, token: &str) -> &'static str {
        owner.access(&owner.session.lock().unwrap(), Some(token))
    }

    #[test]
    fn ticket_is_single_use_cancelable_and_bound_to_the_running_supervisor() {
        let fixture = Fixture::new();
        let device = owner(&fixture);
        let (first, _first_screen) = device.test_pairing();
        let (second, screen) = device.test_pairing();
        assert_eq!(redeem(&device, &first), None);
        assert_eq!(redeem(&owner(&fixture), &second), None);
        assert_eq!(device.dashboard(b'S').unwrap(), "pending");
        drop(screen);
        assert_eq!(redeem(&device, &second), None);
        assert_eq!(device.dashboard(b'S').unwrap(), "expired");
        let (expired, _screen) = device.test_pairing();
        if let Pairing::Pending(_, since, _) = &mut device.session.lock().unwrap().pairing {
            *since -= PAIRING_LIFETIME;
        }
        assert_eq!(device.dashboard(b'S').unwrap(), "expired");
        assert_eq!(redeem(&device, &expired), None);

        let (code, _screen) = device.test_pairing();
        let results = std::thread::scope(|scope| {
            let a = scope.spawn(|| redeem(&device, &code));
            let b = scope.spawn(|| redeem(&device, &code));
            [a.join().unwrap(), b.join().unwrap()]
        });
        assert_eq!(results.iter().flatten().count(), 1);
        assert_eq!(device.dashboard(b'S').unwrap(), "paired");
        assert_eq!(access(&device, &code), "guest");
    }

    #[test]
    fn trusted_browsers_persist_and_can_be_revoked_individually_or_together() {
        let fixture = Fixture::new();
        let device = owner(&fixture);
        let first = redeem(&device, &device.test_pairing().0).unwrap();
        let second = redeem(&device, &device.test_pairing().0).unwrap();
        let path = fixture.store.data.join("trusted-browsers.json");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!fs::read_to_string(&path).unwrap().contains(&first));
        let mut rotated = owner(&fixture);
        rotated.code.push(b'!');
        assert_eq!(access(&rotated, &first), "guest");
        let rebooted = owner(&fixture);
        assert_eq!(access(&rebooted, &first), "trusted");
        rebooted
            .sign_out(&mut rebooted.session.lock().unwrap(), &first)
            .unwrap();
        assert_eq!(access(&owner(&fixture), &first), "guest");
        assert_eq!(access(&owner(&fixture), &second), "trusted");
        let (pending, _screen) = rebooted.test_pairing();
        rebooted.session.lock().unwrap().recovery = Some(("temp".into(), Instant::now()));
        rebooted.dashboard(b'F').unwrap();
        assert_eq!(access(&rebooted, "temp"), "guest");
        assert_eq!(redeem(&rebooted, &pending), None);
        assert_eq!(access(&owner(&fixture), &second), "guest");
    }

    #[test]
    fn failed_storage_never_grants_trust_and_recovery_is_temporary() {
        let fixture = Fixture::new();
        fs::create_dir(fixture.store.data.join("trusted-browsers.json")).unwrap();
        let device = owner(&fixture);
        let (code, _screen) = device.test_pairing();
        let mut session = device.session.lock().unwrap();
        assert!(device.redeem(&mut session, code.as_bytes(), None).is_err());
        assert!(session.trusted.is_empty());
        session.recovery = Some(("temporary".into(), Instant::now()));
        assert_eq!(device.access(&session, Some("temporary")), "temporary");
        assert_eq!(access(&owner(&fixture), "temporary"), "guest");
        session.recovery.as_mut().unwrap().1 -= Duration::from_secs(RECOVERY_SECONDS.into());
        assert_eq!(device.access(&session, Some("temporary")), "guest");
    }
}
