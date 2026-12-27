//! Settings, artwork and diagnostic codes shared by the standalone applications.
//! This crate has no network listeners, protocol runtime or UI dependencies.
pub mod display;
pub mod lighting;
use std::path::{Path, PathBuf};

/// Trust even slow wheel movement, but allow for GPS drift while parked.
pub fn vehicle_moving(connected: bool, speed_kmh: Option<f64>, gps_kmh: Option<f64>) -> bool {
    (connected && speed_kmh.is_some_and(|v| v > 0.0)) || gps_kmh.is_some_and(|v| v >= 2.0)
}

/// Seconds since boot stay stable when GPS corrects the Pi's system time.
pub fn uptime_secs() -> Option<u64> {
    let uptime = std::fs::read_to_string("/proc/uptime").ok()?;
    uptime.split_once('.')?.0.parse().ok()
}

/// AA NightModeData is the radio's choice of appearance. A missing
/// reading is distinct from an explicit request for daytime colors.
pub fn radio_night(path: impl AsRef<std::path::Path>) -> Option<bool> {
    match std::fs::read_to_string(path).ok()?.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

pub fn effective_night_mode(theme: &str, radio: Option<bool>) -> Option<bool> {
    match theme {
        "night" => Some(true),
        "day" => Some(false),
        _ => radio,
    }
}

pub fn mode_label(night: Option<bool>) -> &'static str {
    match night {
        Some(true) => "night",
        Some(false) => "day",
        None => "unknown",
    }
}

pub fn dir() -> PathBuf {
    std::env::var_os("AA_SETTINGS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/persist/aa-settings".into())
}

// Like dashboard-solar.txt, keep new preferences out of options.txt.
// A single unknown key invalidates the entire file on older OS versions.
pub const PHONE_PLAY_PAUSE_FILE: &str = "phone-play-pause.txt";
pub const VOICE_CALLS_FILE: &str = "voice-calls.txt";
pub const MOTION_LOCK_FILE: &str = "motion-lock.txt";

/// Only an explicit opt-out unlocks controls. Keep the byte comparison in
/// sync with the touch calibration and mapping checks in aa_phone.c.
pub fn motion_lock_enabled(folder: &Path) -> bool {
    !std::fs::read(folder.join(MOTION_LOCK_FILE)).is_ok_and(|value| value == b"false")
}

// The radio playback route is independent of the iPhone's codec offer.
pub fn voice_calls_in(folder: &Path) -> bool {
    std::fs::read_to_string(folder.join(VOICE_CALLS_FILE))
        .is_ok_and(|s| s.trim() == "true")
}

pub fn phone_play_pause() -> bool {
    phone_play_pause_in(&dir())
}

pub fn phone_play_pause_in(folder: &Path) -> bool {
    match std::fs::read_to_string(folder.join(PHONE_PLAY_PAUSE_FILE)) {
        Ok(value) => value.trim() == "true",
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

pub fn bluetooth_name() -> String {
    std::fs::read_to_string(dir().join("bluetooth-name.txt"))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| valid_name(s))
        .unwrap_or_else(|| "Tarmac".into())
}
pub fn oem_name() -> String {
    oem_name_in(&dir())
}

pub fn oem_name_in(folder: &Path) -> String {
    // The old settings form saved its placeholder "Car" on every edit.
    // Preserve custom names, including an explicit "Car" saved in the new UI.
    std::fs::read_to_string(folder.join("app-name.txt"))
        .ok()
        .or_else(|| {
            std::fs::read_to_string(folder.join("name.txt"))
                .ok()
                .filter(|name| name.trim() != "Car")
        })
        .map(|s| s.trim().to_owned())
        .filter(|s| valid_name(s))
        .unwrap_or_else(|| "Tarmac".into())
}
// An icon selection never overwrites the owner's last upload.
pub const ICON_CHOICE: &str = "app-icon.txt";

pub fn icon_choice(folder: &Path) -> &'static str {
    icon_choice_with_upload(folder, folder.join("logo.png").is_file())
}

pub fn icon_choice_with_upload(folder: &Path, available: bool) -> &'static str {
    let selected = std::fs::read_to_string(folder.join(ICON_CHOICE)).unwrap_or_default();
    match selected.trim() {
        "day" => "day",
        "night" => "night",
        "default" => "default",
        _ if available => "upload",
        _ => "default",
    }
}

pub fn logo() -> (Vec<u8>, &'static str) {
    let folder = dir();
    let stock = include_bytes!("../../assets/car.png");
    match icon_choice(&folder) {
        "day" => return (include_bytes!("../../assets/day-icon.png").to_vec(), "day"),
        "night" => return (include_bytes!("../../assets/night-icon.png").to_vec(), "night"),
        "default" => return (stock.to_vec(), "default"),
        _ => {}
    }
    let path = folder.join("logo.png");
    let source = match std::fs::read(&path) {
        Ok(png) if decode_logo(&png).is_some() => return (png, "custom"),
        Ok(_) => "invalid",
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => "missing",
        Err(error) => {
            eprintln!("CP_OEM_LOGO_READ {path:?}: {error}");
            "unreadable"
        }
    };
    (stock.to_vec(), source)
}
pub fn decode_logo(data: &[u8]) -> Option<image::DynamicImage> {
    dimensions(data)?;
    image::load_from_memory_with_format(data, image::ImageFormat::Png).ok()
}
pub fn projection_icons(logo: &[u8]) -> Vec<(u32, Vec<u8>)> {
    let Some(source) = decode_logo(logo) else {
        return Vec::new();
    };
    [120, 180, 256]
        .into_iter()
        .filter_map(|size| {
            let normalized = source
                .resize_exact(size, size, image::imageops::FilterType::Lanczos3)
                .into_rgba8();
            let mut png = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(normalized)
                .write_to(&mut png, image::ImageFormat::Png)
                .ok()?;
            Some((size, png.into_inner()))
        })
        .collect()
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarPosition {
    Left,
    Right,
    Bottom,
}
impl BarPosition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Bottom => "bottom",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Options {
    pub scale_percent: u32,
    pub max_resolution: u32,
    pub sidebar: BarPosition,
    pub assist_buttons: bool,
    pub return_button: bool,
    pub touch: bool,
    pub fps: u8,
    pub pcm_music: bool,
    pub pcm_calls: bool,
    pub theme: String,
    /// Pixels hidden by the head unit at the top/bottom of the AA video; None follows the AA margin.
    pub inset_top: Option<u16>,
    pub inset_bottom: Option<u16>,
    /// Read by aa-phone: rewrite the iPhone H.264 stream to POC type 2 for the Uconnect VPU.
    pub h264_poc2: bool,
    /// Automatically start CarPlay when the car head unit connects.
    pub auto_start: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            scale_percent: 100,
            max_resolution: 0,
            sidebar: BarPosition::Left,
            assist_buttons: true,
            return_button: true,
            touch: true,
            fps: 30,
            pcm_music: false,
            pcm_calls: false,
            theme: "auto".into(),
            inset_top: None,
            inset_bottom: None,
            h264_poc2: true,
            auto_start: true,
        }
    }
}
fn parse_inset(v: &str) -> Result<Option<u16>, ()> {
    if v == "auto" {
        return Ok(None);
    }
    let n: u16 = v.parse().map_err(|_| ())?;
    if n > 200 {
        return Err(());
    }
    Ok(Some(n))
}
fn inset_json(v: Option<u16>) -> String {
    v.map_or("auto".into(), |n| n.to_string())
}
impl Options {
    pub fn physical_size(&self, w: u16, h: u16) -> (u32, u32) {
        let width = 16000 / self.scale_percent;
        (width, (width * h as u32 / w.max(1) as u32).max(1))
    }
}
pub fn valid_options(text: &str) -> bool {
    parse_options(text).is_ok()
}
fn parse_options(text: &str) -> Result<Options, ()> {
    let mut o = Options::default();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let (key, value) = line.split_once('=').ok_or(())?;
        match (key.trim(), value.trim()) {
            ("scale_percent", v) if ["75", "85", "100", "115", "125", "150"].contains(&v) => {
                o.scale_percent = v.parse().map_err(|_| ())?
            }
            ("max_resolution", v) if ["0", "480", "720", "1080"].contains(&v) => {
                o.max_resolution = v.parse().map_err(|_| ())?
            }
            ("sidebar", "left") => o.sidebar = BarPosition::Left,
            ("sidebar", "right") => o.sidebar = BarPosition::Right,
            ("sidebar", "bottom") => o.sidebar = BarPosition::Bottom,
            ("pcm_music", "true") => o.pcm_music = true,
            ("pcm_music", "false") => o.pcm_music = false,
            ("return_button", "true") => o.return_button = true,
            ("return_button", "false") => o.return_button = false,
            ("touch", "true") => o.touch = true,
            ("touch", "false") => o.touch = false,
            ("assist_buttons", "true") => o.assist_buttons = true,
            ("assist_buttons", "false") => o.assist_buttons = false,
            ("fps", v) if ["10", "15", "20", "30"].contains(&v) => {
                o.fps = v.parse().map_err(|_| ())?
            }
            ("theme", v) if ["auto", "day", "night"].contains(&v) => o.theme = v.into(),
            ("inset_top", v) => o.inset_top = parse_inset(v)?,
            ("inset_bottom", v) => o.inset_bottom = parse_inset(v)?,
            ("h264_poc2", "1") => o.h264_poc2 = true,
            ("h264_poc2", "0") => o.h264_poc2 = false,
            ("auto_start", "true") | ("auto_start", "1") => o.auto_start = true,
            ("auto_start", "false") | ("auto_start", "0") => o.auto_start = false,
            _ => return Err(()),
        }
    }
    Ok(o)
}
// Keep options.txt readable after rolling back to a release that rejects
// unknown keys. Include the separate preference in the CarPlay revision.
pub const PCM_CALLS_FILE: &str = "pcm-calls.txt";
pub fn options() -> Options {
    options_in(&dir(), None)
}

fn global_options(folder: &Path) -> Options {
    let mut options = std::fs::read_to_string(folder.join("options.txt"))
        .ok()
        .and_then(|s| parse_options(&s).ok())
        .unwrap_or_default();
    options.pcm_calls = std::fs::read_to_string(folder.join(PCM_CALLS_FILE))
        .is_ok_and(|s| s.trim() == "true");
    options
}
/// Display profiles store only layout choices, never resolution negotiation
/// or device-wide settings. Equal canvas, crop and input grids share a profile.
pub fn layout_name(g: display::DisplayGeometry) -> String {
    let (touch_w, touch_h) = g.touch.unwrap_or_default();
    format!("layout-v1-{}-{}-{}-{}-{}-{}.txt",
        g.width, g.height, g.margin_w, g.margin_h, touch_w, touch_h)
}

pub fn is_layout_key(key: &str) -> bool {
    matches!(key, "scale_percent" | "sidebar" | "inset_top" | "inset_bottom")
}

pub fn layout_text(text: &str) -> String {
    let settings = parse_options(text).unwrap_or_default();
    format!("scale_percent={}\nsidebar={}\ninset_top={}\ninset_bottom={}\n",
        settings.scale_percent, settings.sidebar.as_str(),
        inset_json(settings.inset_top), inset_json(settings.inset_bottom))
}

pub fn options_for(geometry: Option<display::DisplayGeometry>) -> Options {
    options_in(&dir(), geometry)
}

pub fn options_in(folder: &Path, geometry: Option<display::DisplayGeometry>) -> Options {
    let mut settings = global_options(folder);
    if let Some(g) = geometry
        && let Ok(text) = std::fs::read_to_string(folder.join(layout_name(g)))
        && let Ok(profile) = parse_options(&text)
    {
        settings.scale_percent = profile.scale_percent;
        settings.sidebar = profile.sidebar;
        settings.inset_top = profile.inset_top;
        settings.inset_bottom = profile.inset_bottom;
    }
    settings
}

/// Reset the same preferences on the dashboard and phone. Preserve pairings,
/// trust, device names, calibration, trip history and other screen profiles.
pub fn reset_in(folder: &Path, geometry: Option<display::DisplayGeometry>) -> std::io::Result<()> {
    use std::fs;
    if !folder.try_exists()? {
        return Ok(());
    }
    let preferences = ["logo.png", ICON_CHOICE, "name.txt", "app-name.txt", "options.txt",
        lighting::SOLAR_FILE, lighting::SEASON_FILE, lighting::SEASON_DATE_FILE,
        PCM_CALLS_FILE, VOICE_CALLS_FILE, PHONE_PLAY_PAUSE_FILE, MOTION_LOCK_FILE];
    let profile = geometry.map(layout_name);
    for name in preferences.into_iter().chain(profile.as_deref()) {
        match fs::remove_file(folder.join(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            result => result?,
        }
    }
    fs::File::open(folder)?.sync_all()
}

pub fn options_json(geometry: Option<display::DisplayGeometry>) -> String {
    let o = options_for(geometry);
    // A form opened with a separate layout must never copy its controls
    // into global defaults if the radio disconnects before Save.
    let profile = geometry.map(layout_name)
        .filter(|name| dir().join(name).is_file())
        .map(|name| format!(r#","layout_id":"{name}""#))
        .unwrap_or_default();
    format!(
        r#"{{"sidebar":"{}","return_button":{},"touch":true,"fps":{},"theme":"{}","dashboard_solar":{},"dashboard_season":"{}","assist_buttons":{},"max_resolution":{},"scale_percent":{},"inset_top":"{}","inset_bottom":"{}","h264_poc2":{},"auto_start":{},"pcm_music":{},"pcm_calls":{},"voice_calls":{},"phone_play_pause":{},"motion_lock":{}{}}}"#,
        o.sidebar.as_str(),
        o.return_button,
        o.fps,
        o.theme,
        lighting::solar_enabled(&dir()),
        lighting::season_setting(&dir()),
        o.assist_buttons,
        o.max_resolution,
        o.scale_percent,
        inset_json(o.inset_top),
        inset_json(o.inset_bottom),
        o.h264_poc2,
        o.auto_start,
        o.pcm_music,
        o.pcm_calls,
        voice_calls_in(&dir()),
        phone_play_pause(),
        motion_lock_enabled(&dir()),
        profile
    )
}
fn dimensions(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 33
        || b.len() > 128 * 1024
        || &b[..8] != b"\x89PNG\r\n\x1a\n"
        || &b[12..16] != b"IHDR"
    {
        return None;
    }
    let w = u32::from_be_bytes(b[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(b[20..24].try_into().ok()?);
    if w != h || !(64..=512).contains(&w) {
        return None;
    }
    Some((w, h))
}
pub fn valid_radio_name(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 32 {
        return false;
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'.' | b'_' | b'-'))
}

pub fn valid_name(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= 32 && !s.chars().any(char::is_control)
}
pub fn describe_dtc(code: &str) -> &'static str {
    match code {
        "P0087" => "Fuel rail pressure too low",
        "P0088" => "Fuel rail pressure too high",
        "P0089" => "Fuel pressure regulator performance",
        "P0090" | "P0091" | "P0092" => "Fuel pressure regulator control circuit",
        "P0093" => "Large fuel system leak detected",
        "P0100" | "P0101" | "P0102" | "P0103" => "Mass airflow sensor",
        "P0105" | "P0106" | "P0107" | "P0108" => "Manifold pressure sensor",
        "P0110" | "P0111" | "P0112" | "P0113" => "Intake air temperature sensor",
        "P0128" => "Coolant below thermostat regulating temperature",
        "P0190" | "P0191" | "P0192" | "P0193" => "Fuel rail pressure sensor",
        "P0115" | "P0116" | "P0117" | "P0118" => "Engine coolant temperature sensor",
        "P0201" => "Cylinder 1 injector",
        "P0202" => "Cylinder 2 injector",
        "P0203" => "Cylinder 3 injector",
        "P0204" => "Cylinder 4 injector",
        "P0234" => "Turbo overboost",
        "P0235" | "P0236" | "P0237" | "P0238" => "Boost pressure sensor",
        "P0299" => "Turbo underboost",
        "P0300" => "Random or multiple cylinder misfire",
        "P0301" | "P0302" | "P0303" | "P0304" => "Cylinder misfire",
        "P0335" | "P0336" => "Crankshaft position sensor",
        "P0340" | "P0341" => "Camshaft position sensor",
        "P0380" | "P0670" => "Glow plug circuit",
        "P0401" => "Insufficient EGR flow",
        "P0402" => "Excessive EGR flow",
        "P0403" | "P0404" => "EGR valve control",
        "P0420" => "Catalyst efficiency below threshold",
        "P0480" | "P0481" => "Cooling fan control circuit",
        "P0500" => "Vehicle speed sensor",
        "P0560" => "System voltage malfunction",
        "P0562" => "Low system voltage",
        "P0563" => "High system voltage",
        "P2002" => "DPF efficiency below threshold",
        "P242F" => "Restricted DPF",
        "P2452" | "P2453" | "P2454" | "P2455" => "DPF differential pressure sensor",
        "P2463" => "Excess DPF soot",
        "P2563" => "VGT position sensor",
        _ if code.starts_with('U') => "Network communication fault",
        _ if code.starts_with('B') => "Body system trouble code",
        _ if code.starts_with('C') => "Chassis trouble code",
        _ if code.starts_with("P040") => "EGR system",
        _ if code.starts_with("P1") => "Manufacturer-specific powertrain code",
        _ if code.starts_with('P') => "Powertrain trouble code",
        _ => "Unknown trouble code",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn png_and_names() {
        assert!(valid_name("Peugeot"));
        assert!(!valid_name("\n"));
        assert!(!valid_name(&"x".repeat(33)));
        assert_eq!(
            dimensions(include_bytes!("../../assets/car.png")),
            Some((256, 256))
        );
        assert!(dimensions(b"bad").is_none());
    }
}
#[cfg(test)]
mod scale_tests {
    use super::*;
    #[test]
    fn scale_preserves_default_and_aspect() {
        for (percent, width) in [(75, 213), (100, 160), (125, 128), (150, 106)] {
            let o = parse_options(&format!("scale_percent={percent}")).unwrap();
            assert_eq!(o.physical_size(800, 480), (width, width * 480 / 800));
        }
        assert!(parse_options("scale_percent=0").is_err());
        assert!(parse_options("scale_percent=999").is_err());
    }
}

#[cfg(test)]
#[test]
fn custom_logo_is_rendered_at_carplay_sizes() {
    let mut source = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        128,
        128,
        image::Rgba([13, 73, 185, 255]),
    ))
    .write_to(&mut source, image::ImageFormat::Png)
    .unwrap();
    let variants = projection_icons(source.get_ref());
    assert_eq!(
        variants.iter().map(|(size, _)| *size).collect::<Vec<_>>(),
        [120, 180, 256]
    );
    for (size, png) in variants {
        let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .into_rgba8();
        assert_eq!(decoded.dimensions(), (size, size));
        assert_eq!(decoded.get_pixel(size / 2, size / 2).0, [13, 73, 185, 255]);
    }
}
