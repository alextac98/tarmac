//! Dashboard appearance and the corresponding diagnostics snapshot.
use std::{
    f64::consts::{PI, TAU},
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

// A rollback to 0.1.0 must still parse options.txt. Its reader rejects
// the entire file if it contains an unknown key.
pub const SOLAR_FILE: &str = "dashboard-solar.txt";
pub const WINTER_FILE: &str = "dashboard-winter.txt";

pub fn solar_enabled(settings: &Path) -> bool {
    fs::read_to_string(settings.join(SOLAR_FILE)).is_ok_and(|s| s.trim() == "true")
}

pub fn winter_enabled(settings: &Path) -> bool {
    fs::read_to_string(settings.join(WINTER_FILE)).is_ok_and(|s| s.trim() == "true")
}

pub struct Lighting {
    pub radio: Option<bool>,
    pub requested: Option<bool>,
    pub dashboard: Option<bool>,
    pub solar: &'static str,
    pub winter: bool,
}

impl Lighting {
    pub fn read(bridge: &Path, settings: &Path, theme: &str) -> Self {
        let radio = crate::radio_night(bridge.join("video.sock.night"));
        let requested = crate::effective_night_mode(theme, radio);
        let (dashboard, solar) = if !solar_enabled(settings) {
            (requested, "off")
        } else if let Some(night) = solar_night(bridge) {
            (Some(night), "active")
        } else {
            (requested, "waiting")
        };
        Self {
            radio,
            requested,
            dashboard,
            solar,
            winter: winter_enabled(settings),
        }
    }
}

fn solar_night(bridge: &Path) -> Option<bool> {
    let data = fs::read(bridge.join("video.sock.gps.json")).ok()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    from_fix(&data, now)
}

fn from_fix(data: &[u8], now: u64) -> Option<bool> {
    let fix: serde_json::Value = serde_json::from_slice(data).ok()?;
    let lat = fix["lat"].as_f64()?;
    let lon = fix["lon"].as_f64()?;
    if !(-90.0..=90.0).contains(&lat)
        || !(-180.0..=180.0).contains(&lon)
        || (lat == 0.0 && lon == 0.0)
    {
        return None;
    }
    // ts is the Pi's write time. Allow short GPS outages, but reject old
    // samples and clock jumps. The radio can supply UTC before phone setup.
    let written = fix["ts"].as_u64()?;
    // Repeated reports of the same GPS timestamp do not renew the fix.
    let repeated = fix.get("gps_age_s").map_or(Some(0), |v| v.as_u64())?;
    let age = now.checked_sub(written)?.checked_add(repeated)?;
    if age > 300 {
        return None;
    }
    let utc = match fix.get("gps_utc") {
        Some(epoch) => epoch.as_u64()?.checked_add(age)?,
        None => now,
    };
    // Same valid epoch range as the bridge's GPS clock synchronization.
    (1_700_000_000..=4_102_444_800)
        .contains(&utc)
        .then(|| is_night(utc, lat, lon))
}

// US Naval Observatory, https://aa.usno.navy.mil/faq/sun_approx
// Evaluate solar altitude at this instant, including at polar latitudes
// where a given date may have no sunrise or sunset. No local timezone needed.
fn is_night(utc: u64, lat: f64, lon: f64) -> bool {
    let days = (utc as f64 - 946_728_000.0) / 86_400.0; // since J2000.0
    let anomaly = (357.529 + 0.98560028 * days).to_radians();
    let mean_lon = (280.459 + 0.98564736 * days).to_radians();
    let ecliptic_lon =
        mean_lon + (1.915 * anomaly.sin() + 0.020 * (2.0 * anomaly).sin()).to_radians();
    let tilt = (23.439 - 0.00000036 * days).to_radians();
    let right_ascension = (tilt.cos() * ecliptic_lon.sin()).atan2(ecliptic_lon.cos());
    let declination = (tilt.sin() * ecliptic_lon.sin()).asin();
    let hour_angle =
        (utc % 86_400) as f64 * TAU / 86_400.0 - PI + lon.to_radians() + mean_lon - right_ascension;
    let latitude = lat.to_radians();
    let sin_altitude =
        latitude.sin() * declination.sin() + latitude.cos() * declination.cos() * hour_angle.cos();
    // Standard sunrise/sunset accounts for refraction and the Sun's radius.
    sin_altitude < (-0.833_f64).to_radians().sin()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_around_usno_rise_and_set_times() {
        // USNO one-day tables, rounded to the minute. Includes UTC date rollovers.
        for (lat, lon, rise, set) in [
            (47.61, -122.33, 1_797_522_720, 1_797_553_140), // Seattle, Dec 17 2026
            (47.61, -122.33, 1_782_043_920, 1_782_101_460), // Seattle, Jun 21
            (40.71, -74.01, 1_773_572_880, 1_773_615_780),  // New York, Mar 15
            (-33.87, 151.21, 1_797_446_340, 1_797_498_180), // Sydney, Dec 17
        ] {
            assert!(is_night(rise - 60, lat, lon));
            assert!(!is_night(rise + 60, lat, lon));
            assert!(!is_night(set - 60, lat, lon));
            assert!(is_night(set + 60, lat, lon));
        }
        assert!(!is_night(1_782_043_920, 89.0, 0.0));
        assert!(is_night(1_797_522_720, 89.0, 0.0));
    }

    #[test]
    fn gps_time_advances_during_short_gaps_and_invalid_fixes_fall_back() {
        let fix = br#"{"lat":47.61,"lon":-122.33,"ts":40,"gps_utc":1797553080}"#;
        assert_eq!(from_fix(fix, 40), Some(false));
        assert_eq!(from_fix(fix, 160), Some(true));
        assert_eq!(from_fix(fix, 341), None);
        assert_eq!(from_fix(fix, 39), None);
        let repeat =
            br#"{"lat":47.61,"lon":-122.33,"ts":160,"gps_utc":1797553080,"gps_age_s":120}"#;
        assert_eq!(from_fix(repeat, 160), Some(true));
        assert_eq!(from_fix(repeat, 341), None);
        assert_eq!(
            from_fix(br#"{"lat":47.61,"lon":-122.33,"ts":40}"#, 40),
            None
        );
        let now = 1_797_553_200;
        assert_eq!(
            from_fix(br#"{"lat":47.61,"lon":-122.33,"ts":1797553200}"#, now),
            Some(true)
        );
        for bad in [
            "invalid",
            "{}",
            r#"{"lat":47,"lon":-122}"#,
            r#"{"lat":0,"lon":0,"ts":1797553200}"#,
            r#"{"lat":91,"lon":1,"ts":1797553200}"#,
            r#"{"lat":1,"lon":-181,"ts":1797553200}"#,
            r#"{"lat":1,"lon":1,"ts":1797553200,"gps_utc":0}"#,
        ] {
            assert_eq!(from_fix(bad.as_bytes(), now), None);
        }
    }
}
