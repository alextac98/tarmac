//! Local Slint workers for the PNG dashboard preview and H.264 head unit.
//! The host supplies a disposable settings and runtime directory.
use super::*;
use image::ImageEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use std::io::{self, BufRead};

fn preview_display(dir: &Path) -> Result<DisplayGeometry, Box<dyn std::error::Error>> {
    let spec = fs::read_to_string(dir.join("video.sock.display"))?;
    if let Some(display) = DisplayGeometry::parse(&spec) {
        return Ok(display);
    }
    // Experimental frames and margins are local to this worker. The bridge
    // still only accepts negotiated Android Auto modes.
    let fields = spec
        .split_whitespace()
        .map(str::parse::<u16>)
        .collect::<Result<Vec<_>, _>>()?;
    let [width, height, margin_w, margin_h, ref grid @ ..] = fields[..] else {
        return Err("invalid preview display".into());
    };
    let touch = match *grid {
        [] => None,
        [x, y] if x > 1 && y > 1 => Some((x, y)),
        _ => return Err("invalid preview touch grid".into()),
    };
    if width > 3840
        || height > 2160
        || width.saturating_sub(margin_w) < 320
        || height.saturating_sub(margin_h) < 240
    {
        return Err("custom preview size out of range".into());
    }
    Ok(DisplayGeometry {
        width,
        height,
        margin_w,
        margin_h,
        touch,
    })
}

pub fn run(dir: &Path, head_unit: bool) -> Result<(), Box<dyn std::error::Error>> {
    let paths = Paths {
        settings: dir.into(),
        assets: "assets/waiting".into(),
        runtime: dir.into(),
        bridge: dir.into(),
        supervisor: dir.into(),
    };
    let mut controller = DashboardController::new(paths, true);
    if head_unit {
        // Only shell events reach the disposable bridge. Keep credentials,
        // hotspot changes and maintenance simulated in both previews.
        controller.control_sock = Some(UnixDatagram::unbound()?);
        return serve_dashboard(controller).map_err(Into::into);
    }
    let window = init_headless_window()?;
    let ctrl = Rc::new(RefCell::new(controller));
    let ui = DashboardWindow::new().map_err(|e| e.to_string())?;
    wire_callbacks(&ui, ctrl.clone(), Rc::new(RefCell::new(false)));
    refresh_qr_codes(&ui, &ctrl.borrow());

    let mut last_logo_mtime = None;
    let mut pixels = Vec::new();
    let mut output = io::stdout().lock();
    // One line per frame. A tap refers to the visible area of the previous
    // frame. The bridge normally adds the hidden margins before dispatch.
    for line in io::stdin().lock().lines() {
        let line = line?;
        if let Some(delta) = line.strip_prefix("scroll ") {
            if ui.get_in_settings() {
                let pixels = delta.parse::<i16>()?;
                ui.set_settings_y(ui.get_settings_y() - f32::from(pixels) / ctrl.borrow().display.scale());
            }
        } else if let Some((x, y)) = line.split_once(' ') {
            let display = ctrl.borrow().display;
            let (w, h) = display.visible_size();
            let (x, y) = (x.parse::<u16>()?, y.parse::<u16>()?);
            if x < w && y < h {
                let [xl, xh] = (x + display.margin_w / 2).to_le_bytes();
                let [yl, yh] = (y + display.margin_h / 2).to_le_bytes();
                let mode = if ui.get_waiting_mode() { 0x80 } else { 0 };
                for action in [0, 1] {
                    dispatch_touch(&ui, &window, &mut pixels, [mode | action, xl, xh, yl, yh]);
                }
            }
        }

        let mut c = ctrl.borrow_mut();
        c.leave_disconnected_obd();
        c.update_break();
        c.restrict_setup();
        c.poll_vehicle();
        let display = preview_display(dir)?;
        c.display = display;
        let logo_mtime = fs::metadata(dir.join("logo.png")).and_then(|m| m.modified()).ok();
        if logo_mtime != last_logo_mtime {
            refresh_logo(&ui, dir);
            last_logo_mtime = logo_mtime;
        }
        let waiting = ui.get_waiting_mode();
        sync_ui(&ui, &c, waiting);
        let rgb = render_rgb24(&window, display, &mut pixels);
        let (w, h) = display.canvas();
        let image = image::RgbImage::from_raw(w, h, rgb).ok_or("invalid RGB frame")?;
        let (vw, vh) = display.visible_size();
        let (vw, vh) = (u32::from(vw), u32::from(vh));
        let visible = if (w, h) == (vw, vh) {
            image
        } else {
            image::imageops::crop_imm(&image, (w - vw) / 2, (h - vh) / 2, vw, vh).to_image()
        };
        let mut png = Vec::new();
        PngEncoder::new_with_quality(&mut png, CompressionType::Level(1), FilterType::NoFilter)
            .write_image(&visible, vw, vh, image::ExtendedColorType::Rgb8)?;
        let page = if waiting { "pairing" } else { &c.active_page };
        writeln!(output, "{page} {}", png.len())?;
        output.write_all(&png)?;
        output.flush()?;
    }
    Ok(())
}
