// SPDX-License-Identifier: GPL-3.0-or-later
//! On-demand station setup. No scan results or test state in the update journal.
use crate::{
    controller::{Controller, Network},
    store::{Result, atomic, limited},
    update,
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

#[derive(Default, Serialize)]
pub struct Wifi {
    scan: &'static str,
    networks: Vec<Nearby>,
    test: &'static str,
    testing: Option<String>,
    #[serde(skip)]
    scanned: Option<Instant>,
}

#[derive(Serialize)]
struct Nearby {
    ssid: String,
    signal: i16,
}

impl Wifi {
    pub fn reset_test(&mut self) {
        self.test = "";
        self.testing = None;
    }
}

fn valid_ssid(bytes: Vec<u8>) -> Option<String> {
    let name = String::from_utf8(bytes).ok()?;
    (!name.trim().is_empty() && name.len() <= 32 && !name.chars().any(char::is_control))
        .then_some(name)
}

fn hex_byte(bytes: &[u8]) -> Option<u8> {
    u8::from_str_radix(std::str::from_utf8(bytes).ok()?, 16).ok()
}

// iw escapes non-printing bytes, backslashes and leading/trailing spaces.
fn iw_name(text: &str) -> Option<String> {
    let mut bytes = text.as_bytes();
    let mut name = Vec::new();
    while let Some((&first, rest)) = bytes.split_first() {
        if first == b'\\' {
            let rest = rest.strip_prefix(b"x")?;
            name.push(hex_byte(rest.get(..2)?)?);
            bytes = &rest[2..];
        } else {
            name.push(first);
            bytes = rest;
        }
    }
    valid_ssid(name)
}

fn saved_name(config: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(config).ok()?;
    let hex = text
        .lines()
        .find_map(|line| line.trim_start().strip_prefix("ssid="))?;
    if hex.len() % 2 != 0 {
        return None;
    }
    valid_ssid(
        hex.as_bytes()
            .chunks(2)
            .map(hex_byte)
            .collect::<Option<_>>()?,
    )
}

// Parse only the top-level SSID and RSN authentication suites in a BSS.
// A WPA-only, enterprise, SAE-only or open AP cannot use our WPA2 PSK.
fn nearby(scan: &str) -> Vec<Nearby> {
    let mut best = BTreeMap::new();
    for bss in scan.split("\nBSS ").filter(|s| !s.is_empty()) {
        let mut name = None;
        let mut frequency = 0;
        let mut signal = -100;
        let mut rsn = false;
        let mut psk = false;
        for line in bss.lines() {
            if let Some(value) = line.strip_prefix("\tSSID: ") {
                name = iw_name(value);
            } else if let Some(value) = line.strip_prefix("\tfreq: ") {
                frequency = value
                    .split('.')
                    .next()
                    .and_then(|v| v.parse::<u16>().ok())
                    .unwrap_or(0);
            } else if let Some(value) = line.strip_prefix("\tsignal: ") {
                signal = value
                    .split(['.', ' '])
                    .next()
                    .and_then(|v| v.parse::<i16>().ok())
                    .unwrap_or(-100);
            }
            if line.starts_with("\tRSN:") {
                rsn = true;
            } else if let Some(suites) = line.trim_start().strip_prefix("* Authentication suites:")
            {
                psk |= rsn && suites.split_ascii_whitespace().any(|s| s == "PSK");
            } else if !line.trim_start().starts_with("* ") {
                rsn = false;
            }
        }
        if let Some(name) = name
            && psk
            && (2412..=2462).contains(&frequency)
        {
            let entry = best.entry(name).or_insert(signal);
            *entry = (*entry).max(signal);
        }
    }
    let mut networks: Vec<_> = best
        .into_iter()
        .map(|(ssid, signal)| Nearby { ssid, signal })
        .collect();
    networks.sort_by_key(|ap| std::cmp::Reverse(ap.signal));
    networks.truncate(32);
    networks
}

impl Controller {
    // Most errors unwind the shell trap. A supervisor deadline kills the
    // whole process group, so retry cleanup while still holding the lock.
    fn wifi_service(&self, operation: &str) -> Result<()> {
        let result = update::service(operation);
        if self.store.run.join("wifi-setup").exists() {
            update::service("wifi-cleanup")?;
            return Err("Wi-Fi setup was interrupted.".into());
        }
        result
    }

    fn supports_setup(&self) -> bool {
        self.store.board().as_deref() == Ok("radxa-zero3w")
    }

    // Avoid even scheduling an automatic scan during a live session.
    // The shell verifies the current receiver PID and idle marker again
    // after taking ownership of the radio.
    fn projecting(&self) -> bool {
        let bridge = self.store.run.with_file_name("carfluxoid");
        bridge.join("video.sock.touch").exists()
            || bridge.join("video.sock.airplay").exists()
            || (bridge.join("video.sock.ready").exists()
                && !bridge.join("video.sock.idle").exists())
    }

    pub fn wifi_status(&self) -> Result<String> {
        let mut wifi = self.wifi.lock().unwrap();
        if wifi
            .scanned
            .is_some_and(|at| at.elapsed() > Duration::from_secs(120))
        {
            wifi.scanned = None;
            wifi.networks.clear();
            wifi.scan = "";
        }
        let mut state = serde_json::to_value(&*wifi).map_err(|e| e.to_string())?;
        let saved = limited(&self.store.data.join("station.conf"), 1024).ok();
        state["configured"] = saved.is_some().into();
        state["saved"] = saved.as_deref().and_then(saved_name).into();
        let concurrent = self.supports_setup();
        state["concurrent"] = concurrent.into();
        if wifi.test == "connecting" {
            match fs::read_to_string(self.store.run.join("wifi-stage")).as_deref() {
                Ok("dhcp\n") => state["test"] = "dhcp".into(),
                Ok("connected\n") => state["test"] = "connected".into(),
                Ok("closing\n") => state["test"] = "closing".into(),
                _ => {}
            }
        } else if wifi.scan != "scanning" && self.store.run.join("wifi-setup").exists() {
            state["test"] = "cleanup_failed".into();
        } else if concurrent && self.projecting() {
            state["test"] = "projecting".into();
        }
        Ok(state.to_string())
    }

    fn setup_lock(&self) -> Result<fs::File> {
        if !self.supports_setup() {
            return Err("This board uses its hotspot for setup. Enter a network manually.".into());
        }
        let guard = self.operation_lock()?;
        if self.projecting() {
            return Err("End CarPlay or AirPlay before Wi-Fi setup.".into());
        }
        if self.store.marker().exists() || self.store.run.join("entered").exists() {
            return Err("Finish maintenance first.".into());
        }
        Ok(guard)
    }

    pub fn scan_wifi(self: &Arc<Self>) -> Result<()> {
        let guard = self.setup_lock()?;
        let mut wifi = self.wifi.lock().unwrap();
        wifi.scan = "scanning";
        wifi.networks.clear();
        wifi.scanned = None;
        let this = self.clone();
        thread::Builder::new()
            .name("wifi-scan".into())
            .spawn(move || {
                let _guard = guard;
                let path = this.store.run.join("wifi-scan");
                let scan = this
                    .wifi_service("wifi-scan")
                    .ok()
                    .and_then(|_| limited(&path, 1024 * 1024).ok())
                    .map(|data| nearby(&String::from_utf8_lossy(&data)));
                let _ = fs::remove_file(path);
                let mut wifi = this.wifi.lock().unwrap();
                wifi.scan = if scan.is_some() { "ready" } else { "failed" };
                wifi.networks = scan.unwrap_or_default();
                wifi.scanned = Some(Instant::now());
            })
            .map_err(|_| {
                wifi.scan = "failed";
                "Cannot start a scan."
            })?;
        Ok(())
    }

    pub fn test_wifi(self: &Arc<Self>, network: Option<Network>) -> Result<()> {
        let guard = self.setup_lock()?;
        let path = self.store.data.join("station.conf");
        let replace = network.is_some();
        let config = match network {
            Some(n) => n.config()?.into_bytes(),
            None => limited(&path, 1024).map_err(|_| "Save a network first.")?,
        };
        let stage = self.store.run.join("wifi-stage");
        let _ = fs::remove_file(&stage);
        let mut wifi = self.wifi.lock().unwrap();
        wifi.testing = saved_name(&config);
        wifi.test = "connecting";
        let this = self.clone();
        thread::Builder::new()
            .name("wifi-test".into())
            .spawn(move || {
                let _guard = guard;
                let candidate = this.store.run.join("wifi-test.conf");
                let result = if atomic(&candidate, &config).is_err() {
                    "failed"
                } else if this.wifi_service("wifi-test").is_err() {
                    match fs::read_to_string(&stage).as_deref() {
                        Ok("associating\n") => "association_failed",
                        Ok("dhcp\n") => "dhcp_failed",
                        _ => "failed",
                    }
                } else if replace && atomic(&path, &config).is_err() {
                    "save_failed"
                } else {
                    "verified"
                };
                let _ = fs::remove_file(candidate);
                let _ = fs::remove_file(stage);
                this.refresh();
                let mut wifi = this.wifi.lock().unwrap();
                wifi.test = result;
                wifi.testing = None;
            })
            .map_err(|_| {
                wifi.reset_test();
                "Cannot start a connection test."
            })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Fixture;

    #[test]
    fn scan_filters_security_and_band_and_keeps_the_strongest_duplicate() {
        let mut scan = String::new();
        for (ssid, freq, dbm, security, auth) in [
            ("Home", 2437, -82, "RSN", "PSK"),
            ("5 GHz", 5180, -32, "RSN", "PSK"),
            ("Cafe", 2412, -50, "RSN", "IEEE 802.1X"),
            ("WPA3", 2412, -50, "RSN", "SAE"),
            ("Legacy", 2452, -50, "WPA", "PSK"),
            (r"Caf\xc3\xa9\x20", 2412, -65, "RSN", "PSK"),
            ("Home", 2462, -42, "RSN", "PSK SAE"),
            ("", 2412, -30, "RSN", "PSK"),
            (r"bad\x0a", 2412, -30, "RSN", "PSK"),
        ] {
            scan.push_str(&format!(
                "BSS 00:00:00:00:00:00(on sta0)\n\tfreq: {freq}.0\n\tsignal: {dbm}.00 dBm\n\tSSID: {ssid}\n\t{security}:\t * Version: 1\n\t\t * Group cipher: CCMP\n\t\t * Authentication suites: {auth}\n"
            ));
        }
        let aps = nearby(&scan);
        assert_eq!(aps.len(), 2);
        assert_eq!(aps[0].ssid, "Home");
        assert_eq!(aps[0].signal, -42);
        assert_eq!(aps[1].ssid, "Café ");
    }

    #[test]
    fn wireless_projection_blocks_setup_even_if_an_idle_marker_is_left_behind() {
        let f = Fixture::new();
        let c = Arc::new(Controller::new(f.store.clone()));
        fs::write(c.store.etc.join("board"), "radxa-zero3w").unwrap();
        let bridge = c.store.run.with_file_name("carfluxoid");
        fs::create_dir(&bridge).unwrap();
        fs::write(bridge.join("video.sock.ready"), "42").unwrap();
        for marker in ["ready", "touch", "airplay"] {
            let path = bridge.join(format!("video.sock.{marker}"));
            fs::write(&path, "42").unwrap();
            assert!(c.wifi_status().unwrap().contains("projecting"));
            assert!(c.scan_wifi().unwrap_err().contains("CarPlay"));
            assert!(c.test_wifi(None).unwrap_err().contains("CarPlay"));
            if marker != "ready" {
                fs::remove_file(path).unwrap();
            }
            fs::write(bridge.join("video.sock.idle"), "42").unwrap();
            assert!(!c.wifi_status().unwrap().contains("projecting"));
            assert!(c.setup_lock().is_ok());
        }
    }

    #[test]
    fn private_status_expires_and_single_interface_boards_do_not_scan() {
        let fixture = Fixture::new();
        let c = Arc::new(Controller::new(fixture.store.clone()));
        assert!(c.scan_wifi().is_err());
        assert!(c.test_wifi(None).is_err());
        fs::write(c.store.etc.join("board"), "radxa-zero3w").unwrap();
        let guard = c.store.lock().unwrap();
        assert!(c.scan_wifi().is_err());
        assert!(c.test_wifi(None).is_err());
        drop(guard);
        let network =
            serde_json::from_str(r#"{"ssid":"Office","password":"sample pass"}"#).unwrap();
        c.network(Some(network)).unwrap();
        {
            let mut w = c.wifi.lock().unwrap();
            w.scan = "ready";
            w.networks.push(Nearby {
                ssid: "Neighbour".into(),
                signal: -67,
            });
            w.scanned = Some(Instant::now() - Duration::from_secs(121));
        }
        let reply = c.wifi_status().unwrap();
        assert!(reply.contains("Office"));
        for private in ["Neighbour", "sample pass", "psk", "password"] {
            assert!(!reply.contains(private));
        }
        assert!(
            !serde_json::to_string(&*c.status.lock().unwrap())
                .unwrap()
                .contains("Office")
        );
        c.network(None).unwrap();
        assert!(!c.wifi_status().unwrap().contains("Office"));
    }
}
