//! Parked projection controls. The bridge owns raw taps, saved calibration
//! and the mapping test timeout. Previews never contact the bridge.
use super::{DashboardController, Duration, Instant};

#[derive(Default)]
pub(super) struct PreviewTouch {
    mapping: (i32, i32),
    trial: Option<(Instant, i32, i32)>,
    step: u8,
    saved: bool,
}

impl DashboardController {
    pub fn touch_mapping(&self) -> (i32, i32, bool) {
        if self.dry_run {
            let demo = &self.preview_touch;
            if let Some((start, mode, trim)) = demo.trial
                && start.elapsed() < Duration::from_secs(15)
            {
                return (mode, trim, true);
            }
            return (demo.mapping.0, demo.mapping.1, false);
        }
        let line =
            Self::read_trimmed(&self.paths.bridge.join("video.sock.touch-map")).unwrap_or_default();
        let mut parts = line.split_whitespace().map(str::parse::<i32>);
        match (parts.next(), parts.next(), parts.next()) {
            (Some(Ok(mode @ 0..=3)), Some(Ok(trim @ -100..=100)), Some(Ok(test @ 0..=1))) => {
                (mode, trim, test == 1)
            }
            _ => (0, 0, false),
        }
    }

    pub fn calibration_status(&self) -> (&'static str, bool) {
        if self.dry_run {
            return (
                "Preview only. Calibration won’t change your device.",
                self.preview_touch.saved,
            );
        }
        let line = Self::read_trimmed(&self.paths.bridge.join("video.sock.calibration"))
            .unwrap_or_default();
        let (state, saved) = line.split_once(' ').unwrap_or_default();
        let message = match state {
            "loaded" | "saved" => "Calibration saved for this display.",
            "cleared" => "Calibration cleared. Automatic now uses the radio margins.",
            "invalid" => "Taps didn’t line up. Try the center of each ring again.",
            "timeout" => "Calibration timed out. Tap each ring within 30 seconds.",
            "cancelled" => "Calibration cancelled.",
            "moving" => "Park before calibrating.",
            "write_failed" => "Could not save calibration. Check storage.",
            "inactive" | "unavailable" => "Keep Android Auto open and try again.",
            "preparing" | "first" | "second" | "third" => "Calibrating touch…",
            _ => "Automatic uses the radio margins.",
        };
        (message, saved == "1")
    }

    fn send_recovery(&mut self, packet: &[u8]) -> bool {
        let target = self.paths.bridge.join("video.sock.control");
        if !self
            .control_sock
            .as_ref()
            .is_some_and(|s| s.send_to(packet, target).is_ok())
        {
            self.notice = "Open Android Auto and try again.".into();
            return false;
        }
        true
    }

    pub fn recover(&mut self, action: &str) {
        if !self.can_edit() {
            return;
        }
        self.notice.clear();
        match action {
            "video" => {
                if self.dry_run {
                    self.notice = "Video restart simulated in preview.".into();
                } else if self.send_recovery(&[11]) {
                    self.notice = "Video restart requested. Keep Android Auto open.".into();
                }
            }
            "calibrate" => {
                if self.dry_run {
                    self.preview_touch.step = 1;
                } else {
                    self.send_recovery(&[16]);
                }
            }
            "clear" if self.active_page == "clear-touch" => {
                if self.dry_run {
                    self.preview_touch = PreviewTouch::default();
                } else if !self.send_recovery(&[18]) {
                    return;
                }
                self.navigate("back");
            }
            "keep" | "undo" => {
                if self.dry_run {
                    let (mode, trim, testing) = self.touch_mapping();
                    if action == "keep" && testing {
                        self.preview_touch.mapping = (mode, trim);
                    }
                    self.preview_touch.trial = None;
                } else {
                    self.send_recovery(&[if action == "keep" { 21 } else { 22 }]);
                }
            }
            _ => {}
        }
    }

    pub fn test_mapping(&mut self, mode: i32, trim: i32) {
        if !self.can_edit() || !(0..=3).contains(&mode) || !(-100..=100).contains(&trim) {
            return;
        }
        self.notice.clear();
        let trim = if mode == 3 { trim } else { 0 };
        if self.dry_run {
            self.preview_touch.trial = Some((Instant::now(), mode, trim));
        } else {
            self.send_recovery(&[20, mode as u8, (trim + 100) as u8]);
        }
    }

    pub fn preview_target(&self) -> Option<(i32, f32, f32)> {
        let step = self.preview_touch.step;
        if !self.dry_run || step == 0 {
            return None;
        }
        let (w, h) = self.display.visible_size();
        let x = self.display.margin_w / 2
            + match step {
                1 => w / 8,
                2 => w - 1 - w / 8,
                _ => w / 2,
            };
        let y = self.display.margin_h / 2 + if step == 3 { h - 1 - h / 6 } else { h / 6 };
        Some((
            step.into(),
            f32::from(x) / self.display.scale(),
            f32::from(y) / self.display.scale(),
        ))
    }

    pub fn preview_tap(&mut self, hit: bool) {
        if !self.dry_run || self.preview_touch.step == 0 {
            return;
        }
        if !hit {
            self.preview_touch.step = 0;
            self.notice = "Preview cancelled.".into();
        } else if self.preview_touch.step == 3 {
            self.preview_touch.step = 0;
            self.preview_touch.saved = true;
            self.preview_touch.mapping = (0, 0);
            self.notice = "Preview complete. No hardware settings changed.".into();
        } else {
            self.preview_touch.step += 1;
        }
    }

    pub(super) fn cancel_preview_actions(&mut self) {
        self.preview_touch.step = 0;
        self.preview_touch.trial = None;
    }
}
