//! Maintenance Wi-Fi belongs to the supervisor. Only the configured flag
//! can be read back. Older supervisors ignore these commands.
use super::{DashboardController, Duration, UnixStream, Write};
use std::io::Read;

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
        socket.take(16).read_to_string(&mut response).ok()?;
        Some(response)
    }

    pub fn refresh_station(&mut self) -> bool {
        if self.dry_run || !matches!(self.active_page.as_str(), "system" | "station") {
            return false;
        }
        let current = match self.station_request(b"N").as_deref() {
            Some("saved") => Some(true),
            Some("empty") => Some(false),
            _ => None,
        };
        let changed = current != self.station_saved;
        self.station_saved = current;
        changed
    }

    pub fn forget_station(&mut self) {
        if self.active_page != "forget-station" || !self.can_edit() {
            return;
        }
        if !self.dry_run && self.station_request(b"D").as_deref() != Some("ok") {
            self.notice = "Could not forget the network. Try again.".into();
            return;
        }
        self.station_saved = Some(false);
        self.navigate("back");
        self.notice = "Maintenance network forgotten.".into();
    }

    pub(super) fn save_station_field(&mut self) {
        if self.edit_target == "ssid" {
            if self.draft.is_empty()
                || self.draft.len() > 32
                || self.draft.chars().any(char::is_control)
            {
                self.notice = "Enter a network name.".into();
                return;
            }
            self.station_ssid = std::mem::take(&mut self.draft);
            self.edit_target = "password".into();
            self.shift = false;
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
        if !self.dry_run {
            // The byte length bounds the JSON read on the supervisor side.
            let mut packet = vec![b'W', 0];
            let network = serde_json::json!({"ssid": self.station_ssid, "password": self.draft});
            if serde_json::to_writer(&mut packet, &network).is_err() || packet.len() - 2 > 255 {
                self.notice = "Check the network details.".into();
                return;
            }
            packet[1] = (packet.len() - 2) as u8;
            if self.station_request(&packet).as_deref() != Some("ok") {
                self.notice = "Could not save. Try again.".into();
                return;
            }
        }

        self.station_saved = Some(true);
        self.navigate("back");
        self.notice = if self.dry_run {
            "Preview only. No network credentials saved."
        } else {
            "Network saved. It will be used during parked maintenance."
        }
        .into();
    }
}
