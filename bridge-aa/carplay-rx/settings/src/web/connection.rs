//! Private, bounded checkpoints for the owner. Reconstruct the export from a
//! small vocabulary. Never copy raw log lines, packet payloads or device IDs.
use super::{APP_BUILD, APP_VERSION, bridge_dir, diag_dir, read_tail, read_trimmed};
use serde::{Deserialize, Serialize};
use std::{
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const HISTORY: &str = "connection-history.json";
const BOOTS: usize = 4;
const MAX_HISTORY: u64 = 96 * 1024;

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Snapshot {
    // Local deduplication only. Restarting settings does not begin a new boot.
    boot: String,
    uptime: u64,
    rx: Option<u64>,
    tx: Option<u64>,
    details: String,
}

fn event(line: &str, phone: bool) -> Option<String> {
    let mut words = line.split_ascii_whitespace();
    let mut out = if phone {
        String::new()
    } else {
        format!("{}ms ", words.next()?.parse::<u64>().ok()?)
    };
    let name = words.next()?;
    let fields: &[&str] = match (phone, name) {
        (
            false,
            "SESSION_START"
            | "AA_NIGHT_WRITE_FAILED"
            | "NO_VERSION_REQUEST"
            | "TLS_OK"
            | "DASHBOARD_VISIBLE"
            | "DASHBOARD_WAIT_VISIBLE"
            | "CARPLAY_WAITING"
            | "CARPLAY_WAIT_CANCELLED"
            | "CARPLAY_FIRST_FRAME"
            | "VIDEO_RESETUP"
            | "VIDEO_RESUME_IN_PLACE"
            | "VIDEO_RESUME_PENDING"
            | "VIDEO_MANUAL_SETUP"
            | "VIDEO_REFRESH_REQUEST"
            | "VIDEO_MANUAL_SKIPPED"
            | "VIDEO_SETUP_TIMEOUT"
            | "VIDEO_SETUP_REFUSED"
            | "VIDEO_RESUME_IDR"
            | "TRANSPORT_CLOSED"
            | "FATAL",
        ) => &[],
        (false, "RX") if words.next()? == "version" => return Some(out + "VERSION_REQUEST"),
        (false, "VIDEO_RESUME_WAITING:") => return Some(out + "VIDEO_RESUME_WAITING"),
        (false, "VIDEO_FOCUS") => {
            return match words.next()? {
                "native" => Some(out + "VIDEO_FOCUS native"),
                "projected" => Some(out + "VIDEO_FOCUS projected"),
                _ => None,
            };
        }
        (false, "VIDEO_DISPLAY") => &["size", "margins", "config", "fps"],
        (false, "AA_NIGHT_MODE") => &["night", "forwarded"],
        (true, "CP_NIGHT_MODE") => &["phase", "theme", "mode"],
        (false, "AA_TOUCH_DISPLAY") => &["input", "canvas"],
        (false, "AA_INPUT_BINDING_STATUS") => &["status"],
        (false, "AA_CALL_OFFER") => &["answer", "end", "hook", "tel", "cluster"],
        (false, "AA_CALL_CHANNEL") => &["ready"],
        (false, "AA_CALL_AUDIO") => &["sink", "hz", "channels", "blocks", "peak", "clipped", "underflows", "stalls", "fallback", "late", "max_wait_ms"],
        (false, "AUDIO_FOCUS") => &["state"],
        (false, "AA_CALL_VOICE_UNAVAILABLE") => &[],
        (false, "AA_CALL_KEY") => &["key", "long", "forwarded"],
        (true, "CP_CALL_SUBSCRIBE") => &["sent", "controls"],
        (true, "CP_CALL_HOLD") => &["hold", "sent"],
        (true, "CP_CALL_HID") => &["button", "tracked"],
        (true, "CP_CALL_PLAY_PAUSE" | "CP_CALL_OPEN_PHONE") => &[],
        (false, "AA_TOUCH") => &["action", "target", "valid", "sent", "map", "result"],
        (false, "AA_CALIBRATION") => &["state", "saved"],
        (false, "AA_TOUCH_MAP") => &["mode", "detected", "shift"],
        (false, "VIDEO_START" | "VIDEO_STOP" | "VIDEO_STALE_ACK") => &["session", "config"],
        (false, "VIDEO_RATE") => &["ms", "phone", "sent", "acked", "full_ms", "bytes"],
        (false, "VIDEO_PREPARE_SLOW" | "VIDEO_SEND_SLOW") => &["duration_us", "bytes"],
        (true, "VIDEO_RELAY_SLOW") => &["wait_ms", "bytes"],
        (true, "CP_AUDIO") => &["route", "codec", "hz", "channels", "out_hz", "out_channels", "requested_ms", "timed"],
        (true, "CP_AUDIO_TIMING") => &["output_ms"],
        (true, "CP_AUDIO_START") => &["requested_ms", "queued_ms"],
        (true, "CP_AUDIO_PLAYOUT") => &["queued_ms", "jitter_ms"],
        (true, "CP_AUDIO_REBUFFER") => &["queued_ms"],
        (true, "CP_AUDIO_GAP") => &["gaps", "missing_samples", "hz", "channels"],
        (true, "CP_AUDIO_DROP") => &["blocks", "hz", "channels", "queued_ms"],
        (true, "CP_MIC_READY") => &["rate", "channels"],
        (false, "AA_VOLUME_KEYS") => &["up", "down"],
        (false, "AA_VOLUME_PRESS") => &["up", "forwarded", "call"],
        (false, "AA_MIC_REQUEST") => &["open", "voice"],
        (false, "AA_MIC_OPEN_REJECTED" | "AA_MIC_UNAVAILABLE") => &[],
        (false, "AA_MIC_STATS") => &["rate", "voice", "frames", "dropped", "peak", "clipped", "max_gap_ms"],
        (false, "AUDIO_START") => &["session", "waited_ms", "focus_ms", "discarded", "call", "preroll_ms", "timed"],
        (false, "AUDIO_STOP") => &["session", "reason"],
        (false, "AUDIO_UNDERFLOW") => &["n", "sent", "acks"],
        (false, "AUDIO_STATS") => &["sent", "acks", "unacked", "streaming", "discarded", "underflows", "peak"],
        (false, "AUDIO_ACK_STALL") => &["unacked", "window"],
        (false, "AUDIO_PCM_GAP") => &["gap_us", "max_loop_gap_us", "late_us"],
        (false, "AUDIO_CLOCK_RESYNC") => &["late_us"],
        (false, "VIDEO_READY" | "VIDEO_ACK_STALL") => &["window", "unacked"],
        (false, "VIDEO_FOCUS_FRAME" | "VIDEO_FOCUS_ACK" | "VIDEO_ACK_RECOVERED") => {
            &["source", "delay_ms"]
        }
        (false, "CARPLAY_DISCONNECTED") => &["screen"],
        (false, "SESSION_END") => &["frames"],
        (
            true,
            "CP_INIT" | "CP_RECORD" | "CP_SCREEN_OPEN" | "CP_LAYOUT_FALLBACK" | "CP_RTSP_TEARDOWN"
            | "AIRPLAY_READY",
        ) => &[],
        (true, "CP_DISPLAY") => &["scale", "view", "max_fps"],
        (true, "CP_VIDEO_CONFIG") => &["size"],
        (true, "CP_VIDEO_FIRST_FRAME") => &["screen_ms"],
        (true, "SCREEN_ERR") => &["errno"],
        (true, "CP_RTSP_END") => &["reason"],
        (true, "CP_RTSP_REJECT") => &["method", "status"],
        (true, "CP_SESSION_END") => &["recorded", "video", "view", "record_ms"],
        _ => return None,
    };
    out.push_str(name);
    // At most one value per field. Never forward a free-form error or label.
    let args: Vec<_> = words.take(11).filter_map(|w| w.split_once('=')).collect();
    for key in fields {
        let Some((_, value)) = args.iter().find(|(k, _)| k == key) else {
            continue;
        };
        let allowed = match *key {
            "method" => matches!(
                *value,
                "Setup"
                    | "Record"
                    | "Teardown"
                    | "Get"
                    | "Post"
                    | "Put"
                    | "SetPeers"
                    | "Options"
                    | "Announce"
                    | "Flush"
                    | "Pause"
            ),
            "route" => matches!(*value, "music" | "alternate" | "main" | "call"),
            "sink" => matches!(*value, "media" | "voice"),
            "codec" => matches!(*value, "aac" | "pcm" | "opus" | "other"),
            "timed" => matches!(*value, "0" | "1"),
            "state" if name == "AUDIO_FOCUS" => matches!(*value, "1" | "2" | "3" | "4" | "5" | "6" | "7"),
            "state" => super::is_calibration_state(value),
            "reason" if name == "AUDIO_STOP" => matches!(
                *value,
                "focus_lost" | "guidance_only" | "voice" | "idle" | "carplay_disconnected" | "media_end" | "media_restart" | "source_change"
            ),
            "reason" => matches!(
                *value,
                "closed" | "timeout" | "keepalive" | "teardown" | "io" | "idle" | "other"
            ),
            "source" | "target" | "screen" => matches!(*value, "menu" | "waiting" | "phone"),
            "night" | "forwarded" | "up" | "down" | "call" | "open" | "voice"
            | "answer" | "end" | "hook" | "tel" | "cluster" | "long"
            | "ready" | "tracked" | "controls" | "hold" => matches!(*value, "0" | "1"),
            "sent" if matches!(name, "CP_CALL_SUBSCRIBE" | "CP_CALL_HOLD") => matches!(*value, "0" | "1"),
            "key" => matches!(*value, "answer" | "end" | "hook" | "tel" | "cluster"),
            "button" => matches!(*value, "1" | "2" | "3"),
            "theme" => matches!(*value, "auto" | "day" | "night"),
            "phase" => matches!(*value, "info" | "live"),
            "mode" if name == "CP_NIGHT_MODE" => matches!(*value, "day" | "night" | "unknown"),
            "map" | "mode" => {
                matches!(*value, "auto" | "grid" | "video" | "visible" | "calibrated")
            }
            "result" => matches!(
                *value,
                "ok" | "format" | "grid" | "visible" | "bounds" | "canvas" | "socket"
            ),
            "recorded" | "video" => matches!(*value, "true" | "false"),
            "view" if phone && name == "CP_SESSION_END" => matches!(*value, "true" | "false"),
            "input" | "canvas" | "size" | "margins" | "view" => value
                .split_once('x')
                .is_some_and(|(x, y)| x.parse::<u16>().is_ok() && y.parse::<u16>().is_ok()),
            _ => value.parse::<i32>().is_ok(),
        };
        if allowed && value.len() <= 12 {
            let _ = write!(out, " {key}={value}");
        }
    }
    Some(out)
}

fn phone_rate(row: &str) -> Option<f64> {
    let count = |key| {
        row.split_ascii_whitespace()
            .find_map(|word| word.strip_prefix(key)?.parse::<u32>().ok())
    };
    let ms = count("ms=")?;
    if ms == 0 {
        return None;
    }
    Some(f64::from(count("phone=")?) * 1000.0 / f64::from(ms))
}

// Keep a separate, bounded setup trace. Do not copy log arguments, even
// when a future build adds a device name or a pairing code to a line.
fn setup_event(line: &str) -> Option<&str> {
    let event = line.split_ascii_whitespace().next()?;
    matches!(
        event,
        "BT_HOTSPOT_UNAVAILABLE" | "BT_HOTSPOT_READY"
        | "BT_AGENT_READY" | "BT_AGENT_FAILED" | "BT_AGENT_RELEASED"
        | "BT_IAP2_REGISTER_FAILED" | "BT_IAP2_READY" | "BT_IAP2_RELEASED"
        | "BT_ADVERTISEMENT_DEGRADED" | "BT_DISCOVERABLE" | "BT_DISCOVERY_FAILED"
        | "BT_HIDDEN" | "BT_HIDE_FAILED" | "BT_PAIR_REQUEST" | "BT_PAIR_ACCEPTED"
        | "BT_PAIR_REJECTED" | "BT_LEGACY_PAIR_REJECTED" | "BT_PAIR_CANCELLED"
        | "BT_PAIR_TIMEOUT" | "BT_PAIRED" | "BT_TRUSTED" | "BT_TRUST_FAILED"
        | "BT_RECONNECT_OK" | "BT_RECONNECT_SKIPPED" | "BT_RECONNECT_FAILED"
        | "BT_IAP2_CONNECTED" | "BT_IAP2_SOCKET_FAILED" | "BT_IAP2_CLOSED"
        | "BT_AUTH_OK" | "BT_AUTH_FAILED" | "BT_IDENTIFIED" | "BT_IDENTIFICATION_FAILED"
        | "BT_WIFI_REQUEST" | "BT_WIFI_REPLY_QUEUED" | "BT_WIFI_REPLY_FAILED"
    ).then_some(event)
}

// BlueZ can observe a failed Classic link before a pairing agent is called.
// Keep its Linux management status bytes separate from the receiver trace.
fn link_event(line: &str) -> Option<&str> {
    let (pid, event) = line.strip_prefix("bluetoothd[")?.split_once("]: BT_LINK ")?;
    pid.parse::<u32>().ok()?;
    if event == "CONNECTED" {
        return Some(event);
    }
    let (name, code) = event.split_once(" 0x")?;
    (matches!(name, "CONNECT_FAILED" | "AUTH_FAILED" | "DISCONNECTED")
        && code.len() == 2 && code.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(event)
}

// Leases can outlive a device. Count only entries matching a current AP
// station, and never persist either source or attribute a lease to a phone.
fn hotspot_counts(stations: &str, leases: &str) -> (usize, usize) {
    let mut associated = 0;
    let mut with_lease = 0;
    for addr in stations.lines().filter_map(|line| {
        line.strip_prefix("Station ")?.split_ascii_whitespace().next()
    }) {
        associated += 1;
        if leases.lines().any(|line| {
            line.split_ascii_whitespace().nth(1).is_some_and(|mac| mac.eq_ignore_ascii_case(addr))
        }) {
            with_lease += 1;
        }
    }
    (associated, with_lease)
}

fn hotspot() -> Option<(usize, usize)> {
    if !Path::new("/run/hostapd.pid").exists() {
        return None;
    }
    let leases = read_tail("/run/dnsmasq.leases", 32 * 1024)?;
    let stations = std::process::Command::new("timeout")
        .args(["1", "/usr/sbin/iw", "dev", "wlan0", "station", "dump"])
        .output().ok()?;
    stations.status.success().then(|| hotspot_counts(&String::from_utf8_lossy(&stations.stdout), &leases))
}

fn summarize(log: &str, phone: bool) -> String {
    let mut recent = std::collections::VecDeque::new();
    let mut setup = std::collections::VecDeque::new();
    // A burst of taps or a long animation must not erase setup and Home
    // transitions. Keep separate bounded samples, with session timestamps.
    let mut touches = std::collections::VecDeque::new();
    let mut rates = std::collections::VecDeque::new();
    let mut busiest = None;
    // Keep the first occurrence of each allowed audio event in the trace.
    // Periodic healthy counters can otherwise erase a startup interruption.
    let mut first_audio = Vec::new();
    let mut audio_start = None;
    let mut first_rate = None;
    let mut audio = std::collections::VecDeque::new();
    let mut microphone = std::collections::VecDeque::new();
    let mut call_audio = std::collections::VecDeque::new();
    let mut volume = std::collections::VecDeque::new();
    let mut calls = std::collections::VecDeque::new();
    let mut slow = std::collections::VecDeque::new();
    let mut inputs = 0;
    let mut rejected = 0;
    let mut delivered = 0;
    let mut before_record = 0;
    let mut before_video = 0;
    let mut configs = 0;
    for line in log.lines() {
        if phone && let Some(step) = setup_event(line) {
            if setup.len() == 24 {
                setup.pop_front();
            }
            setup.push_back(step);
            continue;
        }
        if !phone
            && line
                .split_once(' ')
                .is_some_and(|(_, s)| s.starts_with("TX codec_config "))
        {
            configs += 1;
        }
        let Some(row) = event(line, phone) else {
            continue;
        };
        let name = row.split_ascii_whitespace().nth(usize::from(!phone)).unwrap_or_default();
        // Keep the most recent call formats even after music has resumed.
        if name == "AA_CALL_AUDIO" || row.starts_with("CP_AUDIO route=call ") {
            if call_audio.len() == 3 {
                call_audio.pop_front();
            }
            call_audio.push_back(row);
            continue;
        }
        let audio_event = name.starts_with("AUDIO_") || name.starts_with("CP_AUDIO");
        if audio_event && name != "AUDIO_STATS" && !first_audio.iter().any(|(key, _)| key == name) {
            first_audio.push((name.to_owned(), row.clone()));
        }
        if name == "AUDIO_START" {
            audio_start = Some(row);
            continue;
        }
        if row.starts_with("CP_SESSION_END recorded=false") {
            before_record += 1;
        } else if row.starts_with("CP_SESSION_END recorded=true video=false") {
            before_video += 1;
        }
        let (queue, limit) = if row.contains("ms AA_CALL_KEY")
            || row.starts_with("CP_CALL_HID")
            || row.starts_with("CP_CALL_HOLD")
            || matches!(row.as_str(), "CP_CALL_PLAY_PAUSE" | "CP_CALL_OPEN_PHONE")
        {
            (&mut calls, 8)
        } else if row.contains("ms AA_MIC_STATS ") {
            (&mut microphone, 3)
        } else if row.contains("ms AA_VOLUME_PRESS ") {
            (&mut volume, 4)
        } else if row.contains("ms AUDIO_") || row.starts_with("CP_AUDIO_") {
            (&mut audio, 6)
        } else if row.contains("_SLOW ") {
            (&mut slow, 4)
        } else if row.contains("ms AA_TOUCH ") {
            inputs += 1;
            rejected += usize::from(row.contains(" valid=0"));
            delivered += usize::from(row.contains(" sent=1"));
            (&mut touches, 8)
        } else if row.contains("ms VIDEO_RATE ") {
            // Static video while the owner opens Diagnostics can displace
            // every sample from the preceding scroll. Keep one active interval.
            first_rate.get_or_insert_with(|| row.clone());
            if let Some(fps) = phone_rate(&row)
                && busiest.as_ref().is_none_or(|(peak, _)| fps >= *peak)
            {
                busiest = Some((fps, row.clone()));
            }
            (&mut rates, 8)
        } else {
            (&mut recent, 40)
        };
        if queue.len() == limit {
            queue.pop_front();
        }
        queue.push_back(row);
    }
    let mut out = if phone {
        format!(
            "Receiver (recent log, sessions ending before RECORD={before_record}, recorded sessions ending before video={before_video})\n"
        )
    } else {
        format!("Android Auto (ms from session start, recent codec configurations={configs})\n")
    };
    if !setup.is_empty() {
        let _ = writeln!(out, "Bluetooth setup: {}", setup.make_contiguous().join(" -> "));
    }
    if recent.is_empty() && setup.is_empty() && call_audio.is_empty() {
        out.push_str("No events yet\n");
    }
    first_audio.retain(|(_, row)| !recent.contains(row));
    for row in recent {
        let _ = writeln!(out, "{row}");
    }
    for (_, row) in first_audio {
        if audio_start.as_ref() != Some(&row) && !audio.contains(&row) {
            let _ = writeln!(out, "{row}");
        }
    }
    if let Some(row) = audio_start {
        let _ = writeln!(out, "{row}");
    }
    if inputs > 0 {
        let _ = writeln!(
            out,
            "Sampled touch events={inputs} rejected={rejected} delivered={delivered}"
        );
        for row in touches {
            let _ = writeln!(out, "{row}");
        }
    }
    for row in calls.into_iter().chain(audio).chain(call_audio).chain(microphone).chain(volume).chain(slow) {
        let _ = writeln!(out, "{row}");
    }
    if !rates.is_empty() {
        out.push_str("Phone video samples (frame counts per interval, full_ms is time waiting for radio capacity)\n");
        if let Some(row) = first_rate
            && !rates.contains(&row)
            && busiest.as_ref().is_none_or(|(_, peak)| *peak != row)
        {
            let _ = writeln!(out, "First sample in this log\n{row}");
        }
        if let Some((_, row)) = busiest
            && !rates.contains(&row)
        {
            let _ = writeln!(
                out,
                "Highest phone frame rate in this log\n{row}\nRecent intervals"
            );
        }
        for row in rates {
            let _ = writeln!(out, "{row}");
        }
    }
    out
}

fn number(path: impl AsRef<Path>) -> Option<u64> {
    read_trimmed(path)?.parse().ok()
}
fn shown(n: Option<u64>) -> String {
    n.map_or_else(|| "?".into(), |v| v.to_string())
}

fn capture() -> Snapshot {
    let usb = std::env::var_os("AA_TEST_USB_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/sys/module/aa_bulk/parameters".into());
    let flag = |key| match read_trimmed(usb.join(key)).as_deref() {
        Some("Y" | "1") => "yes",
        Some("N" | "0") => "no",
        _ => "?",
    };
    let online = flag("usb_online");
    let accessory = flag("accessory_active");
    let rx = number(usb.join("rx_bytes"));
    let tx = number(usb.join("tx_bytes"));
    let bridge = bridge_dir();
    let marker = |suffix: &str| bridge.join(format!("video.sock.{suffix}")).exists();
    let stage = if online == "no" {
        "USB offline"
    } else if accessory == "no" {
        "Waiting for USB accessory mode"
    } else if rx == Some(0) && tx == Some(0) {
        "No Android Auto bulk traffic yet"
    } else if !marker("display") {
        "Waiting for the radio display"
    } else if marker("streaming") {
        "Phone video relayed"
    } else if marker("touch") || marker("airplay") {
        "Phone setup, waiting for video"
    } else {
        "Radio display negotiated, no phone stream"
    };
    let mut details = format!(
        "Tarmac {APP_VERSION} ({APP_BUILD})\n{stage}\nUSB online={online} accessory={accessory} aoa_completed={} errors={}\n",
        shown(number(usb.join("aoa_completed"))),
        shown(number(usb.join("aoa_errors")))
    );
    for name in ["aa", "radio", "dashboard", "web"] {
        let n = number(format!("/run/carfluxoid-svc/carfluxoid-{name}.count"));
        let _ = write!(details, "{name}_starts={} ", shown(n));
    }
    details.push('\n');
    let options = tarmac_config::options();
    let theme = options.theme;
    let _ = writeln!(
        details,
        "Saved preferences max_fps={} pcm_music={} pcm_calls={} phone_play_pause={}",
        options.fps,
        options.pcm_music,
        options.pcm_calls,
        tarmac_config::phone_play_pause()
    );
    let lighting = tarmac_config::lighting::Lighting::read(&bridge, &tarmac_config::dir(), &theme);
    let _ = writeln!(
        details,
        "Appearance radio={} theme={theme} requested={} dashboard={} solar={}",
        tarmac_config::mode_label(lighting.radio),
        tarmac_config::mode_label(lighting.requested),
        tarmac_config::mode_label(lighting.dashboard),
        lighting.solar,
    );
    if let Some(g) = super::current_display() {
        let (w, h) = g.visible_size();
        let _ = writeln!(
            details,
            "Canvas {}x{} margins {}x{} visible {w}x{h}",
            g.width, g.height, g.margin_w, g.margin_h
        );
    }
    let mut aa = read_tail(bridge.join("session.log.old"), 32 * 1024).unwrap_or_default();
    aa.push('\n');
    aa.push_str(&read_tail(bridge.join("session.log"), 96 * 1024).unwrap_or_default());
    let logs = std::env::var_os("AA_LOG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/var/log".into());
    // USB discovery runs before the Android Auto trace opens. Preserve the
    // order of re-enumerations, without copying stderr or inferring who
    // requested accessory mode from the switch alone.
    let discovery = read_tail(logs.join("carfluxoid-aa.log"), 32 * 1024).unwrap_or_default();
    let mut steps = discovery
        .lines()
        .rev()
        .filter_map(|line| {
            let (key, _) = line.split_once(':')?;
            matches!(
                key,
                "MTP_DISCOVERY"
                    | "MTP_READY"
                    | "MTP_CLOSED"
                    | "MTP_SWITCHED_TO_ACCESSORY"
                    | "USB_WAIT_ONLINE"
                    | "USB_ONLINE"
            )
            .then_some(key)
        })
        .take(12)
        .collect::<Vec<_>>();
    if !steps.is_empty() {
        steps.reverse();
        let _ = writeln!(details, "Recent USB discovery: {}", steps.join(" -> "));
    }
    if let Some((associated, leased)) = hotspot() {
        let _ = writeln!(details, "Hotspot stations={associated} with_dhcp_lease={leased}");
    }
    if let Some(log) = read_tail(logs.join("bluetoothd.log"), 32 * 1024) {
        let mut links = log.lines().rev().filter_map(link_event).take(12).collect::<Vec<_>>();
        if !links.is_empty() {
            links.reverse();
            let _ = writeln!(details, "Bluetooth Classic (BlueZ): {}", links.join(" -> "));
        }
    }
    let radio = read_tail(logs.join("carfluxoid-radio.log"), 128 * 1024).unwrap_or_default();
    details.push_str(&summarize(&aa, false));
    details.push_str(&summarize(&radio, true));
    Snapshot {
        boot: read_trimmed("/proc/sys/kernel/random/boot_id").unwrap_or_default(),
        uptime: read_trimmed("/proc/uptime")
            .and_then(|s| s.split('.').next()?.parse().ok())
            .unwrap_or(0),
        rx,
        tx,
        details,
    }
}

fn history(dir: &Path) -> io::Result<Vec<Snapshot>> {
    let file = match File::open(dir.join(HISTORY)) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut data = Vec::new();
    file.take(MAX_HISTORY + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_HISTORY {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(serde_json::from_slice(&data)?)
}

fn checkpoint(dir: &Path, now: Snapshot) -> io::Result<()> {
    if now.boot.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let mut records = match history(dir) {
        Ok(h) => h,
        Err(e)
            if e.kind() == io::ErrorKind::InvalidData
                || e.kind() == io::ErrorKind::UnexpectedEof =>
        {
            Vec::new()
        }
        Err(e) => return Err(e),
    };
    if let Some(last) = records.first().filter(|r| r.boot == now.boot) {
        let elapsed = now.uptime.saturating_sub(last.uptime);
        // Ignore normal streaming traffic between five-minute checkpoints.
        if last.details == now.details && (elapsed < 300 || (last.rx, last.tx) == (now.rx, now.tx))
        {
            return Ok(());
        }
        if now.uptime > 120 && elapsed < 15 {
            return Ok(());
        }
    }
    records.retain(|r| r.boot != now.boot);
    records.truncate(BOOTS - 1);
    records.insert(0, now);
    let data = serde_json::to_vec(&records)?;
    if data.len() as u64 > MAX_HISTORY {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let tmp = dir.join(".connection-history.tmp");
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)?;
    file.write_all(&data)?;
    file.sync_all()?;
    fs::rename(tmp, dir.join(HISTORY))?;
    File::open(dir)?.sync_all()
}

static SAVE_FAILED: AtomicBool = AtomicBool::new(false);

pub(super) fn start() {
    // Only the settings worker writes history. Never block the USB or radio loop.
    let started = std::thread::Builder::new()
        .name("connection-log".into())
        .spawn(|| {
            loop {
                let result = checkpoint(&diag_dir(), capture());
                let failed = SAVE_FAILED.swap(result.is_err(), Ordering::Relaxed);
                if let Err(e) = result
                    && !failed
                {
                    eprintln!("CONNECTION_CHECKPOINT_FAILED {e}");
                }
                std::thread::sleep(Duration::from_secs(5));
            }
        });
    if started.is_err() {
        SAVE_FAILED.store(true, Ordering::Relaxed);
    }
}

fn render(now: Snapshot, previous: Vec<Snapshot>) -> String {
    let mut out = String::from(
        "Tarmac connection report v1\nAn ACK confirms radio traffic only. It cannot confirm the picture was displayed.\n",
    );
    if SAVE_FAILED.load(Ordering::Relaxed) {
        out.push_str(
            "Warning: automatic history unavailable. Save this live report before disconnecting.\n",
        );
    }
    let mut entries = previous
        .into_iter()
        .filter(|r| r.boot != now.boot)
        .take(BOOTS - 1)
        .collect::<Vec<_>>();
    entries.insert(0, now);
    for (i, r) in entries.iter().enumerate() {
        let label = if i == 0 {
            "Current boot".to_string()
        } else {
            format!("Previous boot {i}")
        };
        let _ = writeln!(
            out,
            "\n=== {label} at +{}s ===\nUSB rx_bytes={} tx_bytes={}\n{}",
            r.uptime,
            shown(r.rx),
            shown(r.tx),
            r.details
        );
    }
    out
}

pub(super) fn report() -> String {
    // Sample now even if the previous checkpoint is only a few seconds old.
    render(capture(), history(&diag_dir()).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn bluez_link_status_only_accepts_known_events_and_single_bytes() {
        for s in ["CONNECTED", "CONNECT_FAILED 0x04", "AUTH_FAILED 0x0a", "DISCONNECTED 0x03"] {
            assert_eq!(link_event(&format!("bluetoothd[321]: BT_LINK {s}")), Some(s));
        }
        for s in ["CONNECTED PRIVATE", "AUTH_FAILED 0x012345", "AUTH_FAILED 0xzz",
                  "DISCONNECTED 0x01 PRIVATE", "PRIVATE 0xff"] {
            assert_eq!(link_event(&format!("bluetoothd[321]: BT_LINK {s}")), None);
        }
        assert!(link_event("another[123]: BT_LINK CONNECTED").is_none());
    }

    #[test]
    fn setup_trace_is_bounded_and_never_copies_pairing_data() {
        let mut log = "BT_PAIR_CANCELLED\n".repeat(100);
        log.push_str("BT_PAIR_REQUEST passkey=123456\nBT_PRIVATE addr=PRIVATE\nBT_IAP2_CONNECTED peer=PRIVATE\nBT_WIFI_REPLY_QUEUED ssid=PRIVATE\n");
        log.push_str(&"CP_RECORD\n".repeat(60));
        let report = summarize(&log, true);
        assert!(report.contains("BT_PAIR_REQUEST -> BT_IAP2_CONNECTED -> BT_WIFI_REPLY_QUEUED"));
        assert_eq!(report.matches("BT_PAIR_CANCELLED").count(), 21);
        assert!(!report.contains("PRIVATE") && !report.contains("123456"));
        assert!(!summarize(&log, false).contains("BT_PAIR_REQUEST"));
    }

    #[test]
    fn offline_leases_are_not_counted_as_connected_phones() {
        let stations = "Station 02:00:00:00:00:aa (on wlan0)\n\tsignal: -55\nStation 02:00:00:00:00:bb (on wlan0)\n";
        let leases = "0 02:00:00:00:00:AA 172.31.0.10 Name *\n0 02:00:00:00:00:cc 172.31.0.12 Other *\n";
        assert_eq!(hotspot_counts(stations, leases), (2, 1));
        assert_eq!(hotspot_counts("", leases), (0, 0));
    }

    fn sample(id: u8, uptime: u64) -> Snapshot {
        Snapshot {
            boot: format!("opaque-{id}"),
            uptime,
            rx: Some(uptime),
            tx: Some(0),
            details: format!("test-{id}\n"),
        }
    }

    #[test]
    fn startup_audio_problems_survive_later_healthy_playback() {
        let mut log = String::from(
            "100 AUDIO_START session=1 discarded=0 waited_ms=250 focus_ms=120 timed=1\n\
             300 AUDIO_PCM_GAP gap_us=200000 max_loop_gap_us=3000 late_us=0 data=PRIVATE\n\
             375 AUDIO_UNDERFLOW n=1 sent=19 acks=19\n\
             411 AUDIO_CLOCK_RESYNC late_us=91000\n\
             501 AUDIO_STOP session=1 reason=focus_lost\n\
             8000 AUDIO_START session=2 discarded=0 waited_ms=250 focus_ms=0\n",
        );
        log.push_str(&"15000 AUDIO_STATS sent=400 underflows=1\n".repeat(80));
        let aa = summarize(&log, false);
        assert!(aa.contains("focus_ms=120 discarded=0 timed=1") && aa.contains("session=2"));
        assert!(aa.contains("max_loop_gap_us=3000 late_us=0"));
        assert!(aa.contains("375ms AUDIO_UNDERFLOW n=1"));
        assert!(aa.contains("AUDIO_CLOCK_RESYNC late_us=91000"));
        assert!(aa.contains("AUDIO_STOP session=1 reason=focus_lost"));
        assert!(!summarize("37 AUDIO_STOP session=2 reason=PRIVATE", false).contains("PRIVATE"));
        assert!(!aa.contains("PRIVATE"));
        assert_eq!(aa.matches("AUDIO_STATS").count(), 6);
        let cp = summarize(&("CP_AUDIO_TIMING output_ms=75\nCP_AUDIO_PLAYOUT queued_ms=250 jitter_ms=25 secret=PRIVATE\nCP_AUDIO_GAP gaps=1 missing_samples=288\n".to_owned()
            + &"CP_AUDIO_DROP blocks=16\n".repeat(80)), true);
        assert!(cp.contains("CP_AUDIO_TIMING output_ms=75"));
        assert!(cp.contains("missing_samples=288"));
        assert!(cp.contains("queued_ms=250 jitter_ms=25") && !cp.contains("PRIVATE"));
        assert_eq!(cp.matches("CP_AUDIO_DROP").count(), 6);
    }

    #[test]
    fn checkpoints_follow_boot_not_process_and_survive_interrupted_writes() {
        let dir = std::env::temp_dir().join(format!("connection-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let save = |s| checkpoint(&dir, s).unwrap();
        for id in 1..=5 {
            save(sample(id, 10));
        }
        assert_eq!(
            fs::metadata(dir.join(HISTORY))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        // Same boot, including a settings restart. Higher byte counts alone should
        // not replace the checkpoint every five seconds.
        save(sample(5, 20));
        assert_eq!(history(&dir).unwrap()[0].uptime, 10);
        save(sample(5, 340));
        let mut lost = sample(5, 345);
        lost.details = "VIDEO_FOCUS native".into();
        save(lost);
        assert_eq!(history(&dir).unwrap()[0].uptime, 340);
        let mut resumed = sample(5, 356);
        resumed.details = "VIDEO_FOCUS_ACK".into();
        save(resumed);
        fs::write(dir.join(".connection-history.tmp"), b"incomplete").unwrap();
        let h = history(&dir).unwrap();
        assert_eq!(h.len(), BOOTS);
        assert_eq!(h[0].details, "VIDEO_FOCUS_ACK");
        let current = render(sample(5, 357), h);
        assert_eq!(current.matches("test-5").count(), 1);
        assert!(!current.contains("opaque-") && !current.contains("test-1"));
        assert!(current.contains("test-2") && current.contains("Previous boot 3"));
        save(sample(6, 1));
        let next = render(sample(6, 2), history(&dir).unwrap());
        assert!(next.contains("Previous boot 1 at +356s") && next.contains("VIDEO_FOCUS_ACK"));
        assert!(!next.contains("test-2"));
        fs::write(dir.join(HISTORY), b"[{").unwrap();
        save(sample(7, 10));
        assert_eq!(history(&dir).unwrap(), [sample(7, 10)]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn media_diagnostics_are_bounded_and_do_not_displace_setup() {
        let mut log = "10 VIDEO_DISPLAY size=1920x1080 margins=926x0 config=0 fps=30\n2010 VIDEO_RATE ms=2000 phone=18 sent=18 acked=18 bytes=223111 raw=PRIVATE\n".to_string();
        log.push_str(&"4000 VIDEO_RATE ms=2000 phone=60 sent=60 acked=59 bytes=1024000\n4001 AUDIO_STATS sent=890 peak=31000 underflows=2 content=PRIVATE\n4010 VIDEO_SEND_SLOW duration_us=31000 bytes=5600\n".repeat(100));
        let aa = summarize(&log, false);
        assert!(aa.contains("fps=30") && aa.contains("bytes=223111"));
        assert_eq!(aa.matches("AUDIO_STATS").count(), 6);
        assert_eq!(aa.matches("VIDEO_SEND_SLOW").count(), 4);
        assert!(!aa.contains("PRIVATE"));
        let cp = summarize("CP_AUDIO route=music codec=aac hz=48000 channels=2 out_hz=48000 out_channels=2 name=PRIVATE\nCP_AUDIO route=PRIVATE codec=PRIVATE hz=PRIVATE\nCP_AUDIO_GAP gaps=8 missing_samples=3840", true);
        assert!(cp.contains("route=music codec=aac hz=48000 channels=2"));
        assert!(cp.contains("gaps=8 missing_samples=3840"));
        assert!(!cp.contains("PRIVATE"));
    }

    #[test]
    fn voice_report_keeps_only_bounded_levels_and_control_events() {
        let mut log = "1 AA_VOLUME_KEYS up=0 down=1 name=PRIVATE\n2 AUDIO_START session=4 discarded=0 call=1 preroll_ms=40\n".to_string();
        log.push_str("2 AUDIO_FOCUS state=6 name=PRIVATE\n2 AUDIO_FOCUS state=PRIVATE\n");
        log.push_str(&"2 AA_CALL_AUDIO sink=voice hz=16000 channels=1 blocks=100 peak=32767 clipped=2 underflows=1 stalls=0 fallback=0 late=5 max_wait_ms=200 data=PRIVATE\n".repeat(10));
        log.push_str("2 AA_CALL_AUDIO sink=PRIVATE hz=PRIVATE\n");
        log.push_str(&"3 AA_MIC_STATS rate=16000 voice=0 frames=188 dropped=1 peak=2345 clipped=0 max_gap_ms=48 pcm=PRIVATE\n4 AA_VOLUME_PRESS up=1 forwarded=1 call=1 text=PRIVATE\n".repeat(20));
        log.push_str("5 AUDIO_STATS sent=1 acks=1 unacked=0 window=4 session=4 streaming=1 discarded=0 underflows=0 peak=8000 focus=2");
        let aa = summarize(&log, false);
        assert!(aa.contains("up=0 down=1") && aa.contains("call=1 preroll_ms=40"));
        assert_eq!(aa.matches("AA_MIC_STATS").count(), 3);
        assert_eq!(aa.matches("AA_CALL_AUDIO").count(), 3);
        assert!(aa.contains("AUDIO_FOCUS state=6") && aa.contains("fallback=0 late=5 max_wait_ms=200"));
        assert!(aa.contains("sink=voice hz=16000 channels=1 blocks=100 peak=32767 clipped=2 underflows=1 stalls=0"));
        assert_eq!(aa.matches("AA_VOLUME_PRESS").count(), 4);
        assert!(aa.contains("dropped=1 peak=2345 clipped=0 max_gap_ms=48"));
        assert!(aa.contains("peak=8000"));
        let cp = summarize("CP_MIC_READY rate=24000 channels=1 name=PRIVATE\nCP_AUDIO route=call codec=opus hz=24000 channels=1", true);
        assert!(cp.contains("rate=24000 channels=1") && cp.contains("route=call codec=opus"));
        assert_eq!(cp.matches("route=call").count(), 1);
        assert!(!aa.contains("PRIVATE") && !cp.contains("PRIVATE"));
    }

    #[test]
    fn phone_buttons_are_bounded_and_exclude_caller_data() {
        let mut log =
            "5 AA_CALL_OFFER tel=1 cluster=0 answer=0 end=0 hook=0 caller=PRIVATE\n".to_string();
        log.push_str(
            &"7 AA_CALL_KEY key=tel long=0 forwarded=1 id=PRIVATE\n8 AUDIO_STATS sent=905\n"
                .repeat(32),
        );
        log.push_str("9 AA_CALL_KEY key=PRIVATE long=999 forwarded=999\n");
        let report = summarize(&log, false);
        assert!(report.contains("tel=1 cluster=0"));
        assert!(report.contains("key=tel long=0 forwarded=1"));
        assert!(report.contains("sent=905"));
        assert_eq!(report.matches("AA_CALL_KEY").count(), 8);
        let cp = summarize(
            "CP_CALL_SUBSCRIBE sent=1 controls=1\nCP_CALL_HOLD hold=1 sent=1 id=PRIVATE\nCP_CALL_HOLD hold=999 sent=999\nCP_CALL_HID button=3 name=PRIVATE\nCP_CALL_HID button=999\nCP_CALL_PLAY_PAUSE title=PRIVATE\nCP_CALL_HID button=2\nCP_CALL_OPEN_PHONE url=PRIVATE\nCP_AUDIO route=music",
            true,
        );
        assert!(cp.lines().any(|line| line == "CP_CALL_PLAY_PAUSE"));
        assert!(cp.lines().any(|line| line == "CP_CALL_OPEN_PHONE"));
        assert!(cp.contains("CP_CALL_SUBSCRIBE sent=1 controls=1"));
        assert!(cp.contains("CP_CALL_HOLD hold=1 sent=1"));
        assert!(cp.contains("CP_CALL_HID button=2"));
        assert!(cp.contains("CP_CALL_HID button=3"));
        for text in [report, cp] {
            assert!(!text.contains("PRIVATE") && !text.contains("999"));
        }
    }

    #[test]
    fn lighting_events_only_export_known_values() {
        let aa = summarize("5 AA_NIGHT_MODE night=0 forwarded=0 xyz=PRIVATE\n6 AA_NIGHT_MODE night=999 forwarded=PRIVATE", false);
        let cp = summarize("CP_NIGHT_MODE phase=info theme=auto mode=unknown\nCP_NIGHT_MODE phase=live theme=night mode=night\nCP_NIGHT_MODE phase=PRIVATE theme=123 mode=grid", true);
        assert!(aa.contains("5ms AA_NIGHT_MODE night=0 forwarded=0"));
        assert!(cp.contains("phase=info theme=auto mode=unknown"));
        assert!(cp.contains("phase=live theme=night mode=night"));
        assert!(!aa.contains("PRIVATE") && !aa.contains("999"));
        assert!(!cp.contains("PRIVATE") && !cp.contains("123") && !cp.contains("grid"));
    }

    #[test]
    fn visible_touch_and_earlier_motion_survive_idle_samples() {
        let mut log = String::from(
            "21 AA_TOUCH_MAP mode=visible detected=1 shift=463 x=PRIVATE\n22 AA_TOUCH action=0 target=menu valid=1 sent=1 map=visible result=ok y=PRIVATE\n2021 VIDEO_RATE ms=2000 phone=60 sent=60 acked=59 full_ms=0 raw=PRIVATE\n",
        );
        log.push_str(&"6021 VIDEO_RATE ms=4000 phone=62 sent=62 acked=62 full_ms=0\n".repeat(9));
        log.push_str("6022 VIDEO_RATE ms=0 phone=100\n");
        let report = summarize(&log, false);
        assert!(report.contains("mode=visible detected=1 shift=463"));
        assert!(report.contains("map=visible result=ok"));
        assert!(report.contains("2021ms VIDEO_RATE ms=2000 phone=60 sent=60"));
        assert_eq!(report.matches("VIDEO_RATE ").count(), 9);
        assert!(!report.contains("PRIVATE"));
    }

    #[test]
    fn tap_bursts_and_motion_preserve_input_offer_and_resume() {
        let mut log = String::from(
            "804 AA_TOUCH_DISPLAY input=800x450 canvas=1920x1080\n1952 AA_INPUT_BINDING_STATUS status=0\n",
        );
        log.push_str(&"7100 AA_TOUCH action=0 target=waiting valid=0 sent=0 map=grid result=bounds x=PRIVATE\n".repeat(54));
        log.push_str("37481 VIDEO_FOCUS projected\n37681 VIDEO_START session=2 config=0\n37780 VIDEO_FOCUS_ACK delay_ms=3\n");
        log.push_str(
            &"40000 VIDEO_RATE ms=2000 phone=60 sent=59 acked=58 full_ms=25 hidden=PRIVATE\n"
                .repeat(120),
        );
        log.push_str("42000 AA_TOUCH_MAP mode=video detected=1\n42003 AA_TOUCH action=1 target=phone valid=1 sent=1 map=video result=ok\n");
        let report = summarize(&log, false);
        assert!(report.contains("AA_TOUCH_DISPLAY input=800x450 canvas=1920x1080"));
        assert!(report.contains("VIDEO_START session=2 config=0"));
        assert!(report.contains("events=55 rejected=54 delivered=1"));
        assert!(report.contains("map=video result=ok"));
        assert!(report.contains("phone=60 sent=59 acked=58 full_ms=25"));
        assert_eq!(report.matches("VIDEO_RATE ").count(), 8);
        assert_eq!(report.matches("AA_TOUCH ").count(), 8);
        assert!(!report.contains("PRIVATE"));
    }

    #[test]
    fn noisy_phone_stays_bounded_and_only_known_fields_are_exported() {
        let mut data =
            "CP_SESSION_END recorded=true video=false view=true record_ms=310\n".repeat(93);
        data.push_str("CP_INIT\nCP_SESSION_END recorded=false video=false view=false record_ms=0\nCP_DISPLAY negotiated 1920x1080 scale=100 view=992x1080\nCP_RTSP_REJECT method=Setup status=406 url=PRIVATE\nCP_RTSP_END reason=PRIVATE\nCP_VIDEO_CONFIG size=1920xPRIVATE\nCP_BT_IDS ids=PRIVATE\nCP_SCREEN_OPEN\nCP_VIDEO_FIRST_FRAME screen_ms=425\n");
        let phone = summarize(&data, true);
        assert!(phone.contains("sessions ending before RECORD=1"));
        assert!(phone.contains("sessions ending before video=93"));
        assert_eq!(phone.lines().count(), 41);
        assert!(phone.contains("method=Setup status=406") && phone.contains("view=992x1080"));
        assert!(phone.contains("CP_VIDEO_FIRST_FRAME screen_ms=425"));
        assert!(!phone.contains("PRIVATE"));
        let aa = summarize(
            "0 SESSION_START pid=PRIVATE\n4 RX version PRIVATE\n10 SDR 0 PRIVATE\n12 TX codec_config bytes=42 PRIVATE\n420 AA_TOUCH action=0 target=waiting valid=1 sent=1 x=PRIVATE\n701 VIDEO_FOCUS projected\n705 VIDEO_FOCUS_FRAME source=phone delay_ms=4\n761 VIDEO_FOCUS_ACK delay_ms=56\n",
            false,
        );
        assert!(aa.contains("codec configurations=1"));
        assert!(aa.contains("AA_TOUCH action=0 target=waiting valid=1 sent=1"));
        assert!(aa.contains("761ms VIDEO_FOCUS_ACK delay_ms=56"));
        assert!(!aa.contains("PRIVATE"));
    }
}
