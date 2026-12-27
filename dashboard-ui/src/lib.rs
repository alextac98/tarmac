//! Tarmac projected dashboard, built with Rust and Slint.
//!
//! Runs either:
//! - headless on Raspberry Pi Zero 2 W (`run_daemon`) using Slint's zero-GPU
//!   software renderer + H.264 SPS/PPS alignment for Android Auto projection,
//! - as an interactive native preview window on macOS/Linux (`--features preview`),
//! - in a browser through `./scripts/dev preview`,
//! - or in screenshot mode (`render_screenshots`) for visual verification.

#[cfg(feature = "browser-preview")]
pub mod browser_preview;
pub mod h264_align;
pub mod qr;
pub mod state;

use std::{
    cell::RefCell,
    collections::HashMap,
    fs,
    io::{Read, Write},
    os::unix::net::{UnixDatagram, UnixStream},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use slint::{
    ComponentHandle, PhysicalPosition, PhysicalSize, Rgb8Pixel, Rgba8Pixel, SharedPixelBuffer,
    platform::{
        Platform, PlatformError, PointerEventButton, WindowAdapter, WindowEvent,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    },
};

use crate::{
    h264_align::{align_h264, extract_target_config},
    state::{DashboardController, DisplayGeometry, Paths, atomic_write},
};

slint::include_modules!();

struct HeadlessPlatform {
    window: Rc<MinimalSoftwareWindow>,
    start: Instant,
}

impl Platform for HeadlessPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.start.elapsed()
    }
}

fn load_logo_image(settings_dir: &Path) -> Option<slint::Image> {
    let bytes = fs::read(settings_dir.join("logo.png")).ok()?;
    let img = tarmac_config::decode_logo(&bytes)?;
    let rgba = img.to_rgba8();
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(rgba.width(), rgba.height());
    buf.make_mut_bytes().copy_from_slice(rgba.as_raw());
    Some(slint::Image::from_rgba8(buf))
}

fn refresh_logo(ui: &DashboardWindow, folder: &Path) {
    let logo = load_logo_image(folder);
    ui.set_has_car_logo(logo.is_some());
    ui.set_car_logo(logo.unwrap_or_default());
}

fn night_status(night: Option<bool>, dry_run: bool) -> &'static str {
    match night {
        Some(true) => "Night",
        Some(false) => "Day",
        None if dry_run => "Night (auto)",
        None => "Auto",
    }
}

fn car_settings(ctrl: &DashboardController) -> CarSettings {
    let options = ctrl.options();
    CarSettings {
        auto_start: options.auto_start,
        motion_lock: tarmac_config::motion_lock_enabled(&ctrl.paths.settings),
        pcm_music: options.pcm_music,
        pcm_calls: options.pcm_calls,
        voice_calls: tarmac_config::voice_calls_in(&ctrl.paths.settings),
        phone_play_pause: tarmac_config::phone_play_pause_in(&ctrl.paths.settings),
        sidebar: options.sidebar.as_str().into(),
        scale_percent: options.scale_percent.to_string().into(),
        resolution: options.max_resolution.to_string().into(),
        fps: options.fps.to_string().into(),
        inset_top: options.inset_top.map_or(-1, i32::from),
        inset_bottom: options.inset_bottom.map_or(-1, i32::from),
        radio_top: i32::from(ctrl.display.margin_h / 2),
        radio_bottom: i32::from(ctrl.display.margin_h.div_ceil(2)),
        canvas_height: i32::from(ctrl.display.height),
        canvas_width: i32::from(ctrl.display.width),
        view_width: i32::from(ctrl.display.video_view().1),
        left_margin: i32::from(ctrl.display.margin_w / 2),
        right_margin: i32::from(ctrl.display.margin_w.div_ceil(2)),
        touch_grid: ctrl.display.touch.map(|(w, h)| format!("{w} × {h}")).unwrap_or_default().into(),
        compatibility: options.h264_poc2,
        assisted: options.assist_buttons,
        show_app: options.return_button,
        app_name: tarmac_config::oem_name_in(&ctrl.paths.settings).into(),
        icon: tarmac_config::icon_choice(&ctrl.paths.settings).into(),
    }
}

fn touch_status(ctrl: &DashboardController) -> TouchStatus {
    let (mode, trim, testing) = ctrl.touch_mapping();
    let (calibration, saved) = ctrl.calibration_status();
    TouchStatus {
        mode, trim, testing, saved, preview: ctrl.dry_run, calibration: calibration.into(),
    }
}

fn sync_ui(ui: &DashboardWindow, ctrl: &DashboardController, waiting: bool) {
    let tel = ctrl.telemetry();
    let (inset_x, inset_y) = ctrl.display.safe_insets();
    ui.set_waiting_mode(waiting);
    ui.set_active_page(ctrl.active_page.clone().into());
    ui.set_page_title(ctrl.page_title().into());
    ui.set_resumable(ctrl.resumable());
    ui.set_pending_start(ctrl.pending_start());
    ui.set_motion_locked(ctrl.motion_locked());
    let mut car = car_settings(ctrl);
    // The --logo preview flag supplies an image without a settings file.
    if ctrl.dry_run && ui.get_has_car_logo() {
        car.icon = tarmac_config::icon_choice_with_upload(&ctrl.paths.settings, true).into();
    }
    ui.set_car(car);
    ui.set_touch_status(touch_status(ctrl));
    if let Some((step, x, y)) = ctrl.preview_target() {
        ui.set_target_x(x);
        ui.set_target_y(y);
        ui.set_calibration_step(step);
    } else {
        ui.set_calibration_step(0);
    }
    ui.set_private_drive(ctrl.private_drive());
    ui.set_remembered(ctrl.remembers_layout());
    ui.set_break_minutes(ctrl.break_minutes as i32);
    let trip = ctrl.trip_hud();
    ui.set_perf_trip_active(trip.active);
    ui.set_perf_trip_dist(trip.distance.into());
    ui.set_perf_trip_dur(trip.duration.into());
    ui.set_trip_speed(trip.speed.into());
    ui.set_reminder(trip.reminder.into());
    let (theme, lighting) = ctrl.lighting();
    ui.set_day_mode(lighting.dashboard == Some(false));
    ui.set_auto_season(lighting.auto_season);
    ui.set_season(lighting.season.into());
    ui.set_requested_mode(tarmac_config::mode_label(lighting.requested).into());
    ui.set_theme(theme.into());
    ui.set_solar_status(lighting.solar.into());
    ui.set_night_status(night_status(lighting.dashboard, ctrl.dry_run).into());
    ui.set_safe_inset_x(inset_x);
    ui.set_safe_inset_y(inset_y);

    ui.set_version_text(tel.version.into());
    ui.set_build_text(tel.build.into());
    ui.set_cpu_temp(tel.cpu_temp.into());
    ui.set_gps_status(tel.gps_status.into());
    ui.set_display_status(tel.display_status.into());
    let maintenance = ctrl.maintenance_active();
    ui.set_maintenance_active(maintenance);
    if maintenance || ctrl.active_page == "system" {
        ui.set_update_status(ctrl.update_status().into());
    }
    ui.set_notice(ctrl.notice.clone().into());

    ui.set_wifi_name(ctrl.radio_name("wifi").into());
    ui.set_bluetooth_name(ctrl.radio_name("bluetooth").into());

    ui.set_edit_target(ctrl.edit_target.clone().into());
    ui.set_preview(ctrl.dry_run);
    ui.set_station_available(ctrl.station.is_some());
    if matches!(ctrl.active_page.as_str(), "station" | "system") {
        let s = ctrl.station.as_ref();
        ui.set_station_saved(s.is_some_and(|s| s.configured));
        ui.set_station_concurrent(s.is_some_and(|s| s.concurrent));
        ui.set_station_busy(s.is_none_or(|s| s.busy()));
        ui.set_station_name(s.and_then(|s| s.saved.as_deref()).unwrap_or("Saved network").into());
        ui.set_station_testing(s.and_then(|s| s.testing.as_deref()).unwrap_or("").into());
        ui.set_station_scan_state(s.map_or("", |s| s.scan.as_str()).into());
        ui.set_station_failed(s.is_none_or(|s| s.test.ends_with("failed")));
        ui.set_station_status(s.map_or("Wi-Fi settings unavailable", |s| s.status()).into());
        let rows = s.into_iter().flat_map(|s| &s.networks).map(|ap| NetworkRow {
            ssid: ap.ssid.as_str().into(),
            bars: match ap.signal { -55.. => 4, -65.. => 3, -75.. => 2, _ => 1 },
        }).collect::<Vec<_>>();
        ui.set_nearby(slint::ModelRc::new(slint::VecModel::from(rows)));
    } else if ctrl.edit_target == "password" {
        ui.set_station_name(ctrl.station_ssid.as_str().into());
    }
    ui.set_symbols(ctrl.symbols);
    ui.set_caps_lock(ctrl.caps_lock);
    ui.set_test_on_save(ctrl.test_on_save);
    ui.set_draft_count(ctrl.draft.chars().count() as i32);
    // Encoded menu frames can outlive the display connection. Never give
    // the renderer plaintext passwords, even for a single frame.
    ui.set_draft(if ctrl.edit_target == "password" {
        "●".repeat(ctrl.draft.len())
    } else {
        ctrl.draft.clone()
    }.into());
    ui.set_shift(ctrl.shift);

    let (obd, perf) = ctrl.vehicle_hud();
    ui.set_obd_connected(obd.connected);
    ui.set_obd_simulated(obd.simulated);
    ui.set_obd_dpf_regen(obd.dpf_regen);
    ui.set_obd_status(obd.status.into());
    ui.set_obd_rpm(obd.rpm.into());
    ui.set_obd_rpm_ratio(obd.rpm_ratio);
    ui.set_obd_speed(obd.speed.into());
    ui.set_obd_gear(obd.gear.into());
    ui.set_obd_shift_hint(obd.shift_hint.into());
    ui.set_obd_power_torque(obd.power_torque.into());
    ui.set_obd_boost(obd.boost.into());
    ui.set_obd_boost_ratio(obd.boost_ratio);
    ui.set_obd_coolant(obd.coolant.into());
    ui.set_coolant_f(obd.coolant_f);
    ui.set_intake_temp(obd.intake_temp);
    ui.set_secondary_temp_f(obd.secondary_temp_f.unwrap_or_default() as f32);
    ui.set_secondary_temp(match obd.secondary_temp_f {
        Some(t) => format!("{t:.0} °F").into(),
        None => "—".into(),
    });
    ui.set_battery_v(obd.battery_v);
    ui.set_obd_fuel(obd.fuel.into());
    ui.set_obd_fuel_ratio(obd.fuel_ratio);
    ui.set_obd_battery(obd.battery.into());
    ui.set_obd_consumption(obd.consumption.into());
    ui.set_obd_rail_egr(obd.rail_egr.into());
    ui.set_obd_dtc_summary(obd.dtc_summary.into());

    ui.set_perf_fuel_type(perf.fuel_type.into());
    ui.set_perf_rpm_num(perf.rpm_num.into());
    ui.set_perf_rpm_ratio(perf.rpm_ratio);
    ui.set_perf_shift_urgent(perf.shift_urgent);
    ui.set_perf_shift_reason(perf.shift_reason.into());
    ui.set_perf_speed_num(perf.speed_num.into());
    ui.set_speed_mph(perf.speed_mph);
    ui.set_perf_power_hp(perf.power_hp.into());
    ui.set_perf_torque_lb_ft(perf.torque_lb_ft.into());
    ui.set_perf_pedal_pct(perf.pedal_pct.into());
    ui.set_perf_pedal_ratio(perf.pedal_ratio);
    ui.set_perf_coolant_state(perf.coolant_state.into());
    ui.set_perf_coolant_label(perf.coolant_label.into());
    ui.set_perf_g_lon(perf.g_lon);
    ui.set_perf_g_lat(perf.g_lat);
    ui.set_perf_g_total(perf.g_total);
    ui.set_perf_g_total_text(perf.g_total_text.into());
    ui.set_perf_g_peak_text(perf.g_peak_text.into());
    ui.set_perf_g_axes_text(perf.g_axes_text.into());
    ui.set_perf_t_0_50(perf.t_0_50.into());
    ui.set_perf_t_0_100(perf.t_0_100.into());
    ui.set_perf_t_80_120(perf.t_80_120.into());
    ui.set_perf_t_0_50_live(perf.t_0_50_live);
    ui.set_perf_t_0_100_live(perf.t_0_100_live);
    ui.set_perf_t_80_120_live(perf.t_80_120_live);
    ui.set_perf_vmax(perf.vmax.into());
    ui.set_perf_tab(ctrl.perf_tab.clone().into());
    ui.set_perf_instant_mpg(perf.instant_mpg.into());
    ui.set_perf_avg_mpg(perf.avg_mpg.into());
    ui.set_perf_range_miles(perf.range_miles.into());
    ui.set_perf_eco_score(perf.eco_score.into());
    ui.set_perf_dpf_soot(perf.dpf_soot.into());
    ui.set_perf_dpf_temp(perf.dpf_temp.into());
    ui.set_perf_rail_psi(perf.rail_psi.into());
    ui.set_perf_egr_pct(perf.egr_pct.into());
    ui.set_perf_lambda_val(perf.lambda_val.into());
    ui.set_perf_oil_temp(perf.oil_temp.into());
    ui.set_perf_dtc_count(perf.dtc_count);
    ui.set_perf_dtc_list(perf.dtc_list.into());
    ui.set_dtc_clear_armed(ctrl.dtc_clear_armed);
    ui.set_diag_feedback(ctrl.diag_feedback.clone().into());
    let (clock, period, date) = ctrl.clock();
    ui.set_clock_time(clock.into());
    ui.set_clock_period(period.into());
    ui.set_calendar_date(date.into());

    let flash = ctrl.active_alert_flash();
    ui.set_alert_flash_active(flash.active);
    ui.set_alert_flash_severity(flash.severity.into());
    ui.set_alert_flash_title(flash.title.into());
    ui.set_alert_flash_subtitle(flash.subtitle.into());
}

// Pi OS runs loopback-only settings. Tarmac OS also installs the HTTPS
// supervisor, including on older images without mDNS.
fn settings_host(supervisor: bool, mdns: bool) -> &'static str {
    match (supervisor, mdns) {
        (false, _) => "",
        (true, false) => "172.31.0.2",
        (true, true) => "tarmac.local",
    }
}

fn refresh_qr_codes(ui: &DashboardWindow, ctrl: &DashboardController) {
    // Never read live hotspot credentials in desktop previews or PNGs.
    let wifi_payload = if ctrl.dry_run {
        Some("Tarmac Wi-Fi preview".to_string())
    } else {
        ctrl.wifi_qr_payload()
    };
    ui.set_has_qr_wifi(false);
    if let Some(m) = wifi_payload.as_deref().and_then(qr::QrMatrix::encode) {
        ui.set_qr_wifi_image(m.to_slint_image(4));
        ui.set_has_qr_wifi(true);
    }
    ui.set_has_qr_web(false);
    // App-only upgrades can run on an OS without dashboard pairing.
    ui.set_can_manage_trust(ctrl.dry_run || ctrl.paths.supervisor.join("trust.sock").exists());
    let host = ui.get_web_url();
    if !host.is_empty() && let Some(m) = qr::QrMatrix::encode(&format!("https://{host}{}", ctrl.phone_section())) {
        ui.set_qr_web_image(m.to_slint_image(5));
        ui.set_has_qr_web(true);
    }
}

// The local supervisor alone can mint a one-use QR code. Never touch a
// device's trust socket in previews, even if run on the Pi.
fn trust_request(ctrl: &mut DashboardController, command: u8) -> Option<String> {
    if ctrl.dry_run {
        return Some(match command {
            b'P' => "00000000000000000000000000000000",
            b'S' => "pending",
            _ => "ok",
        }.into());
    }
    let mut socket = UnixStream::connect(ctrl.paths.supervisor.join("trust.sock")).ok()?;
    let timeout = Some(Duration::from_millis(750));
    socket.set_write_timeout(timeout).ok()?;
    socket.set_read_timeout(timeout).ok()?;
    socket.write_all(&[command]).ok()?;
    if command == b'P' {
        // Hold the original connection until we leave the pairing screen.
        // Closing it revokes the code even if a status request fails.
        let mut code = [0; 32];
        socket.read_exact(&mut code).ok()?;
        ctrl.pairing_socket = Some(socket);
        return String::from_utf8(code.to_vec()).ok();
    }
    let mut reply = String::new();
    socket.take(64).read_to_string(&mut reply).ok()?;
    Some(reply)
}

fn show_pairing_code(ui: &DashboardWindow, ctrl: &mut DashboardController) {
    let code = trust_request(ctrl, b'P')
        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    let host = ui.get_web_url();
    let host = if ctrl.dry_run { "preview.invalid" } else { host.as_str() };
    if let Some(qr) = code.and_then(|code| qr::QrMatrix::encode(&format!("https://{host}/pair#{code}"))) {
        ui.set_qr_trust_image(qr.to_slint_image(6));
        ui.set_has_qr_trust(true);
    } else {
        cancel_pairing(ui, ctrl);
        ui.set_trust_notice("Pairing unavailable. Use the owner code on your phone.".into());
    }
}

fn cancel_pairing(ui: &DashboardWindow, ctrl: &mut DashboardController) {
    ctrl.pairing_socket = None;
    ui.set_has_qr_trust(false);
}

fn wire_callbacks(
    ui: &DashboardWindow,
    ctrl: Rc<RefCell<DashboardController>>,
    dirty: Rc<RefCell<bool>>,
) {
    let ui_weak = ui.as_weak();
    let refresh = move |c: &DashboardController, waiting: bool| {
        if let Some(u) = ui_weak.upgrade() {
            sync_ui(&u, c, waiting);
        }
    };

    // Mutations are followed by one state sync and one menu encode.
    let change = {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        move |edit: &dyn Fn(&mut DashboardController)| {
            let mut c = ctrl.borrow_mut();
            edit(&mut c);
            refresh(&c, false);
            *dirty.borrow_mut() = true;
        }
    };
    {
        let change = change.clone();
        ui.on_set_music(move |pcm| change(&|c| c.set_option("pcm_music", if pcm { "true" } else { "false" })));
    }
    {
        let change = change.clone();
        ui.on_stay(move || change(&|c| {
            c.cancel_pending_auto_start();
            c.notice = "Auto-start skipped for this drive".into();
        }));
    }
    {
        let change = change.clone();
        ui.on_wait_help(move || change(&|c| {
            c.shell_action(8);
            c.navigate("home");
            if !c.motion_locked() { c.navigate("connection"); }
        }));
    }
    {
        let change = change.clone();
        ui.on_set_break(move |mins| change(&|c| c.set_break(mins as u32)));
    }
    {
        let change = change.clone();
        ui.on_remember(move |on| change(&|c| c.remember_layout(on)));
    }
    {
        let change = change.clone();
        ui.on_set_private(move |enabled| change(&|c| c.set_private_drive(enabled)));
    }

    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        let network_ui = ui.as_weak();
        ui.on_navigate(move |page| {
            let mut c = ctrl.borrow_mut();
            let opens_section = c.opens_section(page.as_str());
            c.navigate(page.as_str());
            c.restrict_setup();
            if let Some(ui) = network_ui.upgrade() {
                // Preserve the scrolled section on Back from a task or keyboard.
                if opens_section {
                    ui.set_settings_y(0.);
                }
                if page == "station" {
                    ui.set_station_y(0.);
                }
                cancel_pairing(&ui, &mut c);
                ui.set_trust_notice("".into());
                ui.set_phones_forgotten(false);
                match c.active_page.as_str() {
                    "network" | "join" | "web" => refresh_qr_codes(&ui, &c),
                    "trust" => show_pairing_code(&ui, &mut c),
                    _ => {}
                }
            }
            refresh(&c, false);
            *dirty.borrow_mut() = true;
        });
    }
    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let network_ui = ui.as_weak();
        ui.on_forget_phones(move || {
            if let Some(ui) = network_ui.upgrade() {
                let forgotten = trust_request(&mut ctrl.borrow_mut(), b'F').as_deref() == Some("ok");
                ui.set_phones_forgotten(forgotten);
                ui.set_trust_notice(if forgotten {
                    "All trusted phones forgotten."
                } else {
                    "Could not forget phones. Check the device and try again."
                }.into());
                *dirty.borrow_mut() = true;
            }
        });
    }
    // Recheck at release as well as when drawing the tabs. A new
    // speed sample or disconnect can arrive while a finger is down.
    let vehicle_action = {
        let change = change.clone();
        move |action: &dyn Fn(&mut DashboardController)| change(&|c| {
            c.leave_disconnected_obd();
            if c.active_page == "perf" && !c.motion_locked() {
                action(c);
            } else {
                c.restrict_setup();
            }
        })
    };
    {
        let action = vehicle_action.clone();
        ui.on_reset_perf(move || action(&|c| c.reset_perf()));
    }
    {
        let action = vehicle_action.clone();
        ui.on_toggle_fuel_type(move || action(&|c| c.toggle_fuel_type()));
    }
    {
        let action = vehicle_action.clone();
        ui.on_set_perf_tab(move |tab| action(&|c| {
            c.perf_tab = tab.to_string();
            c.dtc_clear_armed = false;
            c.diag_feedback.clear();
        }));
    }
    {
        let action = vehicle_action.clone();
        ui.on_diag_read_dtcs(move || action(&|c| {
            if !c.diagnostics_available() { return; }
            c.dtc_clear_armed = false;
            c.request_obd_post("/api/obd/dtc/read", "Requested ECU trouble codes…");
        }));
    }
    {
        let action = vehicle_action.clone();
        ui.on_diag_clear_dtcs(move || action(&|c| {
            if !c.diagnostics_available() { return; }
            if !c.dtc_clear_armed {
                c.dtc_clear_armed = true;
                c.diag_feedback = "Tap again to clear trouble codes (Mode 04).".into();
            } else {
                c.dtc_clear_armed = false;
                c.request_obd_post("/api/obd/dtc/clear", "Sent request to clear trouble codes (Mode 04).");
            }
        }));
    }
    {
        let change = change.clone();
        ui.on_dismiss_alert(move || change(&|c| c.dismiss_alert_flash()));
    }
    ui.on_test_alert_flash(move || vehicle_action(&|c| c.trigger_test_flash()));
    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        ui.on_start_carplay(move || {
            let mut c = ctrl.borrow_mut();
            c.start_carplay(false);
            let show_wait = c.dry_run;
            refresh(&c, show_wait);
            *dirty.borrow_mut() = true;
        });
    }
    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        ui.on_restart_carplay(move || {
            let mut c = ctrl.borrow_mut();
            c.start_carplay(true);
            refresh(&c, c.dry_run && !c.maintenance_active());
            *dirty.borrow_mut() = true;
        });
    }
    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        ui.on_wait_back(move || {
            let mut c = ctrl.borrow_mut();
            c.cancel_pending_auto_start();
            c.navigate("home");
            c.shell_action(8);
            refresh(&c, false);
            *dirty.borrow_mut() = true;
        });
    }
    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        ui.on_toggle_auto_start(move || {
            let mut c = ctrl.borrow_mut();
            let next = if c.auto_start_enabled() {
                "false"
            } else {
                "true"
            };
            c.set_option("auto_start", next);
            refresh(&c, false);
            *dirty.borrow_mut() = true;
        });
    }
    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        ui.on_set_sidebar(move |val| {
            let mut c = ctrl.borrow_mut();
            c.set_option("sidebar", val.as_str());
            refresh(&c, false);
            *dirty.borrow_mut() = true;
        });
    }
    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        ui.on_set_theme(move |val| {
            let mut c = ctrl.borrow_mut();
            c.set_option("theme", val.as_str());
            refresh(&c, false);
            *dirty.borrow_mut() = true;
        });
    }
    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        ui.on_set_dashboard_solar(move |enabled| {
            let mut c = ctrl.borrow_mut();
            c.set_dashboard_solar(enabled);
            refresh(&c, false);
            *dirty.borrow_mut() = true;
        });
    }
    {
        let change = change.clone();
        ui.on_set_dashboard_season(move |season| change(&|c| c.set_dashboard_season(season.as_str())));
    }
    {
        let change = change.clone();
        ui.on_save_option(move |key, val| change(&|c| c.set_option(key.as_str(), val.as_str())));
    }
    {
        let change = change.clone();
        ui.on_choose_icon(move |icon| change(&|c| c.choose_icon(icon.as_str())));
    }
    {
        let change = change.clone();
        ui.on_recover(move |action| change(&|c| c.recover(action.as_str())));
    }
    {
        let change = change.clone();
        ui.on_test_mapping(move |mode, trim| change(&|c| c.test_mapping(mode, trim)));
    }
    {
        let change = change.clone();
        ui.on_forget_station(move || change(&|c| c.forget_station()));
    }
    {
        let change = change.clone();
        ui.on_station_scan(move || change(&|c| c.station_action(b'A')));
    }
    {
        let change = change.clone();
        ui.on_station_test(move || change(&|c| c.station_action(b'T')));
    }
    {
        let change = change.clone();
        ui.on_station_select(move |name| change(&|c| c.select_station(name.as_str())));
    }
    {
        let change = change.clone();
        ui.on_key_symbols(move || change(&|c| c.symbols = !c.symbols));
    }
    {
        let change = change.clone();
        ui.on_preview_tap(move |hit| change(&|c| c.preview_tap(hit)));
    }
    {
        let change = change.clone();
        let weak = ui.as_weak();
        ui.on_reset_settings(move || change(&|c| {
            c.reset_settings();
            if !c.paths.settings.join("logo.png").is_file()
                && let Some(ui) = weak.upgrade()
            {
                ui.set_has_car_logo(false);
                ui.set_car_logo(slint::Image::default());
            }
        }));
    }
    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        ui.on_set_scale(move |val| {
            let mut c = ctrl.borrow_mut();
            c.set_option("scale_percent", val.as_str());
            refresh(&c, false);
            *dirty.borrow_mut() = true;
        });
    }
    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        ui.on_open_editor(move |kind| {
            let mut c = ctrl.borrow_mut();
            c.open_editor(kind.as_str());
            refresh(&c, false);
            *dirty.borrow_mut() = true;
        });
    }
    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        ui.on_key_press(move |ch| {
            let mut c = ctrl.borrow_mut();
            c.notice.clear();
            let limit = if c.edit_target == "password" { 63 } else { 32 };
            if c.draft.chars().count() < limit {
                c.draft.push_str(ch.as_str());
                c.shift = c.caps_lock;
                c.last_shift = None;
            }
            refresh(&c, false);
            *dirty.borrow_mut() = true;
        });
    }
    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        ui.on_key_shift(move || {
            let mut c = ctrl.borrow_mut();
            c.caps_lock = c.shift && c.last_shift.is_some_and(|t| t.elapsed() < Duration::from_millis(500));
            c.shift = c.caps_lock || !c.shift;
            c.last_shift = (c.shift && !c.caps_lock).then(Instant::now);
            refresh(&c, false);
            *dirty.borrow_mut() = true;
        });
    }
    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        ui.on_key_erase(move || {
            let mut c = ctrl.borrow_mut();
            c.draft.pop();
            c.notice.clear();
            refresh(&c, false);
            *dirty.borrow_mut() = true;
        });
    }
    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        ui.on_key_clear(move || {
            let mut c = ctrl.borrow_mut();
            c.draft.clear();
            c.notice.clear();
            refresh(&c, false);
            *dirty.borrow_mut() = true;
        });
    }
    {
        let ctrl = ctrl.clone();
        let dirty = dirty.clone();
        let refresh = refresh.clone();
        ui.on_key_save(move || {
            let mut c = ctrl.borrow_mut();
            c.save_editor();
            refresh(&c, false);
            *dirty.borrow_mut() = true;
        });
    }
}

fn scroll_y(ui: &DashboardWindow) -> f32 {
    if ui.get_active_page() == "station" { ui.get_station_y() } else { ui.get_settings_y() }
}

fn dispatch_touch(
    ui: &DashboardWindow,
    window: &MinimalSoftwareWindow,
    pixels: &mut [Rgb8Pixel],
    report: [u8; 5],
) {
    let [raw, x_lo, x_hi, y_lo, y_hi] = report;
    let x = u16::from_le_bytes([x_lo, x_hi]);
    let y = u16::from_le_bytes([y_lo, y_hi]);
    let size = window.size();
    if u32::from(x) >= size.width || u32::from(y) >= size.height {
        return;
    }
    // The AA bridge has mapped the touch to full-frame pixels. Slint
    // already places the controls inside the insets.
    let position = PhysicalPosition::new(x.into(), y.into()).to_logical(window.scale_factor());
    let button = PointerEventButton::Left;
    let event = match raw & 0x7f {
        0 => WindowEvent::PointerPressed { position, button },
        1 => WindowEvent::PointerReleased { position, button },
        2 => WindowEvent::PointerMoved { position },
        _ => return,
    };
    let waiting = raw & 0x80 != 0;
    if waiting != ui.get_waiting_mode() {
        // Keep the same TouchArea alive between press and release.
        ui.set_waiting_mode(waiting);
        window.request_redraw();
        window.draw_if_needed(|r| {
            r.render(pixels, size.width as usize);
        });
    }
    window.dispatch_event(event);
}

fn render_rgb24(
    window: &MinimalSoftwareWindow,
    display: DisplayGeometry,
    buf: &mut Vec<Rgb8Pixel>,
) -> Vec<u8> {
    let (width, height) = display.canvas();
    // MinimalSoftwareWindow converts physical size to logical size immediately
    // using its *current* scale. Reversing these events scales the frame twice.
    window.dispatch_event(WindowEvent::ScaleFactorChanged {
        scale_factor: display.scale(),
    });
    window.set_size(PhysicalSize::new(width, height));
    slint::platform::update_timers_and_animations();
    buf.resize((width * height) as usize, Rgb8Pixel::new(0, 0, 0));
    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.render(buf, width as usize);
    });

    let mut rgb = Vec::with_capacity((width * height * 3) as usize);
    for p in buf.iter() {
        rgb.push(p.r);
        rgb.push(p.g);
        rgb.push(p.b);
    }
    rgb
}

fn has_idr_nal(data: &[u8]) -> bool {
    let mut i = 0usize;
    while i + 3 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 {
            if data[i + 2] == 1 {
                if (data[i + 3] & 0x1f) == 5 {
                    return true;
                }
                i += 3;
                continue;
            }
            if i + 4 < data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                if (data[i + 4] & 0x1f) == 5 {
                    return true;
                }
                i += 4;
                continue;
            }
        }
        i += 1;
    }
    false
}

/// Long-lived zero-latency `ffmpeg` libx264 worker that encodes 800x480 RGB24
/// frames in ~25-35 ms on Raspberry Pi Zero 2 W (vs ~450 ms per fork/exec).
struct PersistentH264Encoder {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: mpsc::Receiver<Vec<u8>>,
    width: u32,
    height: u32,
    chroma: i32,
}

impl PersistentH264Encoder {
    fn spawn(width: u32, height: u32, chroma: i32) -> Result<Self, String> {
        let mut child = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pixel_format",
                "rgb24",
                "-video_size",
                &format!("{width}x{height}"),
                "-framerate",
                "30",
                "-i",
                "pipe:0",
                "-an",
                "-pix_fmt",
                "yuv420p",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
                "-crf",
                "22",
                "-profile:v",
                "high",
                "-threads",
                "1",
                "-x264-params",
                &format!(
                    "keyint=1:bframes=0:rc-lookahead=0:sync-lookahead=0:cabac=1:8x8dct=1:chroma-qp-offset={chroma}:deblock=0,0:repeat-headers=1:slices=1"
                ),
                "-flush_packets",
                "1",
                "-f",
                "h264",
                "pipe:1",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("spawn persistent ffmpeg: {e}"))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "persistent ffmpeg missing stdin".to_string())?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "persistent ffmpeg missing stdout".to_string())?;

        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        std::thread::Builder::new()
            .name("h264-rx".into())
            .spawn(move || {
                let mut buf = vec![0u8; 32 * 1024];
                loop {
                    match stdout.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if tx.send(buf[..n].to_vec()).is_err() {
                                break;
                            }
                        }
                    }
                }
            })
            .map_err(|e| format!("spawn h264 reader thread: {e}"))?;

        Ok(Self {
            child,
            stdin: Some(stdin),
            rx,
            width,
            height,
            chroma,
        })
    }

    fn matches(&self, width: u32, height: u32, chroma: i32) -> bool {
        self.width == width && self.height == height && self.chroma == chroma
    }

    fn encode_raw(&mut self, rgb24: &[u8]) -> Result<Vec<u8>, String> {
        // Drop any unexpected stale bytes before pushing the next frame.
        while self.rx.try_recv().is_ok() {}

        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| "persistent ffmpeg stdin closed".to_string())?;
        stdin
            .write_all(rgb24)
            .map_err(|e| format!("persistent ffmpeg write: {e}"))?;
        stdin
            .flush()
            .map_err(|e| format!("persistent ffmpeg flush: {e}"))?;

        let mut raw = Vec::with_capacity(64 * 1024);
        let deadline = Instant::now() + Duration::from_millis(1500);
        let mut saw_idr = false;
        while Instant::now() < deadline {
            let wait = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(wait) {
                Ok(chunk) => {
                    raw.extend_from_slice(&chunk);
                    if has_idr_nal(&raw) {
                        saw_idr = true;
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err("persistent ffmpeg timeout waiting for IDR".into());
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("persistent ffmpeg stdout closed".into());
                }
            }
        }
        if !saw_idr {
            return Err("persistent ffmpeg produced no IDR".into());
        }

        // Drain any remaining pipe chunks belonging to the same IDR access unit.
        let drain_deadline = Instant::now() + Duration::from_millis(90);
        while Instant::now() < drain_deadline {
            match self.rx.recv_timeout(Duration::from_millis(10)) {
                Ok(chunk) => raw.extend_from_slice(&chunk),
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(raw)
    }
}

impl Drop for PersistentH264Encoder {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn encode_h264_oneshot(
    rgb24: &[u8],
    width: u32,
    height: u32,
    chroma: i32,
    target_cfg: &[u8],
) -> Result<Vec<u8>, String> {
    let mut child = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgb24",
            "-video_size",
            &format!("{width}x{height}"),
            "-framerate",
            "30",
            "-i",
            "pipe:0",
            "-frames:v",
            "1",
            "-an",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "21",
            "-profile:v",
            "high",
            "-threads",
            "1",
            "-x264-params",
            &format!(
                "keyint=1:bframes=0:cabac=1:8x8dct=1:chroma-qp-offset={chroma}:deblock=0,0:slices=1"
            ),
            "-f",
            "h264",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn ffmpeg: {e}"))?;

    let stdin = child.stdin.take();
    let input_bytes = rgb24.to_vec();
    let writer = std::thread::spawn(move || -> Result<(), String> {
        if let Some(mut stdin) = stdin {
            stdin
                .write_all(&input_bytes)
                .map_err(|e| format!("ffmpeg stdin: {e}"))?;
        }
        Ok(())
    });

    let mut raw_h264 = Vec::with_capacity(64 * 1024);
    if let Some(mut stdout) = child.stdout.take() {
        stdout
            .read_to_end(&mut raw_h264)
            .map_err(|e| format!("ffmpeg stdout: {e}"))?;
    }

    writer
        .join()
        .map_err(|_| "ffmpeg stdin thread panicked".to_string())??;

    let status = child.wait().map_err(|e| format!("ffmpeg wait: {e}"))?;
    if !status.success() {
        let mut err_msg = String::new();
        if let Some(mut stderr) = child.stderr.take() {
            let _ = stderr.read_to_string(&mut err_msg);
        }
        return Err(format!("ffmpeg exited {status}: {err_msg}"));
    }

    align_h264(&raw_h264, target_cfg).map_err(|e| format!("h264 align: {e}"))
}

fn encode_h264_aligned(
    rgb24: &[u8],
    width: u32,
    height: u32,
    reference_h264: &Path,
    cache: &mut HashMap<(u32, u32), (Vec<u8>, i32)>,
    encoder: &mut Option<PersistentH264Encoder>,
) -> Result<Vec<u8>, String> {
    let (target_cfg, chroma) = if let Some(entry) = cache.get(&(width, height)) {
        (entry.0.clone(), entry.1)
    } else {
        let ref_bytes = fs::read(reference_h264)
            .map_err(|e| format!("read {}: {e}", reference_h264.display()))?;
        let parsed = extract_target_config(&ref_bytes).map_err(|e| e.to_string())?;
        cache.insert((width, height), parsed.clone());
        parsed
    };

    if !encoder
        .as_ref()
        .is_some_and(|enc| enc.matches(width, height, chroma))
    {
        *encoder = PersistentH264Encoder::spawn(width, height, chroma).ok();
    }

    if let Some(enc) = encoder.as_mut() {
        match enc
            .encode_raw(rgb24)
            .and_then(|raw| align_h264(&raw, &target_cfg).map_err(|e| format!("h264 align: {e}")))
        {
            Ok(aligned) => return Ok(aligned),
            Err(err) => {
                eprintln!("DASHBOARD_PERSIST_ENC_FALLBACK {err}");
                *encoder = None;
            }
        }
    }

    encode_h264_oneshot(rgb24, width, height, chroma, &target_cfg)
}

fn init_headless_window() -> Result<Rc<MinimalSoftwareWindow>, String> {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    let platform = HeadlessPlatform {
        window: window.clone(),
        start: Instant::now(),
    };
    slint::platform::set_platform(Box::new(platform))
        .map_err(|e| format!("set_platform: {e}"))?;
    Ok(window)
}

/// Run headless Tarmac projected dashboard daemon on Raspberry Pi.
pub fn run_daemon(paths: Paths) -> Result<(), String> {
    serve_dashboard(DashboardController::new(paths, false))
}

fn serve_dashboard(controller: DashboardController) -> Result<(), String> {
    let window = init_headless_window()?;
    let paths = controller.paths.clone();
    fs::create_dir_all(&paths.runtime).map_err(|e| format!("mkdir runtime: {e}"))?;

    let ctrl = Rc::new(RefCell::new(controller));
    let dirty = Rc::new(RefCell::new(true));

    let ui = DashboardWindow::new().map_err(|e| format!("DashboardWindow::new: {e}"))?;
    let host = settings_host(
        Path::new("/usr/sbin/tarmac-supervisor").is_file(),
        std::env::var("TARMAC_MDNS").as_deref() == Ok("1"),
    );
    ui.set_web_url(host.into());
    refresh_logo(&ui, &paths.settings);
    wire_callbacks(&ui, ctrl.clone(), dirty.clone());
    refresh_qr_codes(&ui, &ctrl.borrow());
    sync_ui(&ui, &ctrl.borrow(), false);

    let endpoint = paths.runtime.join("input.sock");
    let _ = fs::remove_file(&endpoint);
    let server = UnixDatagram::bind(&endpoint)
        .map_err(|e| format!("bind {}: {e}", endpoint.display()))?;
    server
        .set_read_timeout(Some(Duration::from_millis(20)))
        .map_err(|e| format!("set_read_timeout: {e}"))?;

    let mut pixel_buf = Vec::new();
    let mut cfg_cache: HashMap<(u32, u32), (Vec<u8>, i32)> = HashMap::new();
    let mut encoder: Option<PersistentH264Encoder> = None;
    let mut last_telemetry_refresh = Instant::now();
    let mut last_update_refresh = Instant::now();
    let mut last_obd_publish = Instant::now();
    let streaming = paths.bridge.join("video.sock.streaming");
    let mut last_obd_mtime = fs::metadata(paths.bridge.join("obd.json"))
        .and_then(|m| m.modified())
        .ok();
    let mut last_logo_mtime = fs::metadata(paths.settings.join("logo.png"))
        .and_then(|m| m.modified())
        .ok();

    let publish = |ui: &DashboardWindow,
                   window: &MinimalSoftwareWindow,
                   ctrl: &mut DashboardController,
                   pixel_buf: &mut Vec<Rgb8Pixel>,
                   cfg_cache: &mut HashMap<(u32, u32), (Vec<u8>, i32)>,
                   encoder: &mut Option<PersistentH264Encoder>| {
        ctrl.leave_disconnected_obd();
        ctrl.update_break();
        ctrl.restrict_setup();
        ctrl.display = ctrl.negotiated_display();
        let (w, h) = ctrl.display.canvas();
        let ref_h264 = ctrl.paths.assets.join(format!("attente-{w}x{h}.h264"));

        // 1. Render & publish active menu screen
        sync_ui(ui, ctrl, false);
        let rgb = render_rgb24(window, ctrl.display, pixel_buf);
        match encode_h264_aligned(&rgb, w, h, &ref_h264, cfg_cache, encoder) {
            Ok(h264) => {
                let target = ctrl.paths.runtime.join(format!("dashboard-{w}x{h}.h264"));
                if let Err(e) = atomic_write(&target, &h264, false) {
                    eprintln!("DASHBOARD_WRITE_ERR {}: {e}", target.display());
                }
            }
            Err(e) => eprintln!("DASHBOARD_ENCODE_ERR {e}"),
        }

        // Use the same appearance snapshot for both pictures, even if the
        // radio changes mode while the first frame is encoding.
        let wait_key = (ctrl.display, ui.get_bluetooth_name().to_string(), ui.get_day_mode(), ui.get_season().to_string());
        let wait_path = ctrl.paths.runtime.join(format!("dashboard-wait-{w}x{h}.h264"));
        if ctrl.waiting_key.as_ref() != Some(&wait_key) || !wait_path.is_file() {
            ui.set_waiting_mode(true);
            let wait_rgb = render_rgb24(window, ctrl.display, pixel_buf);
            match encode_h264_aligned(&wait_rgb, w, h, &ref_h264, cfg_cache, encoder) {
                Ok(h264) => {
                    if let Err(e) = atomic_write(&wait_path, &h264, false) {
                        eprintln!("DASHBOARD_WAIT_WRITE_ERR {}: {e}", wait_path.display());
                    } else {
                        ctrl.waiting_key = Some(wait_key);
                    }
                }
                Err(e) => eprintln!("DASHBOARD_WAIT_ENCODE_ERR {e}"),
            }
            // Restore menu state in Slint tree so touch coordinates always match menu layout
            ui.set_waiting_mode(false);
            let _ = render_rgb24(window, ctrl.display, pixel_buf);
        }
    };

    publish(
        &ui,
        &window,
        &mut ctrl.borrow_mut(),
        &mut pixel_buf,
        &mut cfg_cache,
        &mut encoder,
    );
    *dirty.borrow_mut() = false;

    let mut last_scroll = (Instant::now(), scroll_y(&ui));
    let mut rx = [0u8; 32];
    loop {
        if let Ok(n) = server.recv(&mut rx) {
            if let [0xc0, step @ 1..=3, wl, wh, hl, hh, xl, xh, yl, yh] = rx[..n] {
                // Render only on request. A request never changes the menu or
                // waiting frames and contains the target, not the user's tap.
                let display = ctrl.borrow().negotiated_display();
                let (w, h) = display.canvas();
                let x = u16::from_le_bytes([xl, xh]);
                let y = u16::from_le_bytes([yl, yh]);
                if display.width == u16::from_le_bytes([wl, wh])
                    && display.height == u16::from_le_bytes([hl, hh])
                    && x < display.width && y < display.height
                {
                    ui.set_target_x(f32::from(x) / display.scale());
                    ui.set_target_y(f32::from(y) / display.scale());
                    ui.set_calibration_step(step.into());
                    let rgb = render_rgb24(&window, display, &mut pixel_buf);
                    ui.set_calibration_step(0);
                    let reference = paths.assets.join(format!("attente-{w}x{h}.h264"));
                    let dest = paths.runtime.join(format!("calibration-{step}-{w}x{h}.h264"));
                    let result = encode_h264_aligned(
                        &rgb, w, h, &reference, &mut cfg_cache, &mut encoder,
                    ).and_then(|bytes| atomic_write(&dest, &bytes, false).map_err(|e| e.to_string()));
                    if let Err(err) = result {
                        eprintln!("CALIBRATION_RENDER_FAILED {err}");
                    }
                }
            } else if let Ok(report) = rx[..n].try_into() {
                if ctrl.borrow_mut().restrict_setup() {
                    *dirty.borrow_mut() = true;
                } else {
                    dispatch_touch(&ui, &window, &mut pixel_buf, report);
                }
            }
        }

        // Advance Flickable's drag recognition and inertia even when no new
        // reports arrive. Coalesce movement without delaying button actions.
        let mut need_publish = *dirty.borrow();
        if ui.get_in_settings() || ui.get_active_page() == "station" {
            slint::platform::update_timers_and_animations();
            need_publish |= last_scroll.0.elapsed() >= Duration::from_millis(60)
                && scroll_y(&ui) != last_scroll.1;
        }
        {
            let mut c = ctrl.borrow_mut();
            if c.check_carplay_job() {
                need_publish = true;
            }
            if c.maybe_auto_start() || c.pending_start() != ui.get_pending_start() {
                need_publish = true;
            }
            if c.active_page != "trust" && ui.get_has_qr_trust() {
                cancel_pairing(&ui, &mut c);
                need_publish = true;
            }
            if c.display != c.negotiated_display() {
                need_publish = true;
            }
        }

        // Vehicle gauges use live samples. Home only needs visible changes.
        let page_now = ctrl.borrow().active_page.clone();
        if page_now == "perf" && last_obd_publish.elapsed() >= Duration::from_millis(60)
            && !streaming.exists()
        {
            let mtime = fs::metadata(paths.bridge.join("obd.json"))
                .and_then(|m| m.modified()).ok();
            if mtime != last_obd_mtime {
                last_obd_mtime = mtime;
                last_obd_publish = Instant::now();
                need_publish = true;
            }
        } else if matches!(page_now.as_str(), "home" | "trip")
            && last_obd_publish.elapsed() >= Duration::from_secs(1)
        {
            last_obd_publish = Instant::now();
            let mut c = ctrl.borrow_mut();
            c.update_break();
            if !streaming.exists() {
                let trip = c.trip_hud();
                need_publish |= trip.active != ui.get_perf_trip_active()
                    || trip.distance != ui.get_perf_trip_dist().as_str()
                    || trip.duration != ui.get_perf_trip_dur().as_str()
                    || (page_now == "trip" && trip.speed != ui.get_trip_speed().as_str())
                    || trip.reminder != ui.get_reminder().as_str();
            }
        }

        // Track performance and alerts independently of screen redraws.
        let alert_ctrl_ev = {
            let (_, ev) = ctrl.borrow().poll_vehicle();
            ev
        };
        if let Some(ev) = alert_ctrl_ev {
            // Render the alert card (or clean restored screen) BEFORE signalling aa-phone!
            publish(
                &ui,
                &window,
                &mut ctrl.borrow_mut(),
                &mut pixel_buf,
                &mut cfg_cache,
                &mut encoder,
            );
            *dirty.borrow_mut() = false;
            need_publish = false;
            ctrl.borrow_mut().shell_action(ev);
        }

        // Status changes must be visible while the phone loses the hotspot.
        // Re-encode only if the visible message or maintenance state changed.
        if last_update_refresh.elapsed() >= Duration::from_secs(1) {
            last_update_refresh = Instant::now();
            let mut c = ctrl.borrow_mut();
            if ui.get_has_qr_trust() {
                let status = trust_request(&mut c, b'S');
                if status.as_deref() != Some("pending") {
                    cancel_pairing(&ui, &mut c);
                    ui.set_trust_notice(match status.as_deref() {
                        Some("paired") => "Phone trusted. You can open logs and updates.",
                        Some("expired") => "Code expired. Request a new code to try again.",
                        _ => "Pairing unavailable. Use the owner code on your phone.",
                    }.into());
                    need_publish = true;
                }
            }
            let cur_logo_mtime = fs::metadata(paths.settings.join("logo.png"))
                .and_then(|m| m.modified()).ok();
            if cur_logo_mtime != last_logo_mtime {
                last_logo_mtime = cur_logo_mtime;
                refresh_logo(&ui, &paths.settings);
                need_publish = true;
            }
            let active = c.maintenance_active();
            let (theme, lighting) = c.lighting();
            if c.restrict_setup()
                || c.refresh_station()
                || c.remembers_layout() != ui.get_remembered()
                || c.private_drive() != ui.get_private_drive()
                || c.break_minutes as i32 != ui.get_break_minutes()
                || c.radio_name("wifi") != ui.get_wifi_name().as_str()
                || c.radio_name("bluetooth") != ui.get_bluetooth_name().as_str()
                || (c.active_page == "home" && c.clock().0 != ui.get_clock_time().as_str())
                || c.resumable() != ui.get_resumable()
                || c.motion_locked() != ui.get_motion_locked()
                || c.obd_connected() != ui.get_obd_connected()
                || (c.active_page == "trip" && c.gps_available() != (ui.get_gps_status() == "Vehicle fix"))
                || car_settings(&c) != ui.get_car()
                || touch_status(&c) != ui.get_touch_status()
                || tarmac_config::mode_label(lighting.requested) != ui.get_requested_mode().as_str()
                || theme != ui.get_theme().as_str()
                || lighting.solar != ui.get_solar_status().as_str()
                || lighting.auto_season != ui.get_auto_season()
                || lighting.season != ui.get_season().as_str()
                || night_status(lighting.dashboard, c.dry_run) != ui.get_night_status().as_str()
                || active != ui.get_maintenance_active()
                || ((active || c.active_page == "system")
                    && c.update_status() != ui.get_update_status().as_str())
            {
                need_publish = true;
            }
        }

        if last_telemetry_refresh.elapsed() >= Duration::from_secs(15) && !streaming.exists() {
            last_telemetry_refresh = Instant::now();
            need_publish |= ctrl.borrow().active_page == "system";
        }

        if need_publish {
            publish(
                &ui,
                &window,
                &mut ctrl.borrow_mut(),
                &mut pixel_buf,
                &mut cfg_cache,
                &mut encoder,
            );
            last_scroll = (Instant::now(), scroll_y(&ui));
            *dirty.borrow_mut() = false;
        }
    }
}

/// Render all screens to PNG files in `out_dir` for crisp visual verification.
pub fn render_screenshots(out_dir: &Path, logo_path: Option<&Path>) -> Result<(), String> {
    let window = init_headless_window()?;
    fs::create_dir_all(out_dir).map_err(|e| format!("mkdir {}: {e}", out_dir.display()))?;

    // Use fixture data even on a system with live settings or telemetry.
    let mut ctrl = DashboardController::new(Paths {
        settings: Path::new(env!("CARGO_MANIFEST_DIR")).join("../profiles/subaru-impreza-rs"),
        bridge: "/dev/null".into(),
        ..Paths::default()
    }, true);
    ctrl.notice.clear();

    let ui = DashboardWindow::new().map_err(|e| format!("DashboardWindow::new: {e}"))?;
    if let Some(lp) = logo_path {
        if let Ok(bytes) = fs::read(lp) {
            if let Ok(img) = image::load_from_memory(&bytes) {
                let rgba = img.resize(128, 128, image::imageops::FilterType::Lanczos3).to_rgba8();
                let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(rgba.width(), rgba.height());
                buf.make_mut_bytes().copy_from_slice(rgba.as_raw());
                ui.set_car_logo(slint::Image::from_rgba8(buf));
                ui.set_has_car_logo(true);
            }
        }
    }

    let mut pixel_buf = Vec::new();
    let shots = [
        ("01_home_night.png", "home", false, "800 480 0 0"),
        ("02_settings_night.png", "settings", false, "800 480 0 0"),
        ("03_network_night.png", "network", false, "800 480 0 0"),
        ("04_keyboard_night.png", "keyboard", false, "800 480 0 0"),
        ("05_system_night.png", "system", false, "800 480 0 0"),
        ("06_waiting_carplay.png", "home", true, "800 480 0 0"),
        ("07_impreza_480.png", "home", false, "800 480 184 0"),
        ("08_impreza_wait_480.png", "home", true, "800 480 184 0"),
        ("09_home_720.png", "home", false, "1280 720 0 0"),
        ("10_impreza_1080.png", "home", false, "1920 1080 926 0"),
        ("11_impreza_wait_1080.png", "home", true, "1920 1080 926 0"),
        ("12_impreza_settings_1080.png", "settings", false, "1920 1080 926 0"),
        ("13_records.png", "records", false, "800 480 0 0"),
        ("14_gauges.png", "voyage", false, "800 480 0 0"),
        ("15_diagnostics.png", "sante", false, "800 480 0 0"),
        ("16_network_pi_os.png", "web", false, "800 480 0 0"),
        ("17_network_ip.png", "web", false, "800 480 0 0"),
        ("18_trust.png", "trust", false, "800 480 0 0"),
        ("19_forget.png", "forget", false, "800 480 0 0"),
        ("20_impreza_trust.png", "trust", false, "1920 1080 926 0"),
        ("21_layout.png", "layout", false, "800 480 0 0"),
        ("22_layout_tall.png", "layout", false, "1920 1080 926 0"),
        ("23_display.png", "display", false, "800 480 0 0"),
        ("24_trip.png", "trip", false, "800 480 0 0"),
        ("25_home_day.png", "home", false, "800 480 0 0"),
        ("26_join.png", "join", false, "800 480 0 0"),
        ("27_phone_tall.png", "network", false, "1920 1080 926 0"),
        ("28_trip_tall.png", "trip", false, "1920 1080 926 0"),
        ("29_device_day.png", "system", false, "800 480 0 0"),
        ("30_carplay_short.png", "settings", false, "800 480 0 30"),
        ("31_profile.png", "profile", false, "800 480 0 0"),
        ("32_connection.png", "connection", false, "800 480 0 0"),
        ("33_privacy.png", "trip", false, "800 480 0 0"),
        ("34_break.png", "trip", false, "800 480 0 30"),
        ("35_help.png", "help", false, "800 480 0 0"),
        ("36_video.png", "display", false, "800 480 0 30"),
        ("37_edges.png", "display", false, "800 480 0 0"),
        ("38_app.png", "settings", false, "800 480 0 0"),
        ("39_icons.png", "icons", false, "800 480 0 0"),
        ("40_reset.png", "reset", false, "800 480 0 0"),
        ("41_video_tall.png", "display", false, "1920 1080 926 0"),
        ("42_touch.png", "touch", false, "800 480 0 0"),
        ("43_mapping.png", "mapping", false, "800 480 0 0"),
        ("44_calibrate.png", "calibrate", false, "800 480 0 0"),
        ("45_layout_short.png", "layout", false, "800 480 0 30"),
        ("46_station.png", "station", false, "800 480 0 0"),
        ("47_symbols.png", "keyboard", false, "800 480 0 0"),
        ("48_touch_tall.png", "touch", false, "1920 1080 926 0"),
        ("49_device_tall.png", "system", false, "1920 1080 926 0 800 450"),
        ("50_home_obd.png", "home", false, "800 480 0 0"),
        ("51_gauges_tall.png", "voyage", false, "1920 1080 926 0"),
        ("52_gauges_day.png", "voyage", false, "800 480 0 30"),
        ("53_gauges_moving.png", "voyage", false, "800 480 0 0"),
        ("54_gauges_partial.png", "voyage", false, "800 480 184 0"),
        ("55_trip_obd_night.png", "trip", false, "1920 1080 926 0"),
        ("56_trip_obd_day.png", "trip", false, "1920 1080 926 0"),
        ("57_station_tall.png", "station", false, "1920 1080 926 0"),
        ("58_password_tall.png", "keyboard", false, "1920 1080 926 0"),
        ("59_password.png", "keyboard", false, "800 480 0 0"),
        ("60_winter_night.png", "home", false, "800 480 0 0"),
        ("61_winter_day.png", "home", false, "800 480 0 0"),
        ("62_winter_tall.png", "home", false, "1920 1080 926 0"),
        ("63_winter_display.png", "display", false, "800 480 0 0"),
        ("64_winter_trip_day.png", "trip", false, "800 480 184 0"),
        ("65_spring_day.png", "home", false, "800 480 0 0"),
        ("66_spring_night.png", "home", false, "800 480 0 0"),
        ("67_fall_day.png", "home", false, "800 480 0 0"),
        ("68_fall_night.png", "home", false, "800 480 0 0"),
        ("69_winter_picker.png", "background", false, "800 480 0 0"),
        ("70_spring_picker_day.png", "background", false, "1920 1080 926 0"),
        ("attente-800x480.png", "home", true, "800 480 0 0"),
        ("attente-1280x720.png", "home", true, "1280 720 0 0"),
        ("attente-1920x1080.png", "home", true, "1920 1080 0 0"),
    ];

    for (filename, page, waiting, geometry) in shots {
        let host = settings_host(!filename.ends_with("_pi_os.png"), !filename.ends_with("_ip.png"));
        ui.set_web_url(host.into());
        if matches!(page, "network" | "join" | "web") {
            refresh_qr_codes(&ui, &ctrl);
        } else if page == "trust" {
            show_pairing_code(&ui, &mut ctrl);
        }
        ctrl.display = DisplayGeometry::parse(geometry).expect("screenshot geometry");
        if matches!(page, "records" | "voyage" | "sante") {
            ctrl.active_page = "perf".into();
            ctrl.perf_tab = page.into();
        } else {
            ctrl.active_page = page.into();
        }
        if page == "keyboard" {
            ctrl.symbols = filename == "47_symbols.png";
            ctrl.test_on_save = ctrl.symbols || filename.contains("password");
            ctrl.station_ssid = "Maple House".into();
            ctrl.edit_target = if ctrl.test_on_save { "password" } else { "wifi" }.into();
            ctrl.draft = ctrl.radio_name("wifi");
        }
        sync_ui(&ui, &ctrl, waiting);
        ui.set_settings_y(0.);
        ui.set_static_wait(filename.starts_with("attente-"));
        ui.set_obd_connected(ctrl.active_page == "perf" || filename.contains("_obd"));
        if ctrl.active_page == "perf" {
            ui.set_obd_status("OBD-II connected".into());
            let diesel = filename == "52_gauges_day.png";
            if filename == "53_gauges_moving.png" {
                ui.set_motion_locked(true);
                ui.set_perf_trip_active(true);
                ui.set_perf_trip_dist("18.4 mi".into());
                ui.set_perf_trip_dur("32 min".into());
            }
            ui.set_perf_fuel_type(if diesel { "diesel" } else { "petrol" }.into());
            ui.set_obd_coolant("198 °F".into());
            ui.set_coolant_f(198.);
            ui.set_obd_battery("14.2 V".into());
            ui.set_battery_v(14.2);
            ui.set_obd_fuel("71 %".into());
            ui.set_obd_fuel_ratio(0.71);
            ui.set_obd_rpm("2860 rpm".into());
            ui.set_obd_gear("4".into());
            ui.set_obd_shift_hint("up".into());
            ui.set_perf_g_total_text("0.26 g".into());
            ui.set_perf_g_lon(0.21);
            ui.set_perf_g_lat(-0.15);
            ui.set_perf_pedal_pct("36 %".into());
            ui.set_perf_pedal_ratio(0.36);
            ui.set_perf_power_hp("112 hp".into());
            ui.set_perf_torque_lb_ft("206 lb-ft".into());
            ui.set_perf_vmax("68 mph".into());
            ui.set_perf_g_peak_text("0.47 g".into());
            ui.set_perf_rpm_num("2,860".into());
            ui.set_perf_rpm_ratio(2860. / if diesel { 5000. } else { 7000. });
            if filename != "54_gauges_partial.png" {
                ui.set_obd_speed("58 mph".into());
                ui.set_perf_speed_num("58".into());
                ui.set_speed_mph(58.);
                ui.set_perf_oil_temp("171 °F".into());
                ui.set_secondary_temp("171 °F".into());
                ui.set_secondary_temp_f(171.);
            }
        }
        ui.set_day_mode(filename.ends_with("_day.png"));
        let (season, date) = if filename.contains("_winter_") {
            ("winter", "Thursday, December 17")
        } else if filename.contains("_spring_") {
            ("spring", "Friday, April 17")
        } else if filename.contains("_fall_") {
            ("fall", "Saturday, October 17")
        } else {
            ("summer", "Friday, July 17")
        };
        ui.set_season(season.into());
        ui.set_calendar_date(date.into());
        if matches!(page, "home" | "trip") && !waiting {
            ui.set_private_drive(filename == "33_privacy.png");
            ui.set_perf_trip_active(!ui.get_private_drive());
            if filename == "34_break.png" {
                ui.set_obd_connected(true);
                ui.set_break_minutes(90);
                ui.set_reminder("58 min to break".into());
            }
            ui.set_perf_trip_dist("18.4 mi".into());
            ui.set_perf_trip_dur("32 min".into());
            ui.set_trip_speed("   ·   34 mph avg".into());
            ui.set_resumable(true);
        }

        let offset = match filename {
            "36_video.png" => 360.,
            "29_device_day.png" | "37_edges.png" | "38_app.png" => 4096.,
            _ => 0.,
        };
        if offset > 0. {
            render_rgb24(&window, ctrl.display, &mut pixel_buf);
            ui.set_settings_y(-offset);
        }
        let rgb = render_rgb24(&window, ctrl.display, &mut pixel_buf);
        let img = image::RgbImage::from_raw(ctrl.display.width.into(), ctrl.display.height.into(), rgb)
            .ok_or_else(|| "failed to build RgbImage".to_string())?;
        let dest = out_dir.join(filename);
        img.save(&dest)
            .map_err(|e| format!("save {}: {e}", dest.display()))?;
        println!("Saved {}", dest.display());
    }
    Ok(())
}

/// Interactive 800x480 native desktop preview window (macOS / Linux desktop).
/// Polls `/tmp/tarmac-preview-settings/obd.json` & `video.sock.display` at 10 Hz
/// so `scripts/obd-sim.py` can drive the live instrument cluster interactively.
#[cfg(feature = "preview")]
pub fn run_preview(logo_path: Option<&Path>) -> Result<(), String> {
    let tmp = std::env::temp_dir().join("tarmac-preview-settings");
    let _ = fs::create_dir_all(&tmp);
    let disp_path = tmp.join("video.sock.display");
    if !disp_path.exists() {
        // Default to Fiat Tipo Uconnect 7" geometry with safe margins (0, 32).
        let _ = fs::write(&disp_path, "800 480 0 32\n");
    }
    let paths = Paths {
        settings: tmp.clone(),
        assets: Path::new("assets/waiting").to_path_buf(),
        runtime: tmp.clone(),
        bridge: tmp.clone(),
        supervisor: tmp,
    };
    let mut initial_ctrl = DashboardController::new(paths, true);
    initial_ctrl.display = initial_ctrl.negotiated_display();
    initial_ctrl.active_page = "home".into();
    let ctrl = Rc::new(RefCell::new(initial_ctrl));
    let dirty = Rc::new(RefCell::new(false));
    let ui = DashboardWindow::new().map_err(|e| format!("DashboardWindow::new: {e}"))?;

    if let Some(lp) = logo_path {
        if let Ok(bytes) = fs::read(lp) {
            if let Ok(img) = image::load_from_memory(&bytes) {
                let rgba = img.resize(128, 128, image::imageops::FilterType::Lanczos3).to_rgba8();
                let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(rgba.width(), rgba.height());
                buf.make_mut_bytes().copy_from_slice(rgba.as_raw());
                ui.set_car_logo(slint::Image::from_rgba8(buf));
                ui.set_has_car_logo(true);
            }
        }
    }

    wire_callbacks(&ui, ctrl.clone(), dirty);
    refresh_qr_codes(&ui, &ctrl.borrow());
    sync_ui(&ui, &ctrl.borrow(), false);

    let ui_weak = ui.as_weak();
    let ctrl_poll = ctrl.clone();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(100),
        move || {
            if let Some(w) = ui_weak.upgrade() {
                let mut c = ctrl_poll.borrow_mut();
                c.leave_disconnected_obd();
                c.update_break();
                c.restrict_setup();
                let _ = c.poll_vehicle();
                sync_ui(&w, &c, w.get_waiting_mode());
            }
        },
    );

    ui.run().map_err(|e| format!("ui.run: {e}"))
}

/// Self-test: verify headless Slint software rendering works cleanly in memory.
pub fn self_test() -> Result<(), String> {
    static TEST_LOCK: Mutex<()> = Mutex::new(());
    let _guard = TEST_LOCK.lock().ok();
    let window = init_headless_window()?;
    let ui = DashboardWindow::new().map_err(|e| format!("DashboardWindow::new: {e}"))?;
    let mut buf = Vec::new();
    let rgb = render_rgb24(&window, DisplayGeometry::default(), &mut buf);
    if rgb.len() != 800 * 480 * 3 {
        return Err("unexpected RGB buffer size".into());
    }
    if rgb.iter().all(|&b| b == 0) {
        return Err("rendered blank black frame".into());
    }
    drop(ui);
    Ok(())
}

// Keep Arc imported for future background OBD polling worker integration.
#[allow(dead_code)]
type _SharedReady = Arc<Mutex<()>>;

#[cfg(test)]
mod encoder_tests {
    use super::*;

    #[test]
    fn persistent_encoder_produces_valid_aligned_frames() {
        let ref_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../assets/waiting/attente-800x480.h264");
        if !ref_path.is_file() || Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let mut cache = HashMap::new();
        let mut enc: Option<PersistentH264Encoder> = None;
        let mut rgb = vec![0u8; 800 * 480 * 3];
        for i in 0..5u8 {
            for px in rgb.chunks_exact_mut(3) {
                px[0] = i.wrapping_mul(40);
                px[1] = 24;
                px[2] = 60;
            }
            let h264 = encode_h264_aligned(&rgb, 800, 480, &ref_path, &mut cache, &mut enc)
                .expect("encode aligned frame");
            let idrs = crate::h264_align::iter_nals(&h264)
                .into_iter()
                .filter(|n| !n.is_empty() && (n[0] & 31) == 5)
                .count();
            assert_eq!(idrs, 2, "expected 2 aligned IDRs per frame (idr_pic_id 0 & 1)");
            assert!(enc.is_some(), "persistent encoder should stay alive across frames");
        }
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;

    #[test]
    fn render_and_tap_after_resolution_switches() {
        let window = init_headless_window().unwrap();
        let ui = DashboardWindow::new().unwrap();
        let preview = DashboardController::new(Paths::default(), true);
        for (supervisor, mdns, host) in [
            (true, false, "172.31.0.2"),
            (false, false, ""),
            (false, true, ""),
            (true, true, "tarmac.local"),
        ] {
            ui.set_web_url(settings_host(supervisor, mdns).into());
            refresh_qr_codes(&ui, &preview);
            assert_eq!(ui.get_web_url(), host);
            assert_eq!(ui.get_has_qr_web(), supervisor);
            assert!(ui.get_has_qr_wifi());
        }
        let mut buf = Vec::new();
        ui.on_navigate({
            let weak = ui.as_weak();
            move |page| weak.unwrap().set_active_page(page)
        });
        ui.on_wait_back({
            let weak = ui.as_weak();
            move || weak.unwrap().set_waiting_mode(false)
        });

        let starts = Rc::new(std::cell::Cell::new(0));
        ui.on_start_carplay({
            let starts = starts.clone();
            move || starts.set(starts.get() + 1)
        });
        // Headless Slint must repaint both cached surfaces immediately.
        for waiting in [false, true] {
            ui.set_waiting_mode(waiting);
            for day in [true, false, true, false] {
                ui.set_day_mode(day);
                let rgb = render_rgb24(&window, DisplayGeometry::default(), &mut buf);
                let mean = rgb.iter().map(|&v| usize::from(v)).sum::<usize>() / rgb.len();
                assert_eq!(mean > 130, day, "waiting={waiting} brightness={mean}");
            }
        }
        ui.set_waiting_mode(false);
        let mut cache = HashMap::new();
        let mut encoder = None;
        // Include the first 1080p frame, downscaling, same-size margin changes
        // and the two actual Subaru offers. Use physical AA input packets.
        for (description, left, scale) in [
            ("1920 1080 0 0", 0.0, 2.4),
            ("800 480 184 0", 92.0, 0.77),
            ("1280 720 0 0", 0.0, 1.6),
            ("1920 1080 926 0 800 450", 463.0, 1.2425),
            ("1920 1080 0 0", 0.0, 2.4),
            ("1280 720 0 0", 0.0, 1.6),
            ("800 480 0 0", 0.0, 1.0),
        ] {
            let display = DisplayGeometry::parse(description).unwrap();
            let (w, h) = display.canvas();
            let (ix, iy) = display.safe_insets();
            ui.set_safe_inset_x(ix);
            ui.set_safe_inset_y(iy);
            ui.set_active_page("home".into());
            let rgb = render_rgb24(&window, display, &mut buf);
            assert_eq!(window.size(), PhysicalSize::new(w, h));
            assert_eq!(window.scale_factor(), scale);
            assert_eq!(rgb.len(), (w * h * 3) as usize);
            assert!(rgb.iter().any(|&b| b != 0));
            let tap = |x: f32, y: f32, mode: u8, pixels: &mut [Rgb8Pixel]| {
                let [xl, xh] = (x.round() as u16).to_le_bytes();
                let [yl, yh] = (y.round() as u16).to_le_bytes();
                for action in [0, 2, 1] {
                    dispatch_touch(&ui, &window, pixels, [mode | action, xl, xh, yl, yh]);
                }
            };
            let black = Rgb8Pixel::new(0, 0, 0);
            for row in buf.chunks_exact(w as usize) {
                let inset = left as usize;
                assert!(row[..inset].iter().all(|&p| p == black));
                assert!(row[row.len() - inset..].iter().all(|&p| p == black));
                assert_ne!(row[row.len() / 2], black, "missing content at {description}");
            }
            // Calibration targets use physical canvas pixels. In particular,
            // the menu's safe insets must not be applied a second time.
            let (visible, _) = display.visible_size();
            let x = display.margin_w / 2 + visible / 8;
            let y = display.height / 6;
            ui.set_target_x(f32::from(x) / scale);
            ui.set_target_y(f32::from(y) / scale);
            ui.set_calibration_step(1);
            render_rgb24(&window, display, &mut buf);
            let dot = buf[y as usize * w as usize + x as usize];
            assert_eq!(dot, Rgb8Pixel::new(255, 255, 255), "{description}");
            ui.set_calibration_step(0);
            render_rgb24(&window, display, &mut buf);
            if left > 0.0 {
                tap(20.0, 330.0 * scale, 0, &mut buf);
                assert_eq!(ui.get_active_page(), "home");
            }
            // The outer shortcuts stay fixed when the adapter connects.
            let bottom = h as f32 - 51.0 * scale;
            let right = w as f32 - left;
            tap(right - 110.0 * scale, bottom, 0, &mut buf);
            assert_eq!(ui.get_active_page(), "settings", "{description}");
            render_rgb24(&window, display, &mut buf);
            if description == "800 480 0 0" {
                // The gesture starts on the layout switch. A drag must scroll
                // without firing the switch when the driver lifts a finger.
                let changes = Rc::new(std::cell::Cell::new(0));
                ui.on_remember({
                    let changes = changes.clone();
                    move |_| changes.set(changes.get() + 1)
                });
                tap(660., 344., 0, &mut buf);
                assert_eq!(changes.get(), 1);
                let [xl, xh] = 660u16.to_le_bytes();
                for (action, y) in [(0, 344u16), (2, 310), (2, 225), (1, 225)] {
                    let [yl, yh] = y.to_le_bytes();
                    slint::platform::update_timers_and_animations();
                    dispatch_touch(&ui, &window, &mut buf, [action, xl, xh, yl, yh]);
                }
                render_rgb24(&window, display, &mut buf);
                assert!(ui.get_settings_y() < -60., "drag must scroll settings");
                assert_eq!(changes.get(), 1, "scrolling must not toggle a switch");
            }
            let logical_h = h as f32 / scale;
            let (top, bottom_pad) = if logical_h >= 720. { (112., 30.) } else { (81., 18.) };
            let phone_y = top + (logical_h - top - bottom_pad).min(504.) * 3.5 / 6.;
            tap(left + 90. * scale, phone_y * scale, 0, &mut buf);
            assert_eq!(ui.get_active_page(), "network", "{description}");
            render_rgb24(&window, display, &mut buf);

            let before = starts.get();
            tap(right - 100.0 * scale, 55.0 * scale, 0, &mut buf);
            assert_eq!(starts.get(), before + 1, "{description}");
            for connected in [true, false] {
                ui.set_obd_connected(connected);
                ui.set_active_page("home".into());
                render_rgb24(&window, display, &mut buf);
                tap(left + 108.0 * scale, bottom, 0, &mut buf);
                assert_eq!(ui.get_active_page(), "trip");
                ui.set_active_page("home".into());
                render_rgb24(&window, display, &mut buf);
                tap(w as f32 / 2., bottom, 0, &mut buf);
                assert_eq!(ui.get_active_page(), if connected { "perf" } else { "display" }, "{description}");
                ui.set_active_page("trip".into());
            }

            ui.set_waiting_mode(true);
            let waiting = render_rgb24(&window, display, &mut buf);
            assert!(rgb != waiting, "waiting screen did not redraw");
            if !cache.contains_key(&(w, h)) {
                let reference = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join(format!("../assets/waiting/attente-{w}x{h}.h264"));
                for frame in [&rgb, &waiting] {
                    let encoded = encode_h264_aligned(frame, w, h, &reference, &mut cache, &mut encoder)
                        .expect("encode dashboard at negotiated resolution");
                    assert!(has_idr_nal(&encoded));
                }
            }
            ui.set_waiting_mode(false);
            render_rgb24(&window, display, &mut buf);
            if display.margin_w == 926 {
                // The AA transport test maps a simulated tap at (209, 757) here.
                tap(672.0, 757.0, 0x80, &mut buf);
                assert!(!ui.get_waiting_mode(), "waiting Back at {description}");

                // A telemetry refresh can render the off-screen menu between
                // press and release. The waiting button must retain the press.
                let [xl, xh] = 672u16.to_le_bytes();
                let [yl, yh] = 757u16.to_le_bytes();
                dispatch_touch(&ui, &window, &mut buf, [0x80, xl, xh, yl, yh]);
                ui.set_waiting_mode(false);
                render_rgb24(&window, display, &mut buf);
                dispatch_touch(&ui, &window, &mut buf, [0x81, xl, xh, yl, yh]);
            } else {
                tap(w as f32 / 2.0 - 232.0 * scale, h as f32 / 2.0 + 175.0 * scale, 0x80, &mut buf);
            }
            assert!(!ui.get_waiting_mode(), "waiting Back at {description}");
        }
    }
}
