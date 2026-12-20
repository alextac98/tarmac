//! The supervisor owns the radio, saved credentials and asynchronous tests.
use super::{DashboardController, Duration, UnixStream, Write};
use serde::Deserialize;
use std::io::Read;

#[derive(Default, Deserialize, PartialEq)]
pub struct Station {
    pub configured: bool,
    pub saved: Option<String>,
    pub concurrent: bool,
    pub scan: String,
    pub networks: Vec<Nearby>,
    pub test: String,
    pub testing: Option<String>,
}

#[derive(Deserialize, PartialEq)]
pub struct Nearby {
    pub ssid: String,
    pub signal: i16,
}

impl Station {
    pub fn preview() -> Self {
        Self {
            concurrent: true,
            scan: "ready".into(),
            networks: [
                ("Maple House", -46),
                ("Workshop", -58),
                ("Garden Studio", -69),
                ("Northside Guest", -74),
                ("Oak Terrace", -82),
            ]
            .into_iter()
            .map(|(ssid, signal)| Nearby {
                ssid: ssid.into(),
                signal,
            })
            .collect(),
            ..Self::default()
        }
    }

    pub fn busy(&self) -> bool {
        self.scan == "scanning"
            || matches!(
                self.test.as_str(),
                "connecting" | "dhcp" | "connected" | "closing" | "projecting" | "cleanup_failed"
            )
    }

    pub fn status(&self) -> &'static str {
        match self.test.as_str() {
            "connecting" => "Connecting…",
            "dhcp" => "Getting an IP address…",
            "connected" => "Connected · IP address received",
            "closing" => "Test complete · Disconnecting…",
            "verified" => "Test passed · Saved and disconnected",
            "association_failed" => "Couldn’t join. Check the password or signal.",
            "dhcp_failed" => "No IP address. Check the router.",
            "save_failed" => "Connected, but couldn’t save. Check storage.",
            "cleanup_failed" => "Wi-Fi cleanup failed. Restart Tarmac.",
            "projecting" => "End CarPlay or AirPlay to set up Wi-Fi.",
            "failed" => "Test failed. Check the hotspot and try again.",
            _ if self.configured => "Saved · Disconnected until maintenance",
            _ => "Choose a network for software updates",
        }
    }
}

impl DashboardController {
    fn station_request(&self, packet: &[u8]) -> Option<String> {
        if self.dry_run {
            return None;
        }
        let mut socket = UnixStream::connect(self.paths.supervisor.join("trust.sock")).ok()?;
        let timeout = Some(Duration::from_millis(750));
        socket.set_read_timeout(timeout).ok()?;
        socket.set_write_timeout(timeout).ok()?;
        socket.write_all(packet).ok()?;
        let mut response = String::new();
        socket.take(8192).read_to_string(&mut response).ok()?;
        Some(response)
    }

    pub fn refresh_station(&mut self) -> bool {
        if self.dry_run || !matches!(self.active_page.as_str(), "system" | "station") {
            return false;
        }
        let current = self
            .station_request(b"I")
            .and_then(|data| serde_json::from_str::<Station>(&data).ok())
            .or_else(|| {
                // Older supervisors support only manual save/forget.
                let configured = match self.station_request(b"N").as_deref() {
                    Some("saved") => true,
                    Some("empty") => false,
                    _ => return None,
                };
                Some(Station {
                    configured,
                    ..Station::default()
                })
            });
        let changed = current != self.station;
        self.station = current;
        changed
    }

    pub fn station_action(&mut self, command: u8) {
        if self.active_page != "station" || !self.can_edit() {
            return;
        }
        let Some(s) = &mut self.station else {
            return;
        };
        if !s.concurrent || s.busy() {
            return;
        }
        self.notice.clear();
        if self.dry_run {
            if command == b'T' && s.configured {
                s.test = "verified".into();
            }
        } else if self.station_request(&[command]).as_deref() != Some("ok") {
            self.notice = "Wi-Fi busy. Try again.".into();
        }
        self.refresh_station();
    }

    pub fn select_station(&mut self, name: &str) {
        if self.active_page != "station" || !self.can_edit() {
            return;
        }
        let Some(s) = &self.station else {
            return;
        };
        if s.busy() || !s.networks.iter().any(|ap| ap.ssid == name) {
            return;
        }
        self.open_editor("ssid");
        self.station_ssid = name.into();
        self.edit_target = "password".into();
        self.test_on_save = true;
    }

    pub fn forget_station(&mut self) {
        if self.active_page != "forget-station" || !self.can_edit() {
            return;
        }
        if !self.dry_run && self.station_request(b"D").as_deref() != Some("ok") {
            self.notice = "Could not forget the network. Try again.".into();
            return;
        }
        if self.dry_run {
            self.station = Some(Station::preview());
        }
        self.navigate("back");
    }

    pub(super) fn save_station_field(&mut self) {
        if self.edit_target == "ssid" {
            if self.draft.trim().is_empty()
                || self.draft.len() > 32
                || self.draft.chars().any(char::is_control)
            {
                self.notice = "Enter a network name.".into();
                return;
            }
            self.station_ssid = std::mem::take(&mut self.draft);
            self.edit_target = "password".into();
            self.shift = false;
            self.caps_lock = false;
            self.last_shift = None;
            self.symbols = false;
            self.notice.clear();
            return;
        }

        if !(8..=63).contains(&self.draft.len())
            || !self.draft.bytes().all(|b| (32..=126).contains(&b))
        {
            self.notice = "Use 8–63 characters.".into();
            return;
        }
        if self.dry_run {
            if let Some(s) = &mut self.station {
                s.configured = true;
                s.saved = Some(self.station_ssid.clone());
                s.testing = None;
                s.test = if self.test_on_save { "verified" } else { "" }.into();
            }
        } else {
            // The byte length bounds the JSON read on the supervisor side.
            let mut packet = vec![if self.test_on_save { b'J' } else { b'W' }, 0];
            let network = serde_json::json!({"ssid": self.station_ssid, "password": self.draft});
            if serde_json::to_writer(&mut packet, &network).is_err() || packet.len() - 2 > 255 {
                self.notice = "Check the network details.".into();
                return;
            }
            packet[1] = (packet.len() - 2) as u8;
            if self.station_request(&packet).as_deref() != Some("ok") {
                self.notice = "Couldn’t save. Try again.".into();
                return;
            }
        }
        self.navigate("back");
    }
}
