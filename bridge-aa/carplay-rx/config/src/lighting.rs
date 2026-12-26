//! Dashboard appearance and the corresponding diagnostics snapshot.
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use std::{
    f64::consts::{PI, TAU},
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

// A rollback to 0.1.0 must still parse options.txt. Its reader rejects
// the entire file if it contains an unknown key.
pub const SOLAR_FILE: &str = "dashboard-solar.txt";
pub const SEASON_FILE: &str = "dashboard-season.txt";
pub const SEASON_DATE_FILE: &str = "dashboard-season-date.txt";

// Same valid epoch range as the bridge's GPS clock synchronization.
const MIN_EPOCH: i64 = 1_700_000_000;
const MAX_EPOCH: i64 = 4_102_444_800;

pub fn solar_enabled(settings: &Path) -> bool {
    fs::read_to_string(settings.join(SOLAR_FILE)).is_ok_and(|s| s.trim() == "true")
}

pub fn valid_season(value: &str) -> bool {
    matches!(value, "auto" | "winter" | "spring" | "summer" | "fall")
}

pub fn season_setting(settings: &Path) -> String {
    fs::read_to_string(settings.join(SEASON_FILE))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| valid_season(s))
        .unwrap_or_else(|| "auto".into())
}

// iAP2 supplies local wall time as an epoch already adjusted by the phone's
// UTC offset. Treat it as UTC to read the same calendar fields as the clock.
pub fn phone_time(bridge: &Path) -> Option<DateTime<Utc>> {
    let text = fs::read_to_string(bridge.join("video.sock.clock")).ok()?;
    let (local, received) = text.trim().split_once(' ')?;
    let epoch = local.parse::<i64>().ok()?;
    let age = crate::uptime_secs()?.checked_sub(received.parse().ok()?)?;
    if age >= 86400 || !(MIN_EPOCH..MAX_EPOCH).contains(&epoch) {
        return None;
    }
    DateTime::from_timestamp(epoch + age as i64, 0)
}

struct Fix {
    utc: Option<u64>,
    lat: f64,
    lon: f64,
}

impl Fix {
    fn night(&self) -> Option<bool> {
        self.utc.map(|utc| is_night(utc, self.lat, self.lon))
    }
}

fn valid_utc(utc: u64) -> Option<u64> {
    (MIN_EPOCH as u64..=MAX_EPOCH as u64)
        .contains(&utc)
        .then_some(utc)
}

#[derive(Clone, Copy)]
struct SeasonDate {
    date: NaiveDate,
    south: bool,
}

impl SeasonDate {
    fn current(local: Option<DateTime<Utc>>, fix: Option<&Fix>, now: u64) -> Option<Self> {
        let time = local.or_else(|| {
            let utc = fix.and_then(|fix| fix.utc).or_else(|| valid_utc(now))?;
            DateTime::from_timestamp(utc as i64, 0)
        })?;
        Some(Self {
            date: time.date_naive(),
            south: fix.is_some_and(|f| f.lat < 0.0),
        })
    }

    // Restore the date and hemisphere together until a current date arrives.
    fn saved(settings: &Path) -> Option<Self> {
        let text = fs::read_to_string(settings.join(SEASON_DATE_FILE)).ok()?;
        let (date, hemisphere) = text.trim().split_once(' ')?;
        let date = date.parse::<NaiveDate>().ok()?;
        let first = DateTime::from_timestamp(MIN_EPOCH, 0)?.date_naive();
        let last = DateTime::from_timestamp(MAX_EPOCH, 0)?.date_naive();
        if !(first..=last).contains(&date) {
            return None;
        }
        let south = match hemisphere {
            "north" => false,
            "south" => true,
            _ => return None,
        };
        Some(Self { date, south })
    }

    fn encode(self) -> String {
        format!(
            "{} {}",
            self.date,
            if self.south { "south" } else { "north" }
        )
    }

    fn season(self) -> &'static str {
        let offset = if self.south { 6 } else { 0 };
        match (self.date.month() + offset) % 12 {
            0..=2 => "winter",
            3..=5 => "spring",
            6..=8 => "summer",
            _ => "fall",
        }
    }
}

pub struct Lighting {
    pub radio: Option<bool>,
    pub requested: Option<bool>,
    pub dashboard: Option<bool>,
    pub solar: &'static str,
    pub auto_season: bool,
    pub season: String,
    /// Only a current calendar reading can replace the saved background date.
    pub season_date: Option<String>,
}

impl Lighting {
    pub fn read(bridge: &Path, settings: &Path, theme: &str) -> Self {
        Self::read_at(
            bridge,
            settings,
            theme,
            phone_time(bridge),
            SystemTime::now(),
        )
    }

    pub fn read_at(
        bridge: &Path,
        settings: &Path,
        theme: &str,
        local: Option<DateTime<Utc>>,
        now: SystemTime,
    ) -> Self {
        let radio = crate::radio_night(bridge.join("video.sock.night"));
        let requested = crate::effective_night_mode(theme, radio);
        let mut season = season_setting(settings);
        let auto_season = season == "auto";
        let use_solar = solar_enabled(settings);
        let now = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let fix = if auto_season || use_solar {
            fs::read(bridge.join("video.sock.gps.json"))
                .ok()
                .and_then(|data| from_fix(&data, now))
        } else {
            None
        };
        let mut season_date = None;
        if auto_season {
            let current = SeasonDate::current(local, fix.as_ref(), now);
            season_date = current.map(SeasonDate::encode);
            season = current
                .or_else(|| SeasonDate::saved(settings))
                .map_or("summer", SeasonDate::season)
                .into();
        }
        let (dashboard, solar) = if !use_solar {
            (requested, "off")
        } else if let Some(night) = fix.as_ref().and_then(Fix::night) {
            (Some(night), "active")
        } else {
            (requested, "waiting")
        };
        Self {
            radio,
            requested,
            dashboard,
            solar,
            auto_season,
            season_date,
            season,
        }
    }
}

fn from_fix(data: &[u8], now: u64) -> Option<Fix> {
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
    // The phone can provide the calendar date before either the radio or
    // Pi supplies UTC. Fresh coordinates still identify the hemisphere.
    let utc = valid_utc(match fix.get("gps_utc") {
        Some(epoch) => epoch.as_u64()?.checked_add(age)?,
        None => now,
    });
    Some(Fix { utc, lat, lon })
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

    fn automatic_season(
        local: Option<DateTime<Utc>>,
        fix: Option<&Fix>,
        now: u64,
    ) -> Option<&'static str> {
        SeasonDate::current(local, fix, now).map(SeasonDate::season)
    }

    #[test]
    fn automatic_seasons_follow_the_local_calendar_and_hemisphere() {
        let south = Fix {
            utc: Some(1_797_536_520),
            lat: -34.0,
            lon: 151.0,
        };
        let seasons = ["winter", "spring", "summer", "fall"];
        for month in 1..=12 {
            let date = format!("2026-{month:02}-01T00:00:00Z").parse().unwrap();
            let index = month % 12 / 3;
            assert_eq!(automatic_season(Some(date), None, 0), Some(seasons[index]));
            assert_eq!(
                automatic_season(Some(date), Some(&south), 0),
                Some(seasons[(index + 2) % 4])
            );
        }
        // Without the phone, use GPS before system time. An unset clock
        // must leave the saved date intact.
        let june = 1_782_043_920;
        assert_eq!(automatic_season(None, Some(&south), june), Some("summer"));
        assert_eq!(automatic_season(None, None, 1_797_536_520), Some("winter"));
        assert_eq!(automatic_season(None, None, 0), None);
    }

    #[test]
    fn phone_date_uses_fresh_coordinates_even_without_utc() {
        let december = DateTime::from_timestamp(1_797_536_520, 0);
        let sydney = br#"{"lat":-33.87,"lon":151.21,"ts":40}"#;
        let fix = from_fix(sydney, 40);
        assert_eq!(automatic_season(december, fix.as_ref(), 40), Some("summer"));
        assert_eq!(fix.as_ref().and_then(Fix::night), None);
        let stale = from_fix(sydney, 341);
        assert_eq!(
            automatic_season(december, stale.as_ref(), 341),
            Some("winter")
        );
    }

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
        let night = |data: &[u8], now| from_fix(data, now).and_then(|f| f.night());
        let fix = br#"{"lat":47.61,"lon":-122.33,"ts":40,"gps_utc":1797553080}"#;
        assert_eq!(night(fix, 40), Some(false));
        assert_eq!(night(fix, 160), Some(true));
        assert_eq!(night(fix, 341), None);
        assert_eq!(night(fix, 39), None);
        let repeat =
            br#"{"lat":47.61,"lon":-122.33,"ts":160,"gps_utc":1797553080,"gps_age_s":120}"#;
        assert_eq!(night(repeat, 160), Some(true));
        assert_eq!(night(repeat, 341), None);
        assert_eq!(night(br#"{"lat":47.61,"lon":-122.33,"ts":40}"#, 40), None);
        let now = 1_797_553_200;
        assert_eq!(
            night(br#"{"lat":47.61,"lon":-122.33,"ts":1797553200}"#, now),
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
            assert_eq!(night(bad.as_bytes(), now), None);
        }
    }
}
