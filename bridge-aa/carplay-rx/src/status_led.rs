//! The kernel handles the 250 Hz PWM and repeats the entire five-second
//! fade. Only change its pattern when the connection or lighting changes.
use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tarmac_config::{self as config, lighting::Lighting};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Dim,
    Waiting { night: bool },
}

impl Mode {
    fn pattern(self) -> String {
        let Self::Waiting { night } = self else {
            // Equal levels hold steady, with no recurring userspace writes.
            return "2 60000 2 60000\n".into();
        };
        let peak = if night { 128 } else { 255 };
        // Ten half-second segments approximate a raised cosine, squared
        // to soften the low end. Linux 6.12's hr_pattern also spends one
        // 50 ms update at the endpoint of each interpolated segment.
        let mut pattern = String::new();
        for percent in [0, 1, 12, 43, 82, 100, 82, 43, 12, 1] {
            let level = 2 + ((peak - 2) * percent + 50) / 100;
            pattern.push_str(&format!("{level} 450 "));
        }
        pattern.pop();
        pattern.push('\n');
        pattern
    }
}

pub struct StatusLed {
    pattern: PathBuf,
    settings: PathBuf,
    bridge: PathBuf,
    mode: Option<Mode>,
    waiting: bool,
    next_check: Instant,
}

impl StatusLed {
    pub fn new(run: &Path, socket: &Path, settings: PathBuf) -> Option<Self> {
        let pattern = run.join("status-led-pattern");
        let bridge = socket.parent()?;
        pattern.exists().then(|| Self {
            pattern,
            settings,
            bridge: bridge.to_owned(),
            mode: None,
            waiting: false,
            next_check: Instant::now(),
        })
    }

    pub fn update(&mut self, now: Instant, waiting: bool) {
        // Respond to connections immediately. Rate-limit appearance reads
        // and retries if the LED becomes unavailable.
        if self.waiting == waiting && now < self.next_check {
            return;
        }
        self.waiting = waiting;
        self.next_check = now + Duration::from_secs(1);
        let mode = if waiting {
            let theme = config::options_in(&self.settings, None).theme;
            let light = Lighting::read(&self.bridge, &self.settings, &theme);
            // A night signal from the car always takes precedence. Stay
            // conservative on the bench or before a lighting update.
            Mode::Waiting {
                night: light.radio == Some(true) || light.dashboard != Some(false),
            }
        } else {
            Mode::Dim
        };
        self.set(mode);
    }

    fn set(&mut self, mode: Mode) {
        if self.mode == Some(mode) {
            return;
        }
        // Never create a file for a missing driver or an opted-out board.
        if OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&self.pattern)
            .and_then(|mut node| node.write_all(mode.pattern().as_bytes()))
            .is_ok()
        {
            self.mode = Some(mode);
        } else {
            self.mode = None;
        }
    }
}

impl Drop for StatusLed {
    fn drop(&mut self) {
        self.set(Mode::Dim);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_breath_lasts_five_seconds_and_never_extinguishes() {
        for (night, peak) in [(true, 128), (false, 255)] {
            let values = Mode::Waiting { night }
                .pattern()
                .split_whitespace()
                .map(|s| s.parse::<u32>().unwrap())
                .collect::<Vec<_>>();
            let mut cycle = Vec::new();
            // Linux 6.12 includes both ends in each interpolated ramp.
            for i in (0..values.len()).step_by(2) {
                let (a, b, ms) = (values[i], values[(i + 2) % values.len()], values[i + 1]);
                assert_ne!(a, b);
                for t in (0..=ms).step_by(50) {
                    let step = t * a.abs_diff(b) / ms;
                    cycle.push(if a < b { a + step } else { a - step });
                }
            }
            assert_eq!(cycle.len() * 50, 5000);
            assert_eq!(cycle[0], 2);
            assert_eq!(cycle[50], peak);
            assert_eq!(cycle[99], 2);
            assert!(cycle[..50].windows(2).all(|w| w[0] <= w[1]));
            assert!(cycle[50..].windows(2).all(|w| w[0] >= w[1]));
        }
    }

    #[test]
    fn follows_lighting_and_live_connections_without_restarting_the_fade() {
        let dir = std::env::temp_dir().join(format!("status-led-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let node = dir.join("status-led-pattern");
        let socket = dir.join("video.sock");
        let new = || StatusLed::new(&dir, &socket, dir.clone());
        assert!(new().is_none());
        fs::write(&node, "").unwrap();
        let mut led = new().unwrap();
        let start = Instant::now();
        let read = || fs::read_to_string(&node).unwrap();
        let night = Mode::Waiting { night: true }.pattern();
        let day = Mode::Waiting { night: false }.pattern();

        led.update(start, true);
        assert_eq!(read(), night);
        fs::write(&node, "").unwrap();
        led.update(start + Duration::from_secs(1), true);
        assert_eq!(read(), "");
        fs::write(dir.join("video.sock.night"), "0").unwrap();
        led.update(start + Duration::from_secs(2), true);
        assert_eq!(read(), day);
        fs::write(dir.join("options.txt"), "theme=night\n").unwrap();
        led.update(start + Duration::from_secs(3), true);
        assert_eq!(read(), night);
        fs::write(dir.join("options.txt"), "theme=day\n").unwrap();
        fs::write(dir.join("video.sock.night"), "1").unwrap();
        let now = start + Duration::from_secs(4);
        led.update(now, false);
        assert_eq!(read(), Mode::Dim.pattern());
        led.update(now, true);
        assert_eq!(read(), night);
        drop(led);
        assert_eq!(read(), Mode::Dim.pattern());

        let mut led = new().unwrap();
        fs::remove_file(&node).unwrap();
        led.update(Instant::now(), true);
        drop(led);
        assert!(!node.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
