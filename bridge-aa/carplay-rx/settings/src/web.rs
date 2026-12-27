//! Loopback settings and diagnostics. External clients connect to the
//! hotspot supervisor, which alone owns software updates.
mod connection;
use std::{
    io::{Read, Seek, SeekFrom, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::Duration,
};
use tarmac_config::lighting::{Lighting, SOLAR_FILE, SEASON_FILE};
use tarmac_config::{
    PHONE_PLAY_PAUSE_FILE, decode_logo, dir, logo, oem_name, options_json, valid_name, valid_options,
};
const HTML: &str = include_str!("../../assets/settings.html");
const SIM_HTML: &str = include_str!("../../assets/sim.html");
const APP_VERSION: &str = match option_env!("CARFLUXOID_VERSION") {
    Some(v) => v,
    None => "dev",
};
const APP_BUILD: &str = match option_env!("CARFLUXOID_BUILD") {
    Some(b) => b,
    None => "local",
};
const MAX_LOG_BYTES: usize = 128 * 1024;
// The owner can have multiple requests in flight. Serialize staging, replace
// and reset so two writes can never share a temporary file.
static SETTINGS_WRITE: Mutex<()> = Mutex::new(());

fn diag_dir() -> PathBuf {
    std::env::var_os("AA_DIAG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/var/lib/carfluxoid".into())
}
fn bridge_dir() -> PathBuf {
    std::env::var_os("AA_BRIDGE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/run/carfluxoid".into())
}
fn save(name: &str, data: &[u8]) -> std::io::Result<()> {
    save_for_layout(name, data, None)
}
fn save_for_layout(name: &str, data: &[u8], expected: Option<&str>) -> std::io::Result<()> {
    let _guard = SETTINGS_WRITE.lock().unwrap();
    // Resolve once at write time. Never use the browser's ID as a path.
    let profile = if name == "options.txt" {
        current_display().map(tarmac_config::layout_name).filter(|file| dir().join(file).is_file())
    } else {
        None
    };
    if expected.is_some_and(|id| id != profile.as_deref().unwrap_or("shared")) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    if let Some(file) = profile {
        // Keep this screen's overrides out of other cars' defaults.
        let text = std::str::from_utf8(data).map_err(std::io::Error::other)?;
        let base = match std::fs::read_to_string(dir().join(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            result => result?,
        };
        let mut global = tarmac_config::layout_text(&base);
        for line in text.lines() {
            if let Some((key, _)) = line.split_once('=')
                && !tarmac_config::is_layout_key(key.trim())
            {
                global.push_str(line);
                global.push('\n');
            }
        }
        save_locked(&file, tarmac_config::layout_text(text).as_bytes())?;
        return save_locked(name, global.as_bytes());
    }
    save_locked(name, data)?;
    if name == "logo.png" {
        // A new upload becomes the active icon even after choosing a preset.
        let choice = dir().join(tarmac_config::ICON_CHOICE);
        if choice.try_exists()? {
            std::fs::remove_file(choice)?;
            std::fs::File::open(dir())?.sync_all()?;
        }
    }
    Ok(())
}

fn save_locked(name: &str, data: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let d = dir();
    match std::fs::create_dir(&d) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    };
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700))?;
    let temp = d.join(format!(".{name}.tmp"));
    let result = (|| {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&temp)?;
        f.write_all(data)?;
        f.sync_all()?;
        std::fs::rename(&temp, d.join(name))?;
        std::fs::File::open(&d)?.sync_all()
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    result
}
fn reset() -> std::io::Result<()> {
    let _guard = SETTINGS_WRITE.lock().unwrap();
    tarmac_config::reset_in(&dir(), current_display())
}

fn read_trimmed(path: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}
fn read_tail(path: impl AsRef<Path>, max_bytes: usize) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let offset = file.metadata().ok()?.len().saturating_sub(max_bytes as u64);
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut data = Vec::new();
    file.take(max_bytes as u64).read_to_end(&mut data).ok()?;
    Some(String::from_utf8_lossy(&data).into_owned())
}
fn service_state(name: &str) -> String {
    if let Some(state) = Command::new("systemctl")
        .args(["is-active", name])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
    {
        return state;
    }
    if let Some(pid) =
        read_trimmed(format!("/run/carfluxoid-svc/{name}.pid")).and_then(|s| s.parse::<u32>().ok())
    {
        if Path::new(&format!("/proc/{pid}")).exists() {
            return "active".into();
        }
        return "inactive".into();
    }
    "unknown".into()
}
fn os_slot() -> &'static str {
    match read_trimmed("/proc/cmdline").as_deref() {
        Some(cmd) if cmd.split_ascii_whitespace().any(|arg| arg == "rauc.slot=A") => "Slot A (p2)",
        Some(cmd) if cmd.split_ascii_whitespace().any(|arg| arg == "rauc.slot=B") => "Slot B (p3)",
        _ => "Standard",
    }
}
// Read only the small relay snapshot for live polling. A dead bridge can leave
// markers behind, so expire a sample after two missed two-second updates.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct MediaSample {
    ms: u32,
    phone: u32,
    sent: u32,
    acked: u32,
    full_ms: u32,
    bytes: u64,
    fps: u8,
    peak_tenths: u32,
    audio: bool,
    codec: u8,
    hz: u32,
    channels: u8,
    underflows: u32,
    stalls: u32,
}

fn media_sample() -> Option<MediaSample> {
    let bridge = bridge_dir();
    if !bridge.join("video.sock.streaming").is_file() {
        return None;
    }
    let file = std::fs::File::open(bridge.join("video.sock.rate")).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.modified().ok()?.elapsed().ok()? > Duration::from_secs(5) {
        return None;
    }
    let sample: MediaSample = serde_json::from_reader(file.take(512)).ok()?;
    (sample.ms > 0 && sample.full_ms <= sample.ms && sample.codec <= 3
        && sample.channels <= 2 && matches!(sample.fps, 0 | 30 | 60)).then_some(sample)
}

fn diag_json(private: bool) -> String {
    let temp_c = read_trimmed("/sys/class/thermal/thermal_zone0/temp")
        .and_then(|s| s.parse::<f64>().ok())
        .map(|m| format!("{:.1}", m / 1000.0))
        .unwrap_or_else(|| "n/a".into());
    let throttled = Command::new("vcgencmd")
        .arg("get_throttled")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .trim_start_matches("throttled=")
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "n/a".into());
    let uptime_s = read_trimmed("/proc/uptime")
        .and_then(|s| {
            s.split_whitespace()
                .next()
                .and_then(|v| v.parse::<f64>().ok())
        })
        .map(|v| v as u64)
        .unwrap_or(0);
    let bridge = bridge_dir();
    let display = current_display()
        .map(|g| {
            format!(
                "{}x{} (margins {}x{})",
                g.width, g.height, g.margin_w, g.margin_h
            )
        })
        .unwrap_or_else(|| "Waiting for radio".into());
    let theme = tarmac_config::options().theme;
    let lighting = Lighting::read(&bridge, &dir(), &theme);
    let guidance = read_trimmed(bridge.join("video.sock.guidance.fmt"))
        .map(|s| {
            let p: Vec<&str> = s.split_whitespace().collect();
            if p.len() >= 2 {
                format!(
                    "{} Hz {}",
                    p[0],
                    if p[1] == "1" { "mono" } else { "stereo" }
                )
            } else {
                s
            }
        })
        .unwrap_or_else(|| "inactive".into());
    // RTSP setup creates the input socket before a phone sends any video.
    let airplay = bridge.join("video.sock.airplay").exists();
    let carplay = !airplay && bridge.join("video.sock.touch").exists();
    let streaming = bridge.join("video.sock.streaming").exists();
    let usb_online =
        read_trimmed("/sys/module/aa_bulk/parameters/usb_online").unwrap_or_else(|| "—".into());
    let accessory = read_trimmed("/sys/module/aa_bulk/parameters/accessory_active")
        .unwrap_or_else(|| "—".into());
    let rx_bytes =
        read_trimmed("/sys/module/aa_bulk/parameters/rx_bytes").unwrap_or_else(|| "0".into());
    let tx_bytes =
        read_trimmed("/sys/module/aa_bulk/parameters/tx_bytes").unwrap_or_else(|| "0".into());
    let mut status = serde_json::json!({
        "version": APP_VERSION, "build": APP_BUILD, "slot": os_slot(),
        "temp_c": temp_c, "throttled": throttled, "uptime_s": uptime_s,
        "display": display, "night_mode": tarmac_config::mode_label(lighting.radio),
        "theme": theme, "requested_mode": tarmac_config::mode_label(lighting.requested),
        "dashboard_mode": tarmac_config::mode_label(lighting.dashboard), "solar": lighting.solar,
        "dashboard_season": lighting.season,
        "guidance": guidance, "carplay_active": carplay && streaming,
        "airplay_active": airplay && streaming, "carplay_connecting": carplay && !streaming,
        "airplay_connecting": airplay && !streaming, "usb_online": usb_online,
        "accessory_active": accessory, "rx_bytes": rx_bytes, "tx_bytes": tx_bytes,
        "services": {
            "aa": service_state("carfluxoid-aa"), "radio": service_state("carfluxoid-radio"),
            "dashboard": service_state("carfluxoid-dashboard"), "diag": service_state("carfluxoid-car-diag")
        }
    });
    if private {
        for (key, file, fallback) in [
            ("bt_mac", "video.sock.btmac", "—"),
            ("gps", "video.sock.gps", "No fix"),
            ("gps_carplay", "video.sock.gps_cp", "Not requested"),
        ] {
            status[key] = read_trimmed(bridge.join(file)).unwrap_or_else(|| fallback.into()).into();
        }
    }
    status.to_string()
}
fn read_logs(query: &str) -> String {
    let which = query
        .split('&')
        .find_map(|p| p.strip_prefix("which="))
        .unwrap_or("prev");
    let (label, path) = match which {
        "connection" => return connection::report(),
        "current" => ("car-diag.log", diag_dir().join("car-diag.log")),
        "session" => ("session.log", bridge_dir().join("session.log")),
        "web" => (
            "carfluxoid-web.log",
            PathBuf::from("/var/log/carfluxoid-web.log"),
        ),
        "dashboard" => (
            "carfluxoid-dashboard.log",
            PathBuf::from("/var/log/carfluxoid-dashboard.log"),
        ),
        _ => ("car-diag.prev.log", diag_dir().join("car-diag.prev.log")),
    };
    read_tail(&path, MAX_LOG_BYTES)
        .unwrap_or_else(|| format!("No log available for {label} ({}).\n", path.display()))
}
fn reply(s: &mut TcpStream, code: &str, mime: &str, data: &[u8]) {
    let header = format!(
        "HTTP/1.1 {code}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\n\r\n",
        data.len()
    );
    let _ = s.write_all(header.as_bytes());
    let _ = s.write_all(data);
}
fn extract_mac_body(body: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(body).ok()?.trim();
    if let Some(m) = crate::obd::valid_mac(text) {
        return Some(m);
    }
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    v.get("mac")?.as_str().and_then(crate::obd::valid_mac)
}
fn extract_unix_body(body: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(body).ok()?.trim();
    if let Ok(n) = text.parse::<u64>() {
        return Some(n);
    }
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    v.get("unix")?.as_u64()
}
fn current_display() -> Option<tarmac_config::display::DisplayGeometry> {
    tarmac_config::display::DisplayGeometry::parse(&read_trimmed(
        bridge_dir().join("video.sock.display"),
    )?)
}

fn is_calibration_state(state: &str) -> bool {
    matches!(
        state,
        "ready"
            | "loaded"
            | "preparing"
            | "first"
            | "second"
            | "third"
            | "saved"
            | "cleared"
            | "cancelled"
            | "timeout"
            | "inactive"
            | "invalid"
            | "moving"
            | "unavailable"
            | "write_failed"
    )
}

fn calibration_status() -> String {
    let display = current_display();
    let status = display.and_then(|_| read_trimmed(bridge_dir().join("video.sock.calibration")));
    let (state, saved) = match status.as_deref().and_then(|s| s.split_once(' ')) {
        Some((state, saved @ ("0" | "1"))) if is_calibration_state(state) => (state, saved == "1"),
        _ => ("offline", false),
    };
    serde_json::json!({
        "state":state, "saved":saved,
        "canvas":display.map(|g| g.canvas()),
        "visible":display.map(|g| g.visible_size()),
        "input":display.and_then(|g| g.touch),
    })
    .to_string()
}

// Only these display controls may reach the shared AA control socket.
fn projection_command(body: &[u8]) -> Option<Vec<u8>> {
    Some(match body {
        b"restart-video" => vec![11],
        b"refresh-picture" => vec![19],
        b"touch-auto" => vec![12],
        b"touch-grid" => vec![13],
        b"touch-video" => vec![14],
        b"calibrate-start" => vec![16],
        b"calibrate-cancel" => vec![17],
        b"calibrate-clear" => vec![18],
        _ => {
            let value = body.strip_prefix(b"touch-visible:")?;
            let trim = std::str::from_utf8(value).ok()?.parse::<i16>().ok()?;
            if !(-100..=100).contains(&trim) {
                return None;
            }
            vec![15, (trim + 100) as u8]
        }
    })
}

fn handle(mut s: TcpStream) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(15)))?;
    s.set_write_timeout(Some(Duration::from_secs(15)))?;
    let mut data = Vec::new();
    let mut block = [0; 4096];
    let end;
    loop {
        let n = s.read(&mut block)?;
        if n == 0 {
            return Ok(());
        }
        data.extend_from_slice(&block[..n]);
        if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            end = i + 4;
            break;
        }
        if data.len() > 8192 {
            return Ok(());
        }
    }
    let header = String::from_utf8_lossy(&data[..end]).to_string();
    let mut first = header.lines().next().unwrap_or("").split_whitespace();
    let method = first.next().unwrap_or("");
    let raw_target = first.next().unwrap_or("");
    let (path, query) = raw_target.split_once('?').unwrap_or((raw_target, ""));
    let host = header
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("host"))
        .map(|(_, v)| v.trim())
        .unwrap_or("");
    // An SSH forward on the developer image may use a different local port.
    if host != "127.0.0.1"
        && !host
            .parse::<std::net::SocketAddrV4>()
            .is_ok_and(|addr| *addr.ip() == std::net::Ipv4Addr::LOCALHOST)
    {
        reply(
            &mut s,
            "403 Forbidden",
            "text/plain",
            b"Loopback Host required",
        );
        return Ok(());
    }
    if method != "GET" {
        let origin = header
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("origin"))
            .map(|(_, v)| v.trim());

        if origin.is_some_and(|o| o != format!("http://{host}")) {
            reply(&mut s, "403 Forbidden", "text/plain", b"Origin refused");
            return Ok(());
        }
    }
    let size = header
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        .unwrap_or(0);

    if size > 128 * 1024 {
        reply(
            &mut s,
            "413 Payload Too Large",
            "text/plain",
            b"Body limit is 128 KiB",
        );
        return Ok(());
    }
    while data.len() - end < size {
        let n = s.read(&mut block)?;
        if n == 0 {
            return Ok(());
        }
        data.extend_from_slice(&block[..n]);
    }
    let body = &data[end..end + size];
    match (method, path) {
        ("GET", "/owner.css") => reply(
            &mut s,
            "200 OK",
            "text/css",
            include_bytes!("../../../../supervisor/assets/owner.css"),
        ),
        ("GET", "/health") => reply(&mut s, "200 OK", "text/plain", b"Tarmac settings ready"),
        ("GET", "/") => reply(
            &mut s,
            "200 OK",
            "text/html; charset=utf-8",
            HTML.as_bytes(),
        ),
        ("GET", "/sim") => reply(
            &mut s,
            "200 OK",
            "text/html; charset=utf-8",
            SIM_HTML.as_bytes(),
        ),
        ("GET", "/name") => reply(
            &mut s,
            "200 OK",
            "text/plain; charset=utf-8",
            oem_name().as_bytes(),
        ),
        ("GET", "/api/names") => {
            let wifi = read_trimmed(dir().join("wifi-name.txt")).unwrap_or_else(|| "Tarmac".into());
            let names = serde_json::json!({"wifi": wifi, "bluetooth": tarmac_config::bluetooth_name()});
            reply(&mut s, "200 OK", "application/json", names.to_string().as_bytes());
        }
        ("PUT", "/api/names") => {
            // Only the authenticated supervisor route can rename a radio.
            // Keep the same filename allowlist and input rules as the car.
            let change = std::str::from_utf8(body).ok()
                .and_then(|text| text.split_once('='))
                .filter(|(_, value)| tarmac_config::valid_radio_name(value));
            match change {
                Some((kind @ ("wifi" | "bluetooth"), value)) => {
                    if save(&format!("{kind}-name.txt"), format!("{value}\n").as_bytes()).is_ok() {
                        reply(&mut s, "200 OK", "text/plain", b"OK");
                    } else {
                        reply(&mut s, "507 Insufficient Storage", "text/plain", b"Could not save the name.");
                    }
                }
                _ => reply(&mut s, "400 Bad Request", "text/plain",
                    b"Start with a letter or number. Use 1-32 English letters, numbers, spaces, dots, dashes or underscores."),
            }
        }
        ("GET", "/options") => reply(
            &mut s,
            "200 OK",
            "application/json",
            options_json(current_display()).as_bytes(),
        ),
        ("GET", "/api/media") => reply(
            &mut s,
            "200 OK",
            "application/json",
            &serde_json::to_vec(&media_sample()).unwrap(),
        ),
        ("GET", "/diag" | "/api/display") => reply(
            &mut s,
            "200 OK",
            "application/json; charset=utf-8",
            diag_json(path == "/diag").as_bytes(),
        ),
        ("GET", "/logs") => reply(
            &mut s,
            "200 OK",
            "text/plain; charset=utf-8",
            read_logs(query).as_bytes(),
        ),
        ("GET", "/api/calibration") => reply(
            &mut s,
            "200 OK",
            "application/json",
            calibration_status().as_bytes(),
        ),
        ("POST", "/api/projection") => {
            let Some(command) = projection_command(body) else {
                reply(&mut s, "400 Bad Request", "text/plain", b"Unknown request.");
                return Ok(());
            };
            let bridge = bridge_dir();
            let queued = bridge.join("video.sock.display").is_file()
                && (body != b"refresh-picture" || bridge.join("video.sock.streaming").is_file())
                && std::os::unix::net::UnixDatagram::unbound()
                    .and_then(|socket| {
                        socket.set_nonblocking(true)?;
                        socket.send_to(&command, bridge.join("video.sock.control"))
                    })
                    .is_ok_and(|n| n == command.len());
            if queued {
                reply(&mut s, "202 Accepted", "text/plain", b"Request sent.");
            } else {
                reply(
                    &mut s,
                    "503 Service Unavailable",
                    "text/plain",
                    b"Open Android Auto and try again.",
                );
            }
        }
        ("PUT", "/options" | "/dashboard-solar" | "/api/motion-lock") => {
            let boolean = matches!(body, b"true" | b"false");
            let (file, valid) = match (path, query) {
                // The supervisor allows guest writes to /options, including
                // its query string. Keep this opt-out on a private route.
                ("/api/motion-lock", _) => (tarmac_config::MOTION_LOCK_FILE, boolean),
                ("/dashboard-solar", _) => (SOLAR_FILE, boolean),
                ("/options", "field=dashboard_season") => (
                    SEASON_FILE,
                    std::str::from_utf8(body).is_ok_and(tarmac_config::lighting::valid_season),
                ),
                ("/options", "field=pcm_calls") => (tarmac_config::PCM_CALLS_FILE, boolean),
                ("/options", "field=voice_calls") => (tarmac_config::VOICE_CALLS_FILE, boolean),
                ("/options", "field=phone_play_pause") => (PHONE_PLAY_PAUSE_FILE, boolean),
                _ => (
                    "options.txt",
                    body.len() <= 1024 && std::str::from_utf8(body).is_ok_and(valid_options),
                ),
            };
            if !valid {
                reply(&mut s, "400 Bad Request", "text/plain", b"Invalid options");
            } else {
                let expected = query.strip_prefix("layout=").filter(|_| file == "options.txt");
                match save_for_layout(file, body, expected) {
                    Ok(()) => reply(&mut s, "200 OK", "text/plain", b"OK"),
                    Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => reply(
                        &mut s, "409 Conflict", "text/plain",
                        b"The active screen changed. Reload to check its layout before saving.",
                    ),
                    Err(e) => {
                        eprintln!("WEB_SETTINGS_SAVE {path}: {e}");
                        reply(
                            &mut s,
                            "507 Insufficient Storage",
                            "text/plain",
                            b"Could not save settings",
                        )
                    }
                }
            }
        }
        ("GET", "/logo.png") => reply(&mut s, "200 OK", "image/png", &logo().0),
        ("PUT", "/name") | ("PUT", "/logo.png") => {
            let valid = if path == "/name" {
                std::str::from_utf8(body).map(valid_name).unwrap_or(false)
            } else {
                decode_logo(body).is_some()
            };
            if !valid {
                reply(&mut s,"400 Bad Request","text/plain; charset=utf-8",b"Use a 1-32 character name and a square PNG from 64 to 512 pixels up to 128 KiB.");
            } else {
                match save(
                    if path == "/name" {
                        "app-name.txt"
                    } else {
                        "logo.png"
                    },
                    body,
                ) {
                    Ok(()) => reply(&mut s, "200 OK", "text/plain", b"OK"),
                    Err(e) => {
                        eprintln!("WEB_SETTINGS_SAVE {path}: {e}");
                        reply(
                            &mut s,
                            "507 Insufficient Storage",
                            "text/plain",
                            b"Could not confirm save. Reload and check the setting.",
                        )
                    }
                }
            }
        }
        ("POST", "/reset") => match reset() {
            Ok(()) => reply(&mut s, "200 OK", "text/plain", b"OK"),
            Err(e) => {
                eprintln!("WEB_SETTINGS_RESET: {e}");
                reply(
                    &mut s,
                    "500 Internal Server Error",
                    "text/plain",
                    b"Could not reset all settings.",
                )
            }
        },
        ("OPTIONS", _) => reply(&mut s, "204 No Content", "text/plain", b""),
        ("GET", "/api/obd/live") => reply(
            &mut s,
            "200 OK",
            "application/json; charset=utf-8",
            crate::obd::live_json().as_bytes(),
        ),
        ("GET", "/api/obd/devices") => reply(
            &mut s,
            "200 OK",
            "application/json; charset=utf-8",
            crate::obd::devices_json().as_bytes(),
        ),
        ("POST", "/api/obd/scan") => match crate::obd::scan_devices_sync() {
            Ok(json) => reply(
                &mut s,
                "200 OK",
                "application/json; charset=utf-8",
                json.as_bytes(),
            ),
            Err(err) => reply(
                &mut s,
                "500 Internal Server Error",
                "text/plain; charset=utf-8",
                err.as_bytes(),
            ),
        },
        ("POST", "/api/obd/connect") => {
            match extract_mac_body(body)
                .ok_or_else(|| "Invalid Bluetooth address.".to_string())
                .and_then(|m| crate::obd::request_connect(&m))
            {
                Ok(()) => reply(
                    &mut s,
                    "200 OK",
                    "application/json; charset=utf-8",
                    crate::obd::live_json().as_bytes(),
                ),
                Err(err) => reply(
                    &mut s,
                    "400 Bad Request",
                    "text/plain; charset=utf-8",
                    err.as_bytes(),
                ),
            }
        }
        ("POST", "/api/obd/disconnect") => {
            crate::obd::request_disconnect();
            reply(
                &mut s,
                "200 OK",
                "application/json; charset=utf-8",
                crate::obd::live_json().as_bytes(),
            );
        }
        ("POST", "/api/obd/dtc/read") => {
            crate::obd::request_read_dtcs();
            reply(
                &mut s,
                "200 OK",
                "application/json; charset=utf-8",
                crate::obd::live_json().as_bytes(),
            );
        }
        ("POST", "/api/obd/dtc/clear") => {
            crate::obd::request_clear_dtcs();
            reply(
                &mut s,
                "200 OK",
                "application/json; charset=utf-8",
                crate::obd::live_json().as_bytes(),
            );
        }
        ("POST", "/api/obd/uds/scan") => reply(
            &mut s,
            "200 OK",
            "application/json; charset=utf-8",
            crate::obd::request_uds_scan().as_bytes(),
        ),
        ("POST", "/api/obd/sim") => match crate::obd::apply_simulated_json(body) {
            Ok(json) => reply(
                &mut s,
                "200 OK",
                "application/json; charset=utf-8",
                json.as_bytes(),
            ),
            Err(err) => reply(
                &mut s,
                "400 Bad Request",
                "text/plain; charset=utf-8",
                err.as_bytes(),
            ),
        },
        ("POST", "/api/obd/sim/stop") => reply(
            &mut s,
            "200 OK",
            "application/json; charset=utf-8",
            crate::obd::stop_simulation().as_bytes(),
        ),
        ("POST", "/api/alert/test") => {
            let kind = query
                .split('&')
                .find_map(|p| p.strip_prefix("kind="))
                .unwrap_or("fap");
            let payload = match kind {
                "warm" => "info|ENGINE WARM|Coolant 176 °F\n",
                "overheat" => "critical|ENGINE OVERHEATING|Coolant 219 °F · Slow down\n",
                "dtc" => "critical|NEW TROUBLE CODE · P0401|Insufficient EGR flow\n",
                _ => "critical|DPF REGENERATION|Exhaust 1155 °F\n",
            };
            let dst = bridge_dir().join("alert-test.txt");
            let _ = std::fs::write(&dst, payload);
            reply(
                &mut s,
                "200 OK",
                "application/json; charset=utf-8",
                br#"{"ok":true}"#,
            );
        }
        ("POST", "/api/time") => {
            match extract_unix_body(body)
                .ok_or_else(|| "Invalid Unix timestamp.".to_string())
                .and_then(crate::obd::sync_system_time)
            {
                Ok(ts) => reply(
                    &mut s,
                    "200 OK",
                    "application/json; charset=utf-8",
                    format!(r#"{{"unix":{ts}}}"#).as_bytes(),
                ),
                Err(err) => reply(
                    &mut s,
                    "400 Bad Request",
                    "text/plain; charset=utf-8",
                    err.as_bytes(),
                ),
            }
        }
        ("POST", "/api/trips/finish") => {
            crate::obd::request_finish_trip();
            reply(
                &mut s,
                "200 OK",
                "application/json; charset=utf-8",
                crate::obd::live_json().as_bytes(),
            );
        }
        // Private like trip exports. The supervisor only permits authenticated
        // browsers to reach this route. Never include it in /api/display.
        ("GET", "/api/parking") => {
            let position = crate::obd::read_car_gps().map(|fix| serde_json::json!({
                "lat": fix.lat, "lon": fix.lon, "age": fix.gps_age_s,
            }));
            reply(&mut s, "200 OK", "application/json", serde_json::json!(position).to_string().as_bytes());
        }
        ("GET", "/api/trips") => reply(
            &mut s,
            "200 OK",
            "application/json; charset=utf-8",
            crate::obd::list_trips_json().as_bytes(),
        ),
        ("GET", p) if p.starts_with("/api/trips/") => {
            let rest = &p["/api/trips/".len()..];
            if let Some(id) = rest.strip_suffix(".gpx") {
                match crate::obd::trip_to_gpx(id) {
                    Some(gpx) => reply(
                        &mut s,
                        "200 OK",
                        "application/gpx+xml; charset=utf-8",
                        gpx.as_bytes(),
                    ),
                    None => reply(&mut s, "404 Not Found", "text/plain", b"Trip not found"),
                }
            } else {
                match crate::obd::get_trip_json(rest) {
                    Some(json) => reply(
                        &mut s,
                        "200 OK",
                        "application/json; charset=utf-8",
                        json.as_bytes(),
                    ),
                    None => reply(&mut s, "404 Not Found", "text/plain", b"Trip not found"),
                }
            }
        }
        ("DELETE", p) if p.starts_with("/api/trips/") => {
            let id = &p["/api/trips/".len()..];
            if crate::obd::delete_trip(id) {
                reply(&mut s, "200 OK", "text/plain", b"OK");
            } else {
                reply(&mut s, "404 Not Found", "text/plain", b"Trip not found");
            }
        }
        _ => reply(&mut s, "404 Not Found", "text/plain", b"Not found"),
    }
    Ok(())
}
pub fn serve() -> std::io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:80")?;
    connection::start();
    crate::obd::start_background();
    eprintln!("WEB_SETTINGS_READY http://127.0.0.1");
    for stream in listener.incoming() {
        match stream {
            Ok(s) => {
                let _ = std::thread::Builder::new()
                    .name("http-req".into())
                    .spawn(move || {
                        if let Err(e) = handle(s) {
                            eprintln!("WEB_SETTINGS_REQUEST: {e}");
                        }
                    });
            }
            Err(e) => {
                eprintln!("WEB_SETTINGS_ACCEPT: {e}");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    Ok(())
}

/// Offline check. Never binds a port, reads device data or starts OBD.
pub fn self_test() -> std::io::Result<()> {
    if !HTML.contains("href=\"/maintenance\"") || !valid_options("max_resolution=480") {
        return Err(std::io::Error::other("settings self-test failed"));
    }
    Ok(())
}
