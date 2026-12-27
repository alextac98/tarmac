//! Dashboard settings persistence, live vehicle/Pi telemetry, and CarPlay lifecycle control.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    net::TcpStream,
    os::unix::{fs::MetadataExt, net::{UnixDatagram, UnixStream}},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime},
};

mod recovery;
mod station;

pub use tarmac_config::display::DisplayGeometry;
use tarmac_config::lighting::{Lighting, SEASON_DATE_FILE, SEASON_FILE, SOLAR_FILE};

#[derive(Clone, Debug)]
pub struct Paths {
    pub settings: PathBuf,
    pub assets: PathBuf,
    pub runtime: PathBuf,
    pub bridge: PathBuf,
    pub supervisor: PathBuf,
}

impl Default for Paths {
    fn default() -> Self {
        Self {
            settings: PathBuf::from("/var/lib/carfluxoid/settings"),
            assets: PathBuf::from("/opt/carfluxoid/assets"),
            runtime: PathBuf::from("/run/carfluxoid-ui"),
            bridge: PathBuf::from("/run/carfluxoid"),
            supervisor: PathBuf::from("/run/tarmac"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Telemetry {
    pub version: String,
    pub build: String,
    pub cpu_temp: String,
    pub gps_status: String,
    pub display_status: String,
}

#[derive(Clone, Debug)]
pub struct ObdHud {
    pub connected: bool,
    pub simulated: bool,
    pub dpf_regen: bool,
    pub status: String,
    pub rpm: String,
    pub rpm_ratio: f32,
    pub speed: String,
    pub gear: String,
    pub shift_hint: String, // "up" | "down" | ""
    pub power_torque: String,
    pub boost: String,
    pub boost_ratio: f32,
    pub coolant: String,
    pub coolant_f: f32,
    pub secondary_temp_f: Option<f64>,
    pub intake_temp: bool,
    pub battery_v: f32,
    pub fuel: String,
    pub fuel_ratio: f32,
    pub battery: String,
    pub consumption: String,
    pub rail_egr: String,
    pub dtc_summary: String,
}

#[derive(Clone, Debug)]
pub struct PerfHud {
    pub fuel_type: String,     // "diesel" | "petrol"
    pub rpm_num: String,
    pub rpm_ratio: f32,        // 0..1 against 5000 (diesel) or 7000 (petrol)
    pub shift_urgent: bool,    // true when near redline or over cold-engine limit
    pub shift_reason: String,  // "COLD" | "ECO" | "SPORT" | "LOW RPM" | ""
    pub speed_num: String,
    pub speed_mph: f32,
    pub power_hp: String,
    pub torque_lb_ft: String,
    pub pedal_pct: String,
    pub pedal_ratio: f32,
    pub coolant_state: String, // "cold" | "ready" | "hot" | ""
    pub coolant_label: String,
    pub g_lon: f32,
    pub g_lat: f32,
    pub g_total: f32,
    pub g_total_text: String,
    pub g_peak_text: String,
    pub g_axes_text: String,
    pub t_0_50: String,
    pub t_0_100: String,
    pub t_80_120: String,
    pub t_0_50_live: bool,
    pub t_0_100_live: bool,
    pub t_80_120_live: bool,
    pub vmax: String,
    // Voyage / Eco & Sante / Diag telemetry
    pub instant_mpg: String,
    pub avg_mpg: String,
    pub range_miles: String,
    pub eco_score: String,
    pub dpf_soot: String,
    pub dpf_temp: String,
    pub rail_psi: String,
    pub egr_pct: String,
    pub lambda_val: String,
    pub oil_temp: String,
    pub dtc_count: i32,
    pub dtc_list: String,
}

#[derive(Clone, Debug, Default)]
pub struct AlertFlash {
    pub active: bool,
    pub severity: String, // "critical" | "warning" | "info"
    pub title: String,
    pub subtitle: String,
}

#[derive(Debug, Default)]
struct AlertMonitor {
    active: Option<(AlertFlash, Instant)>,
    was_dpf_regen: bool,
    warm_armed: bool,
    warm_announced: bool,
    last_overheat_at: Option<Instant>,
    low_batt_since: Option<Instant>,
    last_low_batt_at: Option<Instant>,
    known_dtcs: BTreeSet<String>,
    dtc_ready: bool,

}

#[derive(Debug)]
struct PerfTracker {
    last_sample_at: Option<Instant>,
    last_speed_kmh: f64,
    smooth_g_lon: f64,
    smooth_g_lat: f64,
    g_peak: f64,
    vmax_kmh: f64,
    launch_armed: bool,
    launch_start: Option<Instant>,
    run_0_50_done: bool,
    best_0_50: Option<f64>,
    best_0_100: Option<f64>,
    reprise_armed: bool,
    reprise_start: Option<Instant>,
    best_80_120: Option<f64>,
}

impl Default for PerfTracker {
    fn default() -> Self {
        Self {
            last_sample_at: None,
            last_speed_kmh: 0.0,
            smooth_g_lon: 0.0,
            smooth_g_lat: 0.0,
            g_peak: 0.0,
            vmax_kmh: 0.0,
            launch_armed: true,
            launch_start: None,
            run_0_50_done: false,
            best_0_50: None,
            best_0_100: None,
            reprise_armed: true,
            reprise_start: None,
            best_80_120: None,
        }
    }
}

// Keep OBD, GPS and the trip tracker in their original SI units. Convert
// only presentation values so thresholds and stored data remain compatible.
fn miles(km: f64) -> f64 {
    km / 1.609344
}

fn fahrenheit(celsius: f64) -> f64 {
    celsius * 1.8 + 32.0
}

fn psi(bar: f64) -> f64 {
    bar * 14.503774
}

fn pound_feet(nm: f64) -> f64 {
    nm * 0.737562
}

fn us_mpg(liters_per_100km: f64) -> Option<f64> {
    (liters_per_100km.is_finite() && liters_per_100km > 0.0)
        .then(|| miles(100.0) * 3.785411784 / liters_per_100km)
}

fn format_thousands(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::with_capacity(s.len() + 2);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn extract_dtc_codes(sample: &serde_json::Value) -> Vec<String> {
    let mut codes = Vec::new();
    if let Some(entries) = sample["dtcs"].as_array() {
        for entry in entries {
            if let Some(code) = entry["code"].as_str() {
                let code = code.trim().to_ascii_uppercase();
                if !code.is_empty() && !codes.contains(&code) {
                    codes.push(code);
                }
            }
        }
    }
    codes
}

pub use tarmac_config::describe_dtc;

pub struct TripHud {
    pub active: bool,
    pub distance: String,
    pub duration: String,
    pub speed: String,
    pub reminder: String,
}

pub struct DashboardController {
    pub paths: Paths,
    pub active_page: String,
    history: Vec<String>,
    pub break_minutes: u32,
    break_trip: Option<String>,
    pub perf_tab: String, // "records" | "voyage" | "estimates" | "sante"
    pub dtc_clear_armed: bool,
    pub diag_feedback: String,
    pub edit_target: String,
    original_name: String,
    pub station: Option<station::Station>,
    pub station_ssid: String,
    pub test_on_save: bool,
    pub caps_lock: bool,
    pub last_shift: Option<Instant>,
    pub symbols: bool,
    pub draft: String,
    pub shift: bool,
    pub notice: String,
    pub display: DisplayGeometry,
    pub waiting_key: Option<(DisplayGeometry, String, bool, String)>,
    carplay_job: Option<Child>,
    auto_started_key: Option<(u64, i64, i64)>,
    auto_start_pending: Option<((u64, i64, i64), Instant)>,
    pub(crate) control_sock: Option<UnixDatagram>,
    preview_touch: recovery::PreviewTouch,
    pub(crate) pairing_socket: Option<UnixStream>,
    last_obd_sample: Cell<Option<(u64, i64, i64)>>,
    perf: RefCell<PerfTracker>,
    simulated_perf: RefCell<PerfTracker>,
    alerts: RefCell<AlertMonitor>,
    pub dry_run: bool,
}

impl DashboardController {
    pub fn new(paths: Paths, dry_run: bool) -> Self {
        let control_sock = if dry_run {
            None
        } else {
            UnixDatagram::unbound().ok()
        };
        Self {
            paths,
            active_page: "home".into(),
            history: Vec::new(),
            break_minutes: 0,
            break_trip: None,
            perf_tab: "voyage".into(),
            dtc_clear_armed: false,
            diag_feedback: String::new(),
            edit_target: "wifi".into(),
            original_name: String::new(),
            station: dry_run.then(station::Station::preview),
            test_on_save: false,
            caps_lock: false,
            last_shift: None,
            station_ssid: String::new(),
            symbols: false,
            draft: String::new(),
            shift: false,
            notice: String::new(),
            display: DisplayGeometry::default(),
            waiting_key: None,
            carplay_job: None,
            auto_started_key: None,
            auto_start_pending: None,
            control_sock,
            preview_touch: recovery::PreviewTouch::default(),
            pairing_socket: None,
            last_obd_sample: Cell::new(None),
            perf: RefCell::new(PerfTracker::default()),
            simulated_perf: RefCell::new(PerfTracker::default()),
            alerts: RefCell::new(AlertMonitor::default()),
            dry_run,
        }
    }

    pub fn settings_section(page: &str) -> bool {
        matches!(page, "settings" | "display" | "touch" | "network" | "help" | "system")
    }

    pub fn opens_section(&self, destination: &str) -> bool {
        Self::settings_section(destination) && !self.history.iter().any(|page| page == destination)
    }

    pub fn navigate(&mut self, destination: &str) {
        self.cancel_preview_actions();
        // Both shortcuts always open the instruments, even after a diagnostic session.
        if destination == "perf" {
            self.perf_tab = "voyage".into();
        }
        if self.active_page == "keyboard" {
            self.draft = String::new();
            self.station_ssid = String::new();
            self.test_on_save = false;
            self.caps_lock = false;
            self.last_shift = None;
            self.symbols = false;
            self.edit_target = "wifi".into();
        }
        self.cancel_pending_auto_start();
        self.notice.clear();
        self.dtc_clear_armed = false;
        self.diag_feedback.clear();
        self.pairing_socket = None;
        if destination == "home" {
            self.history.clear();
            self.active_page = "home".into();
        } else if destination == "back" {
            self.active_page = self.history.pop().unwrap_or_else(|| "home".into());
        } else if let Some(index) = self.history.iter().position(|page| page == destination) {
            self.history.truncate(index);
            self.active_page = destination.to_owned();
        } else if Self::settings_section(destination)
            && let Some(index) = self.history.iter().position(|page| Self::settings_section(page))
        {
            // A shortcut from a task (such as picture recovery) switches tabs too.
            self.history.truncate(index);
            self.active_page = destination.to_owned();
        } else if Self::settings_section(destination) && Self::settings_section(&self.active_page) {
            self.active_page = destination.to_owned();
        } else if destination != self.active_page {
            self.history.push(std::mem::replace(&mut self.active_page, destination.to_owned()));
        }
        self.leave_disconnected_obd();
        self.refresh_station();
        if destination == "station" && self.station.as_ref().is_some_and(|s| s.concurrent && !s.busy()) {
            self.station_action(b'A');
        }
    }

    pub fn phone_section(&self) -> &'static str {
        match self.history.iter().rev().find(|page| page.as_str() != "join").map(String::as_str) {
            Some("icons") => "#icon",
            Some("picture") => "#picture",
            Some("touch" | "calibrate" | "mapping") => "#touch",
            Some("updates") => "#updates",
            Some("consent") => "#access",
            _ => "",
        }
    }

    pub fn page_title(&self) -> &'static str {
        match self.active_page.as_str() {
            page if Self::settings_section(page) => "Settings",
            "layout" => "CarPlay layout",
            "profile" => "Forget layout",
            "hide-app" => "CarPlay app",
            "icons" => "App icon",
            "background" => "Background",
            "reset" => "Reset settings",
            "station" | "forget-station" => "Maintenance Wi-Fi",
            "keyboard" if self.edit_target == "ssid" => "Network name",
            "keyboard" if self.edit_target == "password" => "Wi-Fi password",
            "keyboard" if self.edit_target == "app" => "CarPlay app name",
            "keyboard" if self.edit_target == "wifi" => "Hotspot name",
            "keyboard" => "Bluetooth name",
            "join" | "web" => "Phone settings",
            "consent" | "trust" => "Trust a browser",
            "forget" => "Revoke access",
            "connection" | "restart" => "Connection help",
            "picture" => "Picture recovery",
            "mapping" => "Touch mapping",
            "calibrate" | "clear-touch" => "Touch calibration",
            "updates" => "Software updates",
            "trip" => "This trip",
            "perf" => "Vehicle",
            _ => "Tarmac",
        }
    }

    pub fn pending_start(&self) -> bool {
        self.auto_start_pending.is_some()
    }

    pub fn resumable(&self) -> bool {
        self.paths.bridge.join("video.sock.resumable").is_file()
            && !self.paths.bridge.join("video.sock.airplay").exists()
    }

    pub fn private_drive(&self) -> bool {
        self.paths.bridge.join("private-drive").is_file()
    }

    pub fn set_private_drive(&mut self, enabled: bool) {
        if self.motion_locked() { return; }
        let marker = self.paths.bridge.join("private-drive");
        let result = if enabled {
            atomic_write(&marker, b"1", false)
        } else {
            fs::remove_file(&marker)
        };
        if result.is_ok() {
            self.set_break(0);
            self.notice.clear();
        } else {
            self.notice = "Could not change trip recording.".into();
        }
    }

    fn fresh_vehicle_data(meta: &fs::Metadata) -> bool {
        meta.modified().ok().and_then(|time| time.elapsed().ok())
            .is_some_and(|age| age <= Duration::from_secs(12))
    }

    fn read_snapshot(&self) -> Option<(fs::Metadata, serde_json::Value)> {
        // The worker replaces obd.json atomically. Read the timestamp and
        // values from the same open file even if the next sample arrives.
        let file = fs::File::open(self.paths.bridge.join("obd.json")).ok()?;
        let meta = file.metadata().ok()?;
        if !Self::fresh_vehicle_data(&meta) {
            return None;
        }
        let sample = serde_json::from_str(&std::io::read_to_string(file).ok()?).ok()?;
        Some((meta, sample))
    }

    fn snapshot(&self) -> Option<serde_json::Value> {
        self.read_snapshot().map(|(_, sample)| sample)
    }

    // Background polling and a UI refresh can see the same reading. Advance
    // timers and smooth G-force just once, even when Home never repaints.
    fn performance_sample(&self) -> serde_json::Value {
        let (key, sample) = match self.read_snapshot() {
            Some((m, sample)) => (Some((m.ino(), m.mtime(), m.mtime_nsec())), sample),
            None => (None, serde_json::Value::Null),
        };
        if self.last_obd_sample.replace(key) != key {
            self.record_performance(&sample);
        }
        sample
    }

    pub fn gps_available(&self) -> bool {
        self.snapshot().is_some_and(|s| s["gps"].is_object())
    }

    pub fn moving(&self) -> bool {
        if self.paths.bridge.join("video.sock.moving").exists() {
            return true;
        }
        // The preview's simulated gauges are for inspection while parked.
        if self.dry_run { return false; }
        // A stationary simulator can cover live OBD speed in obd.json.
        // Re-lock immediately even before the next live sample arrives.
        if fs::metadata(self.paths.bridge.join("video.sock.vehicle-moving"))
            .is_ok_and(|meta| Self::fresh_vehicle_data(&meta))
        {
            return true;
        }
        self.snapshot().is_some_and(|s| {
            tarmac_config::vehicle_moving(
                s["connected"] == true, s["speed_kmh"].as_f64(), s["gps"]["speed_kmh"].as_f64(),
            )
        })
    }

    pub fn motion_locked(&self) -> bool {
        self.moving() && tarmac_config::motion_lock_enabled(&self.paths.settings)
    }

    pub fn restrict_setup(&mut self) -> bool {
        // The read-only instruments stay available with the lock engaged.
        if self.active_page == "perf" {
            if self.perf_tab != "voyage" && self.motion_locked() {
                self.perf_tab = "voyage".into();
                self.dtc_clear_armed = false;
                self.diag_feedback.clear();
                return true;
            }
            return false;
        }
        let editing_network = self.active_page == "keyboard"
            && matches!(self.edit_target.as_str(), "ssid" | "password");
        if (!matches!(self.active_page.as_str(), "home" | "trip") && self.motion_locked())
            || (editing_network && !self.dry_run && (!self.paths.bridge.join("video.sock.display").exists()
                || self.maintenance_active()))
        {
            self.navigate("home");
            self.draft.clear();
            return true;
        }
        false
    }

    pub fn set_break(&mut self, minutes: u32) {
        if minutes != 0 && (self.motion_locked() || self.private_drive()) { return; }
        self.break_minutes = minutes;
        self.break_trip = None;
        self.update_break();
    }

    pub fn update_break(&mut self) {
        if self.break_minutes == 0 { return; }
        let Some(snapshot) = self.snapshot() else { return; };
        let trip = snapshot["active_trip"]["id"].as_str();
        if self.break_trip.is_some() && self.break_trip.as_deref() != trip {
            self.break_minutes = 0;
        }
        self.break_trip = trip.map(str::to_owned);
    }

    pub fn trip_hud(&self) -> TripHud {
        let snapshot = self.snapshot().unwrap_or_default();
        let trip = &snapshot["active_trip"];
        let speed = trip["avg_speed_kmh"].as_f64()
            .map(|v| format!("   ·   {:.0} mph avg", miles(v)))
            .unwrap_or_default();
        let elapsed = trip["duration_s"].as_u64().unwrap_or(0) / 60;
        let reminder = if self.break_minutes == 0 {
            "Break reminder".to_owned()
        } else if elapsed >= u64::from(self.break_minutes) {
            "Break due".to_owned()
        } else {
            format!("{} min to break", u64::from(self.break_minutes) - elapsed)
        };
        TripHud {
            active: trip.is_object() && !self.private_drive(),
            distance: trip["distance_km"].as_f64()
                .map(|v| format!("{:.1} mi", miles(v)))
                .unwrap_or_else(|| "—".into()),
            duration: if elapsed >= 60 {
                format!("{}h{:02}", elapsed / 60, elapsed % 60)
            } else {
                format!("{elapsed} min")
            },
            speed,
            reminder,
        }
    }

    fn performance(&self, sample: &serde_json::Value) -> &RefCell<PerfTracker> {
        if sample["transport"] == "sim" { &self.simulated_perf } else { &self.perf }
    }

    pub fn reset_perf(&self) {
        if let Some(sample) = self.snapshot() {
            *self.performance(&sample).borrow_mut() = PerfTracker::default();
        }
    }

    pub fn fuel_type(&self) -> String {
        match Self::read_trimmed(&self.paths.settings.join("fuel-type.txt")).as_deref() {
            Some("petrol") => "petrol".into(),
            _ => "diesel".into(),
        }
    }

    pub fn toggle_fuel_type(&self) {
        let next = if self.fuel_type() == "diesel" { "petrol" } else { "diesel" };
        let _ = atomic_write(&self.paths.settings.join("fuel-type.txt"), format!("{next}\n").as_bytes(), false);
    }

    fn compute_shift(
        fuel_type: &str,
        gear_num: Option<u8>,
        rpm_val: Option<f64>,
        speed_val: Option<f64>,
        pedal_val: Option<f64>,
        coolant_val: Option<f64>,
    ) -> (String, bool, String) {
        let (Some(g), Some(rpm)) = (gear_num, rpm_val) else {
            return (String::new(), false, String::new());
        };
        let spd = speed_val.unwrap_or(0.0);
        let pedal = pedal_val.unwrap_or(20.0);
        let cold = coolant_val.is_some_and(|c| c < 75.0);
        let is_diesel = fuel_type != "petrol";

        let (cold_up, eco_up, sport_up, urgent_up, down_rpm) = if is_diesel {
            // Fiat MultiJet Diesel: couple maxi dès 1750 tr, protège moteur froid & bi-masse
            (2000.0, 2150.0, 3200.0, 3800.0, 1300.0)
        } else {
            // Essence: plage plus large, zone rouge ~6500 tr
            (2500.0, 2800.0, 5500.0, 6100.0, 1500.0)
        };

        if (1..=5).contains(&g) {
            if cold && rpm >= cold_up {
                return ("up".into(), rpm >= cold_up + 300.0, "COLD ENGINE".into());
            }
            let target_up = if pedal >= 65.0 { sport_up } else { eco_up };
            if rpm >= target_up {
                let urgent = rpm >= urgent_up;
                let reason = if urgent {
                    "REDLINE"
                } else if pedal >= 65.0 {
                    "SPORT"
                } else {
                    "ECO"
                };
                return ("up".into(), urgent, reason.into());
            }
        }
        if (2..=6).contains(&g) && spd >= 12.0 && rpm <= down_rpm {
            return ("down".into(), false, "LOW RPM".into());
        }
        (String::new(), false, String::new())
    }

    pub fn read_trimmed(path: &Path) -> Option<String> {
        fs::read_to_string(path)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    pub fn negotiated_display(&self) -> DisplayGeometry {
        Self::read_trimmed(&self.paths.bridge.join("video.sock.display"))
            .and_then(|s| DisplayGeometry::parse(&s))
            .unwrap_or_default()
    }

    // Read both groups from the same sample. The receiver may replace the
    // snapshot while a frame is being prepared. Only top-level PIDs drive
    // the dials, even if the file also has GPS speed and trip statistics.
    pub fn vehicle_hud(&self) -> (ObdHud, PerfHud) {
        let sample = self.performance_sample();
        let codes = extract_dtc_codes(&sample);
        let fuel_type = self.fuel_type();
        (
            Self::obd_hud(&sample, &fuel_type, codes.len()),
            self.perf_hud(&sample, fuel_type, codes),
        )
    }

    fn obd_hud(sample: &serde_json::Value, ft: &str, dtc_count: usize) -> ObdHud {
        let connected = sample["connected"] == true;
        let dpf_regen = sample["dpf_regen_active"] == true;
        let state = sample["state"].as_str().unwrap_or("disconnected");
        let status = if connected {
            sample["adapter_name"].as_str()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or("OBD-II connected")
                .to_string()
        } else if state == "connecting" || state == "reconnecting" {
            "Connecting to OBD…".into()
        } else {
            "Pair in Tarmac settings".into()
        };
        let rpm_val = sample["rpm"].as_f64();
        let speed_val = sample["speed_kmh"].as_f64();
        let boost_val = sample["boost_bar"].as_f64();
        let fuel_val = sample["fuel_level_pct"].as_f64();
        let battery = sample["battery_v"].as_f64();
        let oil = sample["oil_c"].as_f64();
        let intake = sample["intake_c"].as_f64();
        let hp_val = sample["power_hp"].as_f64();
        let nm_val = sample["torque_nm"].as_f64();
        let rail_val = sample["rail_bar"].as_f64();
        let egr_val = sample["egr_pct"].as_f64();
        let lam_val = sample["lambda"].as_f64();
        let dpf_temp = sample["dpf_temp_c"].as_f64();
        // The receiver estimates gears 1–6 by speed/RPM ratio. Its "N" at
        // low speed cannot tell neutral from a car stopped in drive or park.
        let gear_num = sample["gear"].as_str()
            .and_then(|g| g.parse::<u8>().ok())
            .filter(|g| (1..=6).contains(g));
        let pedal_val = sample["pedal_pct"].as_f64().or_else(|| sample["throttle_pct"].as_f64());
        let coolant_val = sample["coolant_c"].as_f64();
        let max_rpm = if ft == "petrol" { 7000.0 } else { 5000.0 };
        let (shift_hint, _, _) = Self::compute_shift(ft, gear_num, rpm_val, speed_val, pedal_val, coolant_val);

        let power_torque = match (hp_val, nm_val) {
            (Some(hp), Some(nm)) => format!("{:.0} hp · {:.0} lb-ft", hp, pound_feet(nm)),
            (Some(hp), None) => format!("{:.0} hp", hp),
            _ => "—".into(),
        };
        let rail_egr = match (rail_val, egr_val) {
            (Some(r), Some(e)) => format!("Rail {:.0} psi · EGR {:.0}%", psi(r), e),
            (Some(r), None) => format!("Rail {:.0} psi", psi(r)),
            (None, Some(e)) => format!("EGR {:.0} %", e),
            (None, None) => "OBD-II".into(),
        };
        ObdHud {
            connected,
            simulated: sample["transport"] == "sim",
            dpf_regen,
            status,
            rpm: rpm_val
                .map(|v| format!("{:.0} rpm", v))
                .unwrap_or_else(|| "—".into()),
            rpm_ratio: rpm_val
                .map(|v| (v as f32 / max_rpm as f32).clamp(0.0, 1.0))
                .unwrap_or(0.0),
            speed: speed_val
                .map(|v| format!("{:.0} mph", miles(v)))
                .unwrap_or_else(|| "—".into()),
            gear: gear_num.map_or_else(|| "—".into(), |gear| gear.to_string()),
            shift_hint,
            power_torque,
            boost: boost_val
                .map(|v| format!("{:+.1} psi", psi(v)))
                .unwrap_or_else(|| "—".into()),
            boost_ratio: boost_val
                .map(|v| ((v as f32 + 0.2) / 1.8).clamp(0.0, 1.0))
                .unwrap_or(0.0),
            coolant_f: coolant_val.map(fahrenheit).unwrap_or_default() as f32,
            secondary_temp_f: oil.or(intake).map(fahrenheit),
            intake_temp: oil.is_none() && intake.is_some(),
            battery_v: battery.unwrap_or_default() as f32,
            coolant: coolant_val
                .map(|v| format!("{:.0} °F", fahrenheit(v)))
                .unwrap_or_else(|| "—".into()),
            fuel: fuel_val
                .map(|v| format!("{:.0} %", v))
                .unwrap_or_else(|| "—".into()),
            fuel_ratio: fuel_val
                .map(|v| (v as f32 / 100.0).clamp(0.0, 1.0))
                .unwrap_or(0.0),
            battery: battery
                .map(|v| format!("{:.1} V", v))
                .unwrap_or_else(|| "—".into()),
            consumption: sample["fuel_l_per_100km"].as_f64()
                .and_then(us_mpg)
                .map(|v| format!("{:.1}", v))
                .unwrap_or_else(|| "—".into()),
            rail_egr,
            dtc_summary: if dtc_count == 0 {
                match (dpf_temp, lam_val) {
                    (Some(t), Some(l)) => format!("DPF {:.0}°F · λ {:.2}", fahrenheit(t), l),
                    (Some(t), None) => format!("DPF {:.0}°F · No codes", fahrenheit(t)),
                    (None, Some(l)) => format!("λ {:.2} · No codes", l),
                    (None, None) => "No codes".into(),
                }
            } else {
                format!("Trouble codes · {dtc_count}")
            },
        }
    }

    fn record_performance(&self, sample: &serde_json::Value) {
        let connected = sample["connected"] == true;
        let speed_val = if connected { sample["speed_kmh"].as_f64() } else { None };
        let json_g_lon = if connected { sample["g_lon"].as_f64() } else { None };
        let json_g_lat = if connected { sample["g_lat"].as_f64() } else { None };

        let mut p = self.performance(sample).borrow_mut();
        let now = Instant::now();
        let spd = speed_val.unwrap_or(0.0).max(0.0);

        // Longitudinal & lateral G-force (direct from OBD/sim JSON, or derived from speed delta)
        if let Some(gl) = json_g_lon {
            p.smooth_g_lon = p.smooth_g_lon * 0.25 + gl.clamp(-1.5, 1.5) * 0.75;
        } else if let (Some(prev_t), Some(_)) = (p.last_sample_at, speed_val) {
            let dt = now.saturating_duration_since(prev_t).as_secs_f64();
            if dt >= 0.06 && dt <= 2.5 {
                let dv_ms = (spd - p.last_speed_kmh) / 3.6;
                let inst_g = (dv_ms / (dt * 9.81)).clamp(-1.3, 1.3);
                p.smooth_g_lon = p.smooth_g_lon * 0.45 + inst_g * 0.55;
            } else if dt > 2.5 {
                p.smooth_g_lon *= 0.5;
            }
        }
        if let Some(gt) = json_g_lat {
            p.smooth_g_lat = p.smooth_g_lat * 0.25 + gt.clamp(-1.5, 1.5) * 0.75;
        } else {
            p.smooth_g_lat *= 0.85;
        }
        if !connected || (spd < 0.5 && json_g_lon.is_none()) {
            p.smooth_g_lon *= 0.6;
            p.smooth_g_lat *= 0.6;
        }
        if p.smooth_g_lon.abs() < 0.015 { p.smooth_g_lon = 0.0; }
        if p.smooth_g_lat.abs() < 0.015 { p.smooth_g_lat = 0.0; }

        // Missing speed breaks the derivative. Reconnecting at highway speed
        // must not register acceleration from an assumed standstill.
        p.last_sample_at = speed_val.map(|_| now);
        p.last_speed_kmh = spd;

        let g_total = p.smooth_g_lon.hypot(p.smooth_g_lat);
        if g_total > p.g_peak {
            p.g_peak = g_total;
        }
        if spd > p.vmax_kmh {
            p.vmax_kmh = spd;
        }

        // Launch timers: 0-50 & 0-100 km/h
        if speed_val.is_none() {
            p.launch_armed = false;
            p.launch_start = None;
        } else if spd <= 1.5 {
            p.launch_armed = true;
            p.launch_start = None;
            p.run_0_50_done = false;
        } else if p.launch_armed && p.launch_start.is_none() && spd >= 3.0 {
            p.launch_start = Some(now);
            p.run_0_50_done = false;
        } else if let Some(t0) = p.launch_start {
            let el = now.saturating_duration_since(t0).as_secs_f64();
            if el > 30.0 {
                p.launch_start = None;
                p.launch_armed = false;
            } else {
                if !p.run_0_50_done && spd >= 50.0 {
                    p.run_0_50_done = true;
                    if el >= 1.2 && p.best_0_50.is_none_or(|b| el < b) {
                        p.best_0_50 = Some(el);
                    }
                }
                if spd >= 100.0 {
                    if el >= 3.5 && p.best_0_100.is_none_or(|b| el < b) {
                        p.best_0_100 = Some(el);
                    }
                    p.launch_start = None;
                    p.launch_armed = false;
                }
            }
        }

        // Reprise timer: 80-120 km/h
        if speed_val.is_none() {
            p.reprise_armed = false;
            p.reprise_start = None;
        } else if spd <= 78.0 {
            p.reprise_armed = true;
            p.reprise_start = None;
        } else if p.reprise_armed && p.reprise_start.is_none() && spd >= 80.0 && spd < 88.0 {
            p.reprise_start = Some(now);
        } else if let Some(t0) = p.reprise_start {
            let el = now.saturating_duration_since(t0).as_secs_f64();
            if el > 30.0 {
                p.reprise_start = None;
                p.reprise_armed = false;
            } else if spd >= 120.0 {
                if el >= 2.0 && p.best_80_120.is_none_or(|b| el < b) {
                    p.best_80_120 = Some(el);
                }
                p.reprise_start = None;
                p.reprise_armed = false;
            }
        }
    }

    fn perf_hud(&self, sample: &serde_json::Value, ft: String, codes: Vec<String>) -> PerfHud {
        let connected = sample["connected"] == true;
        let rpm_val = if connected { sample["rpm"].as_f64() } else { None };
        let speed_val = if connected { sample["speed_kmh"].as_f64() } else { None };
        let hp_val = if connected { sample["power_hp"].as_f64() } else { None };
        let nm_val = if connected { sample["torque_nm"].as_f64() } else { None };
        let pedal_val = if connected {
            sample["pedal_pct"].as_f64().or_else(|| sample["throttle_pct"].as_f64())
        } else {
            None
        };
        let coolant_val = if connected { sample["coolant_c"].as_f64() } else { None };
        let p = self.performance(sample).borrow();
        let now = Instant::now();
        let spd = speed_val.unwrap_or(0.0).max(0.0);
        let g_total = p.smooth_g_lon.hypot(p.smooth_g_lat);
        let launch_el = p.launch_start.map(|t0| now.saturating_duration_since(t0).as_secs_f64());
        let reprise_el = p.reprise_start.map(|t0| now.saturating_duration_since(t0).as_secs_f64());

        let t_0_50_live = launch_el.is_some() && !p.run_0_50_done;
        let t_0_100_live = launch_el.is_some();
        let t_80_120_live = reprise_el.is_some();

        let t_0_50 = if t_0_50_live {
            format!("{:.1} s", launch_el.unwrap_or(0.0))
        } else if let Some(b) = p.best_0_50 {
            format!("{:.1} s", b)
        } else if p.launch_armed && spd <= 1.5 {
            "Ready".into()
        } else {
            "—".into()
        };

        let t_0_100 = if t_0_100_live {
            format!("{:.1} s", launch_el.unwrap_or(0.0))
        } else if let Some(b) = p.best_0_100 {
            format!("{:.1} s", b)
        } else if p.launch_armed && spd <= 1.5 {
            "Ready".into()
        } else {
            "—".into()
        };

        let t_80_120 = if let Some(el) = reprise_el {
            format!("{:.1} s", el)
        } else if let Some(b) = p.best_80_120 {
            format!("{:.1} s", b)
        } else {
            "Auto".into()
        };

        let (coolant_state, coolant_label) = match coolant_val {
            Some(c) if c >= 100.0 => ("hot".into(), format!("{:.0} °F · HOT", fahrenheit(c))),
            Some(c) if c >= 75.0 => ("ready".into(), format!("{:.0} °F · READY", fahrenheit(c))),
            Some(c) => ("cold".into(), format!("{:.0} °F · COLD", fahrenheit(c))),
            None => (String::new(), "Coolant —".into()),
        };

        let max_rpm = if ft == "petrol" { 7000.0 } else { 5000.0 };
        let gear_num = sample["gear"].as_str().and_then(|g| g.parse::<u8>().ok());
        let (_, shift_urgent, shift_reason) = Self::compute_shift(
            &ft,
            gear_num,
            rpm_val,
            speed_val,
            pedal_val,
            coolant_val,
        );

        PerfHud {
            fuel_type: ft,
            rpm_num: rpm_val
                .map(|v| format_thousands(v.round() as i64))
                .unwrap_or_else(|| "—".into()),
            rpm_ratio: rpm_val
                .map(|v| (v as f32 / max_rpm as f32).clamp(0.0, 1.0))
                .unwrap_or(0.0),
            shift_urgent,
            shift_reason,
            speed_mph: miles(spd) as f32,
            speed_num: speed_val
                .map(|v| format!("{:.0}", miles(v)))
                .unwrap_or_else(|| "—".into()),
            power_hp: hp_val
                .map(|v| format!("{:.0} hp", v))
                .unwrap_or_else(|| "— hp".into()),
            torque_lb_ft: nm_val
                .map(|v| format!("{:.0} lb-ft", pound_feet(v)))
                .unwrap_or_else(|| "— lb-ft".into()),
            pedal_pct: pedal_val
                .map(|v| format!("{:.0} %", v))
                .unwrap_or_else(|| "—".into()),
            pedal_ratio: pedal_val
                .map(|v| (v as f32 / 100.0).clamp(0.0, 1.0))
                .unwrap_or(0.0),
            coolant_state,
            coolant_label,
            g_lon: p.smooth_g_lon as f32,
            g_lat: p.smooth_g_lat as f32,
            g_total: g_total as f32,
            g_total_text: if connected && (speed_val.is_some() || sample["g_lon"].is_number() || sample["g_lat"].is_number()) {
                format!("{g_total:.2} g")
            } else {
                "—".into()
            },
            g_peak_text: if p.g_peak > 0. { format!("{:.2} g", p.g_peak) } else { "—".into() },
            g_axes_text: format!("Lon {:+.2} · Lat {:+.2}", p.smooth_g_lon, p.smooth_g_lat),
            t_0_50,
            t_0_100,
            t_80_120,
            t_0_50_live,
            t_0_100_live,
            t_80_120_live,
            vmax: if p.vmax_kmh >= 1.0 {
                format!("{:.0} mph", miles(p.vmax_kmh))
            } else {
                "—".into()
            },
            instant_mpg: if connected {
                sample["fuel_l_per_100km"].as_f64()
                    .and_then(us_mpg)
                    .map(|v| format!("{:.1}", v))
                    .unwrap_or_else(|| "—".into())
            } else {
                "—".into()
            },
            avg_mpg: sample["active_trip"]["avg_l_per_100km"].as_f64()
                .and_then(us_mpg)
                .map(|v| format!("{:.1} mpg", v))
                .unwrap_or_else(|| "—".into()),
            range_miles: if connected {
                sample["fuel_level_pct"].as_f64()
                    .filter(|v| *v > 0.5)
                    .map(|pct| {
                        let avg = sample["active_trip"]["avg_l_per_100km"].as_f64().unwrap_or(5.4).max(3.5);
                        let liters = 50.0 * (pct / 100.0);
                        format!("~{:.0} mi", miles((liters / avg) * 100.0))
                    })
                    .unwrap_or_else(|| "—".into())
            } else {
                "—".into()
            },
            eco_score: sample["active_trip"]["eco_score"].as_f64()
                .map(|v| format!("{:.0} / 100", v))
                .unwrap_or_else(|| "—".into()),
            dpf_soot: if connected {
                sample["dpf_soot_pct"].as_f64()
                    .map(|v| format!("{:.0} %", v))
                    .unwrap_or_else(|| "—".into())
            } else {
                "—".into()
            },
            dpf_temp: if connected {
                sample["dpf_temp_c"].as_f64()
                    .map(|v| format!("{:.0} °F", fahrenheit(v)))
                    .unwrap_or_else(|| "—".into())
            } else {
                "—".into()
            },
            rail_psi: if connected {
                sample["rail_bar"].as_f64()
                    .map(|v| format!("{:.0} psi", psi(v)))
                    .unwrap_or_else(|| "—".into())
            } else {
                "—".into()
            },
            egr_pct: if connected {
                sample["egr_pct"].as_f64()
                    .map(|v| format!("{:.0} %", v))
                    .unwrap_or_else(|| "—".into())
            } else {
                "—".into()
            },
            lambda_val: if connected {
                sample["lambda"].as_f64()
                    .map(|v| format!("{:.2}", v))
                    .unwrap_or_else(|| "—".into())
            } else {
                "—".into()
            },
            oil_temp: if connected {
                sample["oil_c"].as_f64()
                    .map(|v| format!("{:.0} °F", fahrenheit(v)))
                    .unwrap_or_else(|| "—".into())
            } else {
                "—".into()
            },
            dtc_count: codes.len() as i32,
            dtc_list: {
                if codes.is_empty() {
                    "No trouble codes reported".into()
                } else {
                    codes
                        .into_iter()
                        .take(3)
                        .map(|c| format!("{c} · {}", describe_dtc(&c)))
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            },
        }
    }

    // A Pi can boot without a valid clock or local time zone. The receiver
    // supplies local wall time, refreshed on each iAP2 device time update.
    fn local_time(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        tarmac_config::lighting::phone_time(&self.paths.bridge).or_else(|| {
            if self.dry_run { chrono::DateTime::from_timestamp(1_797_536_520, 0) } else { None }
        })
    }

    pub fn clock(&self) -> (String, String, String) {
        let Some(time) = self.local_time() else {
            return (String::new(), String::new(), "Ready for CarPlay".into());
        };
        (
            time.format("%-I:%M").to_string(),
            time.format("%p").to_string(),
            time.format("%A, %B %-d").to_string(),
        )
    }

    /// Only show the actual hotspot credentials. The station configuration
    /// belongs to the supervisor and is never part of the dashboard.
    pub fn wifi_qr_payload(&self) -> Option<String> {
        let conf = fs::read_to_string("/run/hostapd.conf").unwrap_or_default();
        let ssid = conf.lines().find_map(|l| l.strip_prefix("ssid="))
            .map(str::to_owned).unwrap_or_else(|| self.radio_name("wifi"));
        let pass = conf.lines().find_map(|l| l.strip_prefix("wpa_passphrase="))
            .map(str::to_owned).or_else(|| {
                fs::read_to_string("/data/radio.env").ok()?.lines()
                    .find_map(|l| l.strip_prefix("AA_WIFI_PASSWORD=").map(str::to_owned))
            })?;
        wifi_payload(&ssid, &pass)
    }

    /// Track vehicle records and check alerts even while CarPlay is active.
    /// Returns `(current_flash, optional_aa_control_event: Some(9)=SHOW or Some(10)=HIDE)`.
    pub fn poll_vehicle(&self) -> (AlertFlash, Option<u8>) {
        let sample = self.performance_sample();
        let mut am = self.alerts.borrow_mut();
        let now = Instant::now();
        let mut ctrl_event: Option<u8> = None;

        // Auto-expire active alert flash after 4.5 seconds
        if let Some((_, started)) = am.active {
            if started.elapsed() >= Duration::from_millis(4500) {
                am.active = None;
                ctrl_event = Some(10); // ALERT_FLASH_HIDE -> return to CarPlay
            }
        }

        // Check manual test flash trigger written by POST /api/alert/test (works even with real Vgate or CarPlay active!)
        let trigger_path = self.paths.bridge.join("alert-test.txt");
        if let Ok(text) = fs::read_to_string(&trigger_path) {
            let _ = fs::remove_file(&trigger_path);
            let mut parts = text.trim().splitn(3, '|');
            let severity = parts.next().unwrap_or("critical").to_string();
            let title = parts.next().unwrap_or("DPF REGENERATION").to_string();
            let subtitle = parts
                .next()
                .unwrap_or("Exhaust 1155 °F")
                .to_string();
            let flash = AlertFlash {
                active: true,
                severity,
                title,
                subtitle,
            };
            am.active = Some((flash.clone(), now));
            return (flash, Some(9));
        }

        // Only vehicle telemetry drives automatic warnings. The explicit
        // Test alert button still works in the simulator.
        if sample["connected"] == true && sample["transport"] != "sim" {
            let dpf_regen = sample["dpf_regen_active"] == true;
            let coolant = sample["coolant_c"].as_f64();
            let batt = sample["battery_v"].as_f64();
            let rpm = sample["rpm"].as_f64().unwrap_or(0.0);
            let dtcs: BTreeSet<String> = extract_dtc_codes(&sample).into_iter().collect();

            let mut candidate: Option<AlertFlash> = None;

            // 1. FAP Regen rising edge
            if dpf_regen && !am.was_dpf_regen {
                let t = sample["dpf_temp_c"].as_f64()
                    .map(|c| format!("Exhaust {:.0} °F", fahrenheit(c)))
                    .unwrap_or_else(|| "Regeneration in progress".into());
                candidate = Some(AlertFlash {
                    active: true,
                    severity: "critical".into(),
                    title: "DPF REGENERATION".into(),
                    subtitle: t,
                });
            }
            am.was_dpf_regen = dpf_regen;

            // 2. Engine Warm (80 °C) & Overheat (>= 102 °C)
            if let Some(c) = coolant {
                if c < 68.0 {
                    am.warm_armed = true;
                    if c < 55.0 { am.warm_announced = false; }
                } else if c >= 80.0 && am.warm_armed && !am.warm_announced && candidate.is_none() {
                    am.warm_armed = false;
                    am.warm_announced = true;
                    candidate = Some(AlertFlash {
                        active: true,
                        severity: "info".into(),
                        title: "ENGINE WARM".into(),
                        subtitle: format!("Coolant {:.0} °F", fahrenheit(c)),
                    });
                }
                if c >= 102.0 && am.last_overheat_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(90)) {
                    am.last_overheat_at = Some(now);
                    candidate = Some(AlertFlash {
                        active: true,
                        severity: "critical".into(),
                        title: "ENGINE OVERHEATING".into(),
                        subtitle: format!("Coolant {:.0} °F · Slow down", fahrenheit(c)),
                    });
                }
            }

            // 3. Low alternator voltage while running (< 13.4 V sustained 6 s)
            if let Some(v) = batt {
                if rpm >= 450.0 && v > 6.0 && v < 13.4 {
                    let since = *am.low_batt_since.get_or_insert(now);
                    if since.elapsed() >= Duration::from_secs(6)
                        && am.last_low_batt_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(300))
                        && candidate.is_none()
                    {
                        am.last_low_batt_at = Some(now);
                        candidate = Some(AlertFlash {
                            active: true,
                            severity: "warning".into(),
                            title: "LOW CHARGING VOLTAGE".into(),
                            subtitle: format!("Alternator {:.2} V (below 13.4 V)", v),
                        });
                    }
                } else {
                    am.low_batt_since = None;
                }
            }

            // 4. New DTC detected
            if !am.dtc_ready {
                am.known_dtcs = dtcs;
                am.dtc_ready = true;
            } else {
                if let Some(new_code) = dtcs.difference(&am.known_dtcs).next().cloned() {
                    candidate = Some(AlertFlash {
                        active: true,
                        severity: "critical".into(),
                        title: format!("NEW TROUBLE CODE · {new_code}"),
                        subtitle: describe_dtc(&new_code).into(),
                    });
                }
                am.known_dtcs = dtcs;
            }

            // Routine notices belong on the dashboard. Leave navigation visible.
            if let Some(flash) = candidate
                && (flash.severity != "info" || !self.paths.bridge.join("video.sock.streaming").exists())
            {
                am.active = Some((flash, now));
                ctrl_event = Some(9); // ALERT_FLASH_SHOW
            }
        }

        let current = am
            .active
            .as_ref()
            .map(|(f, _)| f.clone())
            .unwrap_or_default();
        (current, ctrl_event)
    }

    pub fn active_alert_flash(&self) -> AlertFlash {
        let am = self.alerts.borrow();
        am.active
            .as_ref()
            .map(|(f, _)| f.clone())
            .unwrap_or_default()
    }

    pub fn dismiss_alert_flash(&mut self) {
        let had = self.alerts.borrow_mut().active.take().is_some();
        if had {
            self.shell_action(10);
        }
    }

    pub fn trigger_test_flash(&mut self) {
        let flash = AlertFlash {
            active: true,
            severity: "critical".into(),
            title: "DPF REGENERATION".into(),
            subtitle: "Test alert · Exhaust 1155 °F".into(),
        };
        self.alerts.borrow_mut().active = Some((flash, Instant::now()));
        self.shell_action(9);
    }

    pub fn request_obd_post(&mut self, endpoint: &str, ok_msg: &str) {
        if self.dry_run {
            self.diag_feedback = format!("{ok_msg} (preview)");
            return;
        }
        let req = format!(
            "POST {endpoint} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        match TcpStream::connect_timeout(
            &"127.0.0.1:80".parse().unwrap(),
            Duration::from_millis(600),
        ) {
            Ok(mut stream) => {
                let _ = stream.set_write_timeout(Some(Duration::from_millis(600)));
                if stream.write_all(req.as_bytes()).is_ok() {
                    self.diag_feedback = ok_msg.into();
                } else {
                    self.diag_feedback = "Could not send OBD request.".into();
                }
            }
            Err(_) => {
                self.diag_feedback = "OBD service unavailable.".into();
            }
        }
    }

    pub fn obd_connected(&self) -> bool {
        self.snapshot().is_some_and(|s| s["connected"] == true)
    }

    pub fn diagnostics_available(&self) -> bool {
        self.snapshot().is_some_and(|s| s["connected"] == true && s["transport"] != "sim")
    }

    pub fn leave_disconnected_obd(&mut self) {
        if self.active_page != "perf" { return; }
        let sample = self.snapshot().unwrap_or_default();
        if sample["connected"] != true {
            self.active_page = self.history.pop().unwrap_or_else(|| "home".into());
        }
        if sample["connected"] != true || sample["transport"] == "sim" {
            self.dtc_clear_armed = false;
            self.diag_feedback.clear();
        }
    }

    pub fn radio_name(&self, kind: &str) -> String {
        Self::read_trimmed(&self.paths.settings.join(format!("{kind}-name.txt")))
            .unwrap_or_else(|| "Tarmac".into())
    }

    fn layout_path(&self) -> PathBuf {
        self.paths.settings.join(tarmac_config::layout_name(self.display))
    }

    pub fn remembers_layout(&self) -> bool {
        self.layout_path().is_file()
    }

    fn can_edit(&mut self) -> bool {
        if self.restrict_setup() || self.motion_locked() {
            return false;
        }
        if self.maintenance_active() {
            self.notice = "Settings paused during maintenance.".into();
            return false;
        }
        true
    }

    pub fn choose_icon(&mut self, icon: &str) {
        if !self.can_edit() || !matches!(icon, "day" | "night" | "default" | "upload") {
            return;
        }
        if icon == "upload" && !self.dry_run && !self.paths.settings.join("logo.png").is_file() {
            self.notice = "Upload an image from your phone first.".into();
            return;
        }
        let path = self.paths.settings.join(tarmac_config::ICON_CHOICE);
        self.notice = match atomic_write(&path, icon.as_bytes(), true) {
            Ok(()) => "Icon saved. Reconnect CarPlay to apply.".into(),
            Err(_) => "Could not save the icon.".into(),
        };
    }

    pub fn reset_settings(&mut self) {
        if self.active_page != "reset" || !self.can_edit() {
            return;
        }
        match tarmac_config::reset_in(&self.paths.settings, Some(self.display)) {
            Ok(()) => {
                self.navigate("back");
                self.notice = "Settings reset. Restart the adapter to apply all changes.".into();
            }
            Err(_) => self.notice = "Could not reset all settings. Check storage and try again.".into(),
        }
    }

    pub fn remember_layout(&mut self, enable: bool) {
        if !self.can_edit() { return; }
        let path = self.layout_path();
        let Ok(shared) = Self::read_options(&self.paths.settings.join("options.txt")) else {
            self.notice = "Could not read the shared layout.".into();
            return;
        };
        let shared = tarmac_config::layout_text(&shared);
        let result = if enable {
            atomic_write(&path, shared.as_bytes(), true)
        } else {
            let Ok(saved) = Self::read_options(&path) else {
                self.notice = "Could not read the saved layout.".into();
                return;
            };
            if self.active_page != "profile" && tarmac_config::layout_text(&saved) != shared {
                self.navigate("profile");
                return;
            }
            fs::remove_file(path)
        };
        if result.is_ok() {
            if self.active_page == "profile" { self.navigate("back"); }
            self.notice = if enable { "Layout saved for this screen." } else { "Shared layout restored. Reconnect CarPlay." }.into();
        } else {
            self.notice = "Could not change the saved layout.".into();
        }
    }

    fn read_options(path: &Path) -> std::io::Result<String> {
        match fs::read_to_string(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            result => result,
        }
    }

    fn option_path(&self, key: &str) -> PathBuf {
        if tarmac_config::is_layout_key(key) && self.remembers_layout() {
            self.layout_path()
        } else {
            self.paths.settings.join("options.txt")
        }
    }

    pub fn options(&self) -> tarmac_config::Options {
        tarmac_config::options_in(&self.paths.settings, Some(self.display))
    }

    pub fn set_dashboard_solar(&mut self, enabled: bool) {
        self.save_preference(SOLAR_FILE, if enabled { "true" } else { "false" }, "Dashboard theme saved.");
    }

    pub fn set_dashboard_season(&mut self, season: &str) {
        if tarmac_config::lighting::valid_season(season) {
            self.save_preference(SEASON_FILE, season, "Background saved.");
        }
    }

    // These preferences live outside options.txt so older receivers can still parse it.
    fn save_preference(&mut self, file: &str, value: &str, message: &str) {
        if !self.can_edit() { return; }
        self.cancel_pending_auto_start();
        let path = self.paths.settings.join(file);
        self.notice = match atomic_write(&path, value.as_bytes(), true) {
            Ok(()) => message.into(),
            Err(err) => format!("Could not save · {err}"),
        };
    }

    pub fn set_option(&mut self, key: &str, value: &str) {
        if key == "motion_lock" && matches!(value, "true" | "false") {
            return self.save_preference(tarmac_config::MOTION_LOCK_FILE, value, "Motion lock saved.");
        }
        if key == "voice_calls" && matches!(value, "true" | "false") {
            return self.save_preference(tarmac_config::VOICE_CALLS_FILE, value, "Saved. Applies to the next call.");
        }
        if matches!(key, "pcm_calls" | "phone_play_pause") && matches!(value, "true" | "false") {
            let file = if key == "pcm_calls" { tarmac_config::PCM_CALLS_FILE }
                else { tarmac_config::PHONE_PLAY_PAUSE_FILE };
            return self.save_preference(file, value, "Saved. Reconnect CarPlay to apply.");
        }
        if !self.can_edit() { return; }
        if !matches!(key, "sidebar" | "scale_percent" | "theme" | "auto_start" | "pcm_music"
            | "fps" | "max_resolution" | "inset_top" | "inset_bottom" | "h264_poc2"
            | "assist_buttons" | "return_button")
            || value.contains(['\r', '\n']) || !tarmac_config::valid_options(&format!("{key}={value}"))
        {
            self.notice = "Invalid setting.".into();
            return;
        }
        self.cancel_pending_auto_start();
        let path = self.option_path(key);
        let Ok(text) = Self::read_options(&path) else {
            self.notice = "Could not read the existing settings.".into();
            return;
        };
        let mut map = BTreeMap::new();
        for (k, v) in text.lines().filter_map(|line| line.split_once('=')) {
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
        map.insert(key.to_string(), value.to_string());
        let mut out = String::new();
        for (k, v) in map {
            out.push_str(&k);
            out.push('=');
            out.push_str(&v);
            out.push('\n');
        }
        if !tarmac_config::valid_options(&out) {
            self.notice = "Could not update existing settings. Check the options file.".into();
            return;
        }
        if let Err(err) = atomic_write(&path, out.as_bytes(), true) {
            self.notice = format!("Could not save · {err}");
        } else {
            if self.active_page == "hide-app" { self.navigate("back"); }
            self.notice = match key {
                "max_resolution" | "h264_poc2" => "Saved. Restart the adapter to apply.",
                "theme" => "Theme saved. Applies now.",
                "auto_start" => "Saved for the next radio connection.",
                _ => "Saved. Reconnect CarPlay to apply.",
            }.into();
        }
    }

    pub fn auto_start_enabled(&self) -> bool {
        self.options().auto_start
    }

    pub fn telemetry(&self) -> Telemetry {
        let version = option_env!("CARFLUXOID_VERSION")
            .map(|v| format!("v{v}"))
            .unwrap_or_else(|| "dev".into());
        let build = option_env!("CARFLUXOID_BUILD")
            .unwrap_or("local")
            .to_string();

        let cpu_temp = Self::read_trimmed(Path::new("/sys/class/thermal/thermal_zone0/temp"))
            .and_then(|s| s.parse::<f64>().ok())
            .map(|mc| format!("{:.0} °C", mc / 1000.0))
            .unwrap_or_else(|| {
                if self.dry_run {
                    "42 °C".into()
                } else {
                    "—".into()
                }
            });

        let gps_status = if self.gps_available() {
            "Vehicle fix"
        } else {
            "Waiting for fix"
        }.into();

        let (w, h) = self.display.visible_size();
        Telemetry {
            version,
            build,
            cpu_temp,
            gps_status,
            display_status: format!("{w} × {h}"),
        }
    }

    pub fn lighting(&self) -> (String, Lighting) {
        self.lighting_at(SystemTime::now())
    }

    fn lighting_at(&self, now: SystemTime) -> (String, Lighting) {
        let theme = self.options().theme;
        let lighting = Lighting::read_at(
            &self.paths.bridge, &self.paths.settings, &theme, self.local_time(), now,
        );
        // Only the live dashboard saves a calendar reading. This runs every
        // second, so avoid rewriting the same date to the SD card.
        if !self.dry_run && let Some(date) = &lighting.season_date {
            let path = self.paths.settings.join(SEASON_DATE_FILE);
            if Self::read_trimmed(&path).as_ref() != Some(date) {
                let _ = atomic_write(&path, date.as_bytes(), true);
            }
        }
        (theme, lighting)
    }

    pub fn cancel_pending_auto_start(&mut self) {
        if let Some((key, _)) = self.auto_start_pending.take() {
            self.auto_started_key = Some(key);
        }
    }

    pub fn shell_action(&mut self, value: u8) {
        if self.dry_run && self.control_sock.is_none() {
            self.notice = match value {
                5 => "CarPlay started (preview).".into(),
                6 => "Back to radio (preview).".into(),
                7 => "Restarting CarPlay (preview).".into(),
                8 => "Back to menu.".into(),
                _ => String::new(),
            };
            return;
        }
        let target = self.paths.bridge.join("video.sock.control");
        if let Some(sock) = &self.control_sock {
            if sock.send_to(&[value], &target).is_err() {
                self.notice = "Connecting to radio…".into();
            }
        }
    }

    // maintenance.lock is a persistent flock file. Only this transient
    // marker represents an active session. The AP helper also takes the lock.
    pub fn maintenance_active(&self) -> bool {
        !self.dry_run && self.paths.supervisor.join("maintenance").try_exists().unwrap_or(true)
    }

    pub fn update_status(&self) -> String {
        if !self.dry_run {
            if let Some(line) = Self::read_trimmed(&self.paths.supervisor.join("status.txt"))
                .filter(|s| s != "Ready")
            {
                return line.lines().next().unwrap_or_default().chars().take(160).collect();
            }
        }
        String::new()
    }

    pub fn start_carplay(&mut self, restart: bool) {
        self.cancel_pending_auto_start();
        if self.maintenance_active() {
            self.notice = "CarPlay is paused for maintenance.".into();
            return;
        }
        if self.dry_run {
            self.navigate("home");
            self.shell_action(if restart { 7 } else { 5 });
            return;
        }
        let running = self
            .carplay_job
            .as_mut()
            .and_then(|c| c.try_wait().ok().flatten())
            .is_none()
            && self.carplay_job.is_some();

        if !running {
            let mut cmd = Command::new("/opt/carfluxoid/bin/start-ap-trial.sh");
            if restart {
                cmd.arg("--restart");
            }
            cmd.stdin(Stdio::null());
            match cmd.spawn() {
                Ok(child) => self.carplay_job = Some(child),
                Err(err) => {
                    eprintln!("DASHBOARD_CARPLAY_START_FAILED {err}");
                    self.notice = "Could not start Tarmac Wi-Fi.".into();
                    return;
                }
            }
        }
        self.navigate("home");
        self.shell_action(if restart { 7 } else { 5 });
    }

    pub fn check_carplay_job(&mut self) -> bool {
        let Some(child) = self.carplay_job.as_mut() else {
            return false;
        };
        match child.try_wait() {
            Ok(Some(status)) => {
                self.carplay_job = None;
                if status.success() {
                    return false;
                }
                eprintln!(
                    "DASHBOARD_CARPLAY_START_FAILED exit={:?}",
                    status.code()
                );
                self.shell_action(8);
                self.notice = "Wi-Fi or the CarPlay receiver failed to start.".into();
                true
            }
            Ok(None) => false,
            Err(_) => {
                self.carplay_job = None;
                false
            }
        }
    }

    fn display_session_key(&self) -> Option<(u64, i64, i64)> {
        let display_file = self.paths.bridge.join("video.sock.display");
        let control_file = self.paths.bridge.join("video.sock.control");
        let meta = fs::metadata(&display_file).ok()?;
        if !control_file.exists() {
            return None;
        }
        Some((meta.ino(), meta.mtime(), meta.mtime_nsec()))
    }

    pub fn maybe_auto_start(&mut self) -> bool {
        if self.dry_run {
            self.cancel_pending_auto_start();
            return false;
        }
        let Some(key) = self.display_session_key() else {
            self.auto_start_pending = None;
            return false;
        };
        if self.auto_started_key == Some(key) {
            return false;
        }
        // Enabling auto-start mid-drive must not launch over the menu.
        // Finishing maintenance also waits for a fresh radio connection.
        if !self.auto_start_enabled() || self.maintenance_active() || self.active_page != "home" {
            self.auto_start_pending = None;
            self.auto_started_key = Some(key);
            return false;
        }
        let now = Instant::now();
        match self.auto_start_pending {
            Some((pending_key, started)) if pending_key == key => {
                if now.duration_since(started) < Duration::from_secs(5) {
                    return false;
                }
            }
            _ => {
                self.auto_start_pending = Some((key, now));
                return false;
            }
        }
        self.auto_started_key = Some(key);
        self.auto_start_pending = None;
        println!("DASHBOARD_AUTO_START head_unit=connected");
        self.start_carplay(false);
        let DisplayGeometry { width: w, height: h, .. } = self.negotiated_display();
        !self
            .paths
            .runtime
            .join(format!("dashboard-wait-{w}x{h}.h264"))
            .is_file()
    }

    fn editable_name(&self, kind: &str) -> String {
        if kind == "app" {
            tarmac_config::oem_name_in(&self.paths.settings)
        } else {
            self.radio_name(kind)
        }
    }

    pub fn open_editor(&mut self, kind: &str) {
        if !matches!(kind, "wifi" | "bluetooth" | "app" | "ssid") || !self.can_edit() { return; }
        self.cancel_pending_auto_start();
        self.notice.clear();
        self.edit_target = kind.to_string();
        self.original_name = if kind == "ssid" { String::new() } else { self.editable_name(kind) };
        self.draft = self.original_name.clone();
        self.shift = false;
        self.navigate("keyboard");
    }

    pub fn save_editor(&mut self) {
        if !self.can_edit() { return; }
        if matches!(self.edit_target.as_str(), "ssid" | "password") {
            self.save_station_field();
            return;
        }
        if self.original_name != self.editable_name(&self.edit_target) {
            self.notice = "Name changed. Reopen to edit.".into();
            return;
        }
        let app = self.edit_target == "app";
        let name = self.draft.trim().to_string();
        if !(if app { tarmac_config::valid_name(&name) } else { valid_radio_name(&name) }) {
            self.notice = "Enter 1–32 valid characters.".into();
            return;
        }
        let file = self
            .paths
            .settings
            .join(format!("{}-name.txt", self.edit_target));
        if let Err(err) = atomic_write(&file, format!("{name}\n").as_bytes(), true) {
            self.notice = format!("Could not save · {err}");
            return;
        }
        self.navigate("back");
        self.notice = if app {
            "Name saved. Reconnect CarPlay to apply."
        } else {
            "Name saved. Takes effect on next boot."
        }.into();
    }
}

fn wifi_payload(ssid: &str, pass: &str) -> Option<String> {
    if ssid.is_empty() || ssid.len() > 32 || !(8..=63).contains(&pass.len()) {
        return None;
    }
    // Preserve spaces and escape the separators in a Wi-Fi QR payload.
    let escape = |s: &str| {
        let mut escaped = String::new();
        for c in s.chars() {
            if matches!(c, '\\' | ';' | ':' | ',' | '"') {
                escaped.push('\\');
            }
            escaped.push(c);
        }
        escaped
    };
    Some(format!("WIFI:T:WPA;S:{};P:{};;", escape(ssid), escape(pass)))
}

use tarmac_config::valid_radio_name;

pub fn atomic_write(path: &Path, data: &[u8], durable: bool) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        std::process::id()
    ));
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.flush()?;
        if durable {
            f.sync_all()?;
        }
    }
    fs::rename(&tmp, path)?;
    if durable {
        // Persist the new directory entry too, in case the car cuts power.
        fs::File::open(parent)?.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parked_controls_send_only_valid_commands_and_close_on_motion() {
        let dir = std::env::temp_dir().join(format!("tarmac-controls-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut ctrl = DashboardController::new(Paths {
            settings: dir.clone(), supervisor: dir.clone(), bridge: dir.clone(), ..Paths::default()
        }, false);
        let socket = UnixDatagram::bind(dir.join("video.sock.control")).unwrap();
        socket.set_nonblocking(true).unwrap();
        let receive = || {
            let mut bytes = [0u8; 4];
            let count = socket.recv(&mut bytes).unwrap();
            bytes[..count].to_vec()
        };
        ctrl.recover("video");
        assert_eq!(receive(), [11]);
        ctrl.navigate("calibrate");
        ctrl.recover("calibrate");
        assert_eq!(receive(), [16]);
        fs::write(dir.join("video.sock.calibration"), "saved 1\n").unwrap();
        assert!(ctrl.calibration_status().1);
        ctrl.navigate("clear-touch");
        ctrl.recover("clear");
        assert_eq!(receive(), [18]);
        ctrl.navigate("mapping");
        ctrl.test_mapping(3, -22);
        assert_eq!(receive(), [20, 3, 78]);
        fs::write(dir.join("video.sock.touch-map"), "3 -22 1\n").unwrap();
        assert_eq!(ctrl.touch_mapping(), (3, -22, true));
        ctrl.recover("undo");
        assert_eq!(receive(), [22]);
        ctrl.test_mapping(3, 101);
        ctrl.test_mapping(-1, 0);
        ctrl.set_option("fps", "30\nreturn_button=false");
        ctrl.set_option("inset_top", "201");
        ctrl.set_option("touch", "false");
        assert!(!dir.join("options.txt").exists());

        fs::write(dir.join("video.sock.display"), "800 480 0 0").unwrap();
        ctrl.open_editor("ssid");
        ctrl.draft = "Sample".into();
        ctrl.save_editor();
        assert_eq!(ctrl.edit_target, "password");
        ctrl.draft = "preview only".into();
        fs::write(dir.join("video.sock.moving"), "1").unwrap();
        ctrl.save_editor();
        assert_eq!(ctrl.active_page, "home");
        assert!(ctrl.draft.is_empty() && ctrl.station_ssid.is_empty());
        ctrl.recover("video");
        assert_eq!(socket.recv(&mut [0; 4]).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn display_geometry_handles_vertical_and_invalid_margins() {
        let vertical = DisplayGeometry::parse("800 480 0 32").unwrap();
        assert_eq!(vertical.safe_insets().1 * vertical.scale(), 16.0);
        for bad in ["", "800", "0 0", "123 456", "800 480 4", "800 480 900 0", "800 480 0 -4"] {
            assert!(DisplayGeometry::parse(bad).is_none());
        }
    }

    #[test]
    fn us_display_units_do_not_change_obd_data() {
        assert!((miles(96.56064) - 60.0).abs() < 0.001);
        assert_eq!(fahrenheit(80.0), 176.0);
        assert_eq!(format!("{:.1}", us_mpg(10.0).unwrap()), "23.5");
        assert_eq!(us_mpg(0.0), None);
        assert_eq!(us_mpg(-1.0), None);
        assert_eq!(format!("{:.1}", psi(1.0)), "14.5");
        assert_eq!(format!("{:.1}", pound_feet(100.0)), "73.8");
        assert_eq!(format_thousands(3000), "3,000");
        assert_eq!(describe_dtc("P0401"), "Insufficient EGR flow");
    }

    #[test]
    fn impreza_hud_reads_metric_telemetry_and_profile() {
        let settings = Path::new(env!("CARGO_MANIFEST_DIR")).join("../profiles/subaru-impreza-rs");
        let bridge = std::env::temp_dir().join(format!("impreza-hud-{}", std::process::id()));
        fs::create_dir(&bridge).unwrap();
        let data = r#"{"connected":true,"speed_kmh":96.56064,"coolant_c":80,"torque_nm":100,
            "fuel_l_per_100km":10,"active_trip":{"distance_km":16.09344,"avg_l_per_100km":8}}"#;
        fs::write(bridge.join("obd.json"), data).unwrap();
        let mut ctrl = DashboardController::new(Paths { settings, bridge: bridge.clone(), ..Paths::default() }, true);
        ctrl.active_page = "perf".into();
        ctrl.dtc_clear_armed = true;
        ctrl.leave_disconnected_obd();
        assert_eq!(ctrl.active_page, "perf");
        let (hud, perf) = ctrl.vehicle_hud();
        let trip = ctrl.trip_hud();
        fs::write(bridge.join("obd.json"), r#"{"connected":false}"#).unwrap();
        ctrl.leave_disconnected_obd();
        assert_eq!(ctrl.active_page, "home");
        assert!(!ctrl.dtc_clear_armed);
        fs::remove_file(bridge.join("obd.json")).unwrap();
        assert!(!ctrl.obd_connected());
        assert!(ctrl.telemetry().cpu_temp.ends_with(" °C"));
        fs::remove_dir(bridge).unwrap();
        assert!(!ctrl.auto_start_enabled());
        assert_eq!(perf.fuel_type, "petrol");
        assert_eq!(hud.speed, "60 mph");
        assert_eq!(hud.coolant, "176 °F");
        assert_eq!(perf.speed_num, "60");
        assert_eq!(perf.torque_lb_ft, "74 lb-ft");
        assert_eq!(perf.instant_mpg, "23.5");
        assert_eq!(perf.avg_mpg, "29.4 mpg");
        assert_eq!(trip.distance, "10.0 mi");
    }

    #[test]
    fn home_tracks_each_sample_once_without_a_repaint_or_a_trip() {
        let bridge = std::env::temp_dir().join(format!("home-records-{}", std::process::id()));
        fs::create_dir(&bridge).unwrap();
        fs::write(bridge.join("private-drive"), "").unwrap();
        let ctrl = DashboardController::new(Paths {
            settings: bridge.clone(), bridge: bridge.clone(), ..Paths::default()
        }, false);
        let publish = |speed, force| {
            let json = serde_json::json!({"connected": true, "speed_kmh": speed, "g_lon": force});
            atomic_write(&bridge.join("obd.json"), json.to_string().as_bytes(), false).unwrap();
            assert_eq!(ctrl.poll_vehicle().1, None);
        };
        publish(0, 0.0);
        publish(5, 0.0);
        assert!(ctrl.perf.borrow().launch_start.is_some());
        ctrl.perf.borrow_mut().launch_start = Some(Instant::now() - Duration::from_secs(4));
        publish(144, 0.8);
        assert_eq!(ctrl.poll_vehicle().1, None); // still the same sample
        publish(0, 0.0);
        let records = ctrl.vehicle_hud().1;
        assert_eq!(records.vmax, "89 mph");
        assert_eq!(records.g_peak_text, "0.60 g");
        assert!(ctrl.perf.borrow().best_0_100.is_some());
        assert!(!ctrl.trip_hud().active);
        fs::remove_dir_all(bridge).unwrap();
    }

    #[test]
    fn simulated_instruments_do_not_change_real_records_or_suppress_warnings() {
        let bridge = std::env::temp_dir().join(format!("sim-{}", std::process::id()));
        fs::create_dir(&bridge).unwrap();
        let ctrl = DashboardController::new(Paths {
            settings: bridge.clone(), bridge: bridge.clone(), ..Paths::default()
        }, false);
        let sample = bridge.join("obd.json");
        fs::write(&sample, r#"{"connected":true,"speed_kmh":48}"#).unwrap();
        assert_eq!(ctrl.vehicle_hud().1.vmax, "30 mph");
        fs::write(&sample, r#"{"connected":true,"transport":"sim","speed_kmh":160,"coolant_c":106}"#).unwrap();
        assert_eq!(ctrl.vehicle_hud().1.vmax, "99 mph");
        assert_eq!(ctrl.poll_vehicle().1, None);
        assert!(!ctrl.diagnostics_available());
        fs::write(&sample, r#"{"connected":true,"speed_kmh":0,"coolant_c":104}"#).unwrap();
        let (alert, event) = ctrl.poll_vehicle();
        assert_eq!(event, Some(9));
        assert!(alert.subtitle.contains("219 °F"));
        assert_eq!(ctrl.vehicle_hud().1.vmax, "30 mph");
        fs::remove_dir_all(bridge).unwrap();
    }

    #[test]
    fn instruments_follow_fresh_obd_and_never_use_nested_gps_speed() {
        let bridge = std::env::temp_dir().join(format!("gauges-{}", std::process::id()));
        fs::create_dir(&bridge).unwrap();
        let mut ctrl = DashboardController::new(Paths {
            settings: bridge.clone(), bridge: bridge.clone(), ..Paths::default()
        }, false);
        let sample = bridge.join("obd.json");
        fs::write(&sample, r#"{"connected":true,"gps":{"speed_kmh":80},"rpm":0,
            "intake_c":25,"battery_v":14.3,"fuel_level_pct":64,"gear":"N"}"#).unwrap();
        let (obd, perf) = ctrl.vehicle_hud();
        assert_eq!(perf.speed_num, "—");
        assert_eq!(perf.rpm_num, "0");
        assert!(obd.intake_temp);
        assert_eq!(obd.gear, "—");
        assert_eq!(perf.g_total_text, "—");
        assert_eq!(obd.secondary_temp_f, Some(77.));
        assert_eq!(obd.battery_v, 14.3);
        assert_eq!(obd.fuel_ratio, 0.64);
        ctrl.navigate("perf");
        assert!(!ctrl.restrict_setup());
        assert_eq!(ctrl.active_page, "perf");

        fs::write(&sample, r#"{"connected":true,"gps":{"speed_kmh":0},"speed_kmh":96.56064,
            "rpm":2500,"gear":"4","oil_c":80,"intake_c":25,"power_hp":145,"pedal_pct":42,"dtcs":[{"code":"P0401"},{"code":"p0401"}]}"#).unwrap();
        let (obd, perf) = ctrl.vehicle_hud();
        assert_eq!(perf.speed_num, "60");
        assert_eq!(perf.speed_mph, 60.);
        assert_eq!(perf.rpm_ratio, 0.5); // Default diesel scale.
        assert_eq!(perf.dtc_count, 1);
        assert_eq!(obd.gear, "4");
        assert_eq!(obd.shift_hint, "up");
        assert_eq!(perf.power_hp, "145 hp");
        assert_eq!(perf.pedal_ratio, 0.42);
        assert_eq!(perf.g_total, 0.);
        assert!(!obd.intake_temp);
        assert_eq!(obd.secondary_temp_f, Some(176.));
        ctrl.perf_tab = "records".into();
        ctrl.navigate("back");
        ctrl.navigate("perf");
        assert_eq!(ctrl.perf_tab, "voyage");
        ctrl.perf_tab = "sante".into();
        ctrl.dtc_clear_armed = true;
        assert!(ctrl.restrict_setup());
        assert!(!ctrl.dtc_clear_armed);
        assert_eq!(ctrl.perf_tab, "voyage");

        fs::File::open(&sample).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        ctrl.leave_disconnected_obd();
        assert_eq!(ctrl.active_page, "home");
        assert!(!ctrl.vehicle_hud().0.connected);
        fs::remove_dir_all(bridge).unwrap();
    }

    #[test]
    fn wifi_payload_preserves_owner_password_and_requires_credentials() {
        assert_eq!(wifi_payload("Tarmac", ""), None);
        assert_eq!(
            wifi_payload("Tarmac", r#" a,;:\1234" "#).unwrap(),
            r#"WIFI:T:WPA;S:Tarmac;P: a\,\;\:\\1234\" ;;"#,
        );
        let generated = wifi_payload("Tarmac", &"a".repeat(32)).unwrap();
        assert!(crate::qr::QrMatrix::encode(&generated).is_some());
    }

    #[test]
    fn maintenance_suppresses_manual_and_scheduled_projection() {
        let dir = std::env::temp_dir().join(format!("dashboard-maintenance-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for name in ["video.sock.display", "video.sock.control", "maintenance.lock"] {
            fs::write(dir.join(name), "").unwrap();
        }
        let mut ctrl = DashboardController::new(Paths {
            settings: dir.clone(),
            supervisor: dir.clone(),
            bridge: dir.clone(),
            ..Paths::default()
        }, false);
        assert!(!ctrl.maintenance_active());
        fs::write(dir.join("status.txt"), "Ready").unwrap();
        assert!(ctrl.update_status().is_empty());
        assert!(!ctrl.maybe_auto_start());
        assert!(ctrl.auto_start_pending.is_some());
        fs::write(dir.join("maintenance"), "").unwrap();
        fs::write(dir.join("status.txt"), "Checking for updates…\nIgnored").unwrap();
        assert!(ctrl.maintenance_active());
        assert_eq!(ctrl.update_status(), "Checking for updates…");
        assert!(!ctrl.maybe_auto_start());
        assert!(ctrl.auto_start_pending.is_none());
        ctrl.start_carplay(true);
        assert!(ctrl.carplay_job.is_none());
        assert!(ctrl.notice.contains("maintenance"));
        fs::remove_file(dir.join("maintenance")).unwrap();
        assert!(!ctrl.maybe_auto_start());
        assert!(ctrl.auto_start_pending.is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn auto_start_skips_only_this_connection_and_requires_a_new_session_after_enabling() {
        let dir = std::env::temp_dir().join(format!("tarmac-start-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut ctrl = DashboardController::new(Paths {
            settings: dir.clone(), supervisor: dir.clone(), bridge: dir.clone(), ..Paths::default()
        }, false);
        fs::write(dir.join("video.sock.control"), "").unwrap();
        let connect = || atomic_write(&dir.join("video.sock.display"), b"800 480 0 0", false).unwrap();
        connect();
        ctrl.maybe_auto_start();
        assert!(ctrl.pending_start());
        ctrl.cancel_pending_auto_start();
        ctrl.maybe_auto_start();
        assert!(!ctrl.pending_start());
        assert!(ctrl.auto_start_enabled());
        connect();
        ctrl.maybe_auto_start();
        assert!(ctrl.pending_start());
        ctrl.navigate("settings");
        ctrl.navigate("home");
        ctrl.maybe_auto_start();
        assert!(!ctrl.pending_start());
        ctrl.set_option("auto_start", "false");
        connect();
        ctrl.maybe_auto_start();
        ctrl.set_option("auto_start", "true");
        ctrl.maybe_auto_start();
        assert!(!ctrl.pending_start());
        connect();
        ctrl.maybe_auto_start();
        assert!(ctrl.pending_start());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn restoring_motion_lock_during_a_simulated_stop_uses_fresh_vehicle_motion() {
        let dir = std::env::temp_dir().join(format!("tarmac-sim-motion-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut ctrl = DashboardController::new(Paths {
            settings: dir.clone(), supervisor: dir.clone(), bridge: dir.clone(), ..Paths::default()
        }, false);
        let lock = dir.join(tarmac_config::MOTION_LOCK_FILE);
        let marker = dir.join("video.sock.vehicle-moving");
        fs::write(&lock, "false").unwrap();
        fs::write(dir.join("obd.json"), r#"{"connected":true,"transport":"sim","speed_kmh":0}"#).unwrap();
        fs::write(&marker, "").unwrap();
        ctrl.navigate("system");
        assert!(!ctrl.restrict_setup());

        // The phone restores the lock before the worker publishes live gauges again.
        fs::write(&lock, "true").unwrap();
        assert!(ctrl.restrict_setup());
        assert_eq!(ctrl.active_page, "home");
        ctrl.set_private_drive(true);
        assert!(!ctrl.private_drive());
        fs::File::open(marker).unwrap().set_modified(SystemTime::UNIX_EPOCH).unwrap();
        assert!(!ctrl.motion_locked());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn motion_lock_only_overrides_motion_and_is_restored_by_reset() {
        let dir = std::env::temp_dir().join(format!("tarmac-motion-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let paths = Paths {
            settings: dir.clone(), supervisor: dir.clone(), bridge: dir.clone(), ..Paths::default()
        };
        let lock = dir.join(tarmac_config::MOTION_LOCK_FILE);
        let mut ctrl = DashboardController::new(paths.clone(), false);
        ctrl.set_option("motion_lock", "off");
        assert!(!lock.exists());
        ctrl.set_option("motion_lock", "false");
        let mut ctrl = DashboardController::new(paths, false);
        let sample = dir.join("obd.json");
        fs::write(&sample, r#"{"gps":{"speed_kmh":30}}"#).unwrap();
        assert!(ctrl.moving() && !ctrl.motion_locked());
        ctrl.navigate("system");
        assert!(!ctrl.restrict_setup());
        ctrl.set_break(90);
        assert_eq!(ctrl.break_minutes, 90);
        fs::write(dir.join("maintenance"), "").unwrap();
        ctrl.set_option("theme", "day");
        assert_eq!(ctrl.options().theme, "auto");
        fs::remove_file(dir.join("maintenance")).unwrap();
        ctrl.set_option("theme", "day");
        assert_eq!(ctrl.options().theme, "day");

        fs::write(&sample, r#"{"connected":true,"speed_kmh":12}"#).unwrap();
        assert!(ctrl.moving() && !ctrl.motion_locked());
        ctrl.navigate("perf");
        ctrl.perf_tab = "sante".into();
        ctrl.dtc_clear_armed = true;
        assert!(!ctrl.restrict_setup());
        assert!(ctrl.dtc_clear_armed);
        fs::write(&lock, "false!").unwrap();
        assert!(ctrl.restrict_setup());
        assert!(!ctrl.dtc_clear_armed);
        fs::write(&lock, "false").unwrap();
        ctrl.navigate("reset");
        ctrl.reset_settings();
        assert!(!lock.exists() && ctrl.motion_locked());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn fresh_gps_drives_trip_and_motion_guards_without_obd() {
        let dir = std::env::temp_dir().join(format!("tarmac-trip-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut ctrl = DashboardController::new(Paths {
            settings: dir.clone(), supervisor: dir.clone(), bridge: dir.clone(), ..Paths::default()
        }, false);
        let sample = dir.join("obd.json");
        fs::write(&sample, r#"{"connected":false,"gps":{"speed_kmh":0.4}}"#).unwrap();
        assert!(!ctrl.moving(), "GPS drift while parked");
        fs::write(&sample, r#"{"connected":true,"speed_kmh":1,"gps":{"speed_kmh":0}}"#).unwrap();
        assert!(ctrl.moving(), "actual wheel speed takes precedence");
        fs::write(&sample, r#"{"connected":false,"gps":{"speed_kmh":40},"active_trip":{"id":"1","duration_s":5700,"distance_km":16.09344}}"#).unwrap();
        assert!(ctrl.moving());
        assert!(!ctrl.obd_connected());
        ctrl.navigate("touch");
        ctrl.navigate("join");
        ctrl.navigate("web");
        assert_eq!(ctrl.phone_section(), "#touch");
        assert!(ctrl.restrict_setup());
        assert_eq!(ctrl.active_page, "home");
        assert_eq!(ctrl.phone_section(), "");
        ctrl.set_break(90);
        ctrl.set_private_drive(true);
        assert_eq!(ctrl.break_minutes, 0);
        assert!(!ctrl.private_drive());
        fs::write(&sample, r#"{"active_trip":{"id":"1","duration_s":5700,"distance_km":16.09344}}"#).unwrap();
        ctrl.set_break(90);
        let trip = ctrl.trip_hud();
        assert_eq!(trip.reminder, "Break due");
        assert_eq!(trip.distance, "10.0 mi");
        assert_eq!(trip.duration, "1h35");
        fs::File::open(&sample).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        assert!(!ctrl.trip_hud().active);
        assert!(!ctrl.moving());
        fs::write(&sample, r#"{"active_trip":{"id":"2"}}"#).unwrap();
        ctrl.update_break();
        assert_eq!(ctrl.break_minutes, 0);
        assert!(ctrl.clock().0.is_empty());
        let clock = dir.join("video.sock.clock");
        let uptime = tarmac_config::uptime_secs().unwrap();
        fs::write(&clock, format!("1797536520 {uptime}")).unwrap();
        // A wall-clock correction after boot must not age out phone time.
        fs::File::open(clock).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        assert_eq!(ctrl.clock().0, "7:42");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saved_date_restores_only_the_background_until_the_phone_syncs() {
        let dir = std::env::temp_dir().join(format!("tarmac-season-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let boot = || DashboardController::new(Paths {
            settings: dir.clone(), bridge: dir.clone(), ..Paths::default()
        }, false);
        let saved = dir.join(SEASON_DATE_FILE);
        let choice = dir.join(SEASON_FILE);
        let clock = dir.join("video.sock.clock");
        let gps = dir.join("video.sock.gps.json");
        let unset = SystemTime::UNIX_EPOCH;
        let ctrl = boot();
        assert_eq!(ctrl.lighting_at(unset).1.season, "summer");
        assert!(!saved.exists());
        for bad in [
            "broken", "1970-01-01 north", "2023-11-13 north", "2100-01-02 north",
            "2026-02-30 north", "2026-12-17 invalid",
        ] {
            fs::write(&saved, bad).unwrap();
            assert_eq!(ctrl.lighting_at(unset).1.season, "summer", "{bad}");
        }
        for (date, season) in [("2023-11-14 north", "fall"), ("2100-01-01 north", "winter")] {
            fs::write(&saved, date).unwrap();
            assert_eq!(ctrl.lighting_at(unset).1.season, season, "{date}");
        }

        // A valid system date can choose a scene without a local clock.
        let december = unset + Duration::from_secs(1_797_536_520);
        assert_eq!(ctrl.lighting_at(december).1.season, "winter");
        assert_eq!(fs::read_to_string(&saved).unwrap(), "2026-12-17 north");
        let original = fs::File::open(&saved).unwrap();
        ctrl.lighting_at(december + Duration::from_secs(60));
        assert_eq!(original.metadata().unwrap().ino(), fs::metadata(&saved).unwrap().ino());
        assert!(!choice.exists());

        let ctrl = boot();
        let restored = ctrl.lighting_at(unset).1;
        assert!(restored.auto_season);
        assert_eq!(restored.season, "winter");
        assert!(restored.season_date.is_none());
        assert!(ctrl.clock().0.is_empty());
        fs::write(&choice, "fall").unwrap();
        assert_eq!(ctrl.lighting_at(unset).1.season, "fall");
        fs::write(&choice, "auto").unwrap();
        assert_eq!(ctrl.lighting_at(unset).1.season, "winter");

        // GPS alone can update the season. Only the phone supplies local time.
        fs::write(&gps, r#"{"ts":0,"lat":-34,"lon":151,"gps_utc":1773572880}"#).unwrap();
        assert_eq!(ctrl.lighting_at(unset).1.season, "fall");
        assert!(ctrl.clock().0.is_empty());
        fs::remove_file(gps).unwrap();
        let ctrl = boot();
        assert_eq!(ctrl.lighting_at(unset).1.season, "fall");
        assert!(ctrl.clock().0.is_empty());
        let uptime = tarmac_config::uptime_secs().unwrap();
        fs::write(&clock, format!("1773572880 {uptime}")).unwrap();
        assert_eq!(ctrl.lighting_at(unset).1.season, "spring");
        assert!(!ctrl.clock().0.is_empty());
        assert_eq!(fs::read_to_string(&choice).unwrap(), "auto");
        fs::remove_file(clock).unwrap();
        let ctrl = boot();
        assert_eq!(ctrl.lighting_at(unset).1.season, "spring");
        assert!(ctrl.clock().0.is_empty());
        tarmac_config::reset_in(&dir, None).unwrap();
        assert!(!saved.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn validates_radio_names() {
        assert!(valid_radio_name("Tarmac-Pi_AP"));
        assert!(valid_radio_name("Fiat Tipo 356"));
        assert!(!valid_radio_name(""));
        assert!(!valid_radio_name(" leading"));
        assert!(!valid_radio_name("bad/name"));
        assert!(!valid_radio_name(&"a".repeat(33)));
    }
}
