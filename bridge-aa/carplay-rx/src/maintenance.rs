//! Positive receiver health for the supervisor. Absence of a touch socket by
//! itself cannot distinguish an idle radio from a failed or starting process.
use catplay_carplay_rx_gadget::CarPlayWirelessGadgetState as State;
use std::{fs, io, path::Path, sync::Mutex};

pub const MAINTENANCE: &str = "/run/tarmac/maintenance";

/// The socket is bound before USB enumeration. Only aa-phone's atomic
/// display publication confirms that the car selected an H.264 canvas.
pub fn display_ready(socket: &str) -> bool {
    crate::display::Geometry::read(socket).is_some()
}

// Serialize idle publication and admission across both receiver types. A
// session counts from RTSP init through teardown, including before RECORD.
static SESSIONS: Mutex<usize> = Mutex::new(0);

fn clear(path: &str) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn publish_pid(path: &str, present: bool) -> io::Result<()> {
    if !present {
        return clear(path);
    }
    if !Path::new(path).try_exists()? {
        let temp = format!("{path}.tmp");
        fs::write(&temp, format!("{}\n", std::process::id()))?;
        fs::rename(temp, path)?;
    }
    Ok(())
}

pub struct Session {
    pub display: crate::display::Geometry,
}

impl Session {
    pub fn admit(socket: &str, marker: &Path) -> io::Result<Self> {
        let mut count = SESSIONS.lock().unwrap();
        // Withdraw idle before checking the marker. The supervisor first
        // creates the marker and then requires idle for the current PID.
        clear(&format!("{socket}.idle"))?;
        if marker.try_exists()? || marker.with_file_name("wifi-setup").try_exists()? {
            return Err(io::Error::other("Parked maintenance in progress"));
        }
        let display = crate::display::Geometry::read(socket)
            .ok_or_else(|| io::Error::other("Waiting for Android Auto display negotiation"))?;
        *count += 1;
        Ok(Self { display })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        *SESSIONS.lock().unwrap() -= 1;
    }
}

pub struct Health {
    ready: String,
    idle: String,
}

impl Health {
    pub fn new(socket: &str) -> io::Result<Self> {
        let health = Self {
            ready: format!("{socket}.ready"),
            idle: format!("{socket}.idle"),
        };
        clear(&health.idle)?;
        clear(&health.ready)?;
        Ok(health)
    }

    pub fn update(&self, state: Option<&State>, airplay_ready: bool) -> io::Result<()> {
        let count = SESSIONS.lock().unwrap();
        let can_accept = matches!(state, Some(State::Inviting | State::Passive));
        let ready = airplay_ready && (can_accept || matches!(state, Some(State::Receiving)));
        publish_pid(&self.ready, ready)?;
        publish_pid(&self.idle, ready && can_accept && *count == 0)
    }
}

impl Drop for Health {
    fn drop(&mut self) {
        let _ = clear(&self.idle);
        let _ = clear(&self.ready);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_requires_ready_radio_and_no_sessions() {
        let dir = std::env::temp_dir().join(format!("radio-health-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let socket = dir.join("video.sock");
        let socket = socket.to_str().unwrap();
        let marker = dir.join("maintenance");
        let health = Health::new(socket).unwrap();
        let ready = Path::new(&health.ready);
        let idle = Path::new(&health.idle);
        health.update(Some(&State::Initial), true).unwrap();
        assert!(!ready.exists() && !idle.exists());
        health.update(Some(&State::Inviting), true).unwrap();
        let pid = format!("{}\n", std::process::id());
        assert_eq!(fs::read_to_string(ready).unwrap(), pid);
        assert_eq!(fs::read_to_string(idle).unwrap(), pid);
        // A healthy, idle receiver must allow updates while unplugged,
        // without accepting projection at the fallback 800x480 resolution.
        assert!(Session::admit(socket, &marker).is_err());
        let display = format!("{socket}.display");
        for invalid in ["", "1920 1080", "800 480 800 0", "800 480 0 0 0"] {
            fs::write(&display, invalid).unwrap();
            assert!(!display_ready(socket));
        }
        fs::write(&display, "1920 1080 926 0\n").unwrap();
        assert!(display_ready(socket));
        fs::write(dir.join("wifi-setup"), "wifi-test").unwrap();
        assert!(Session::admit(socket, &marker).is_err());
        fs::remove_file(dir.join("wifi-setup")).unwrap();
        let session = Session::admit(socket, &marker).unwrap();
        assert!(!idle.exists());
        health.update(Some(&State::Inviting), true).unwrap();
        assert!(!idle.exists());
        drop(session);
        health.update(Some(&State::Receiving), true).unwrap();
        assert!(ready.exists() && !idle.exists());
        fs::write(&marker, "").unwrap();
        assert!(Session::admit(socket, &marker).is_err());
        health.update(Some(&State::Passive), true).unwrap();
        assert!(ready.exists() && idle.exists());
        health.update(None, true).unwrap();
        assert!(!ready.exists() && !idle.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
