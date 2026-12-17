//! Keep the AA stream and HID coordinates on the full canvas. Only the
//! CarPlay layout is narrower when the head unit hides the sides.
use crate::{
    DISPLAY_UUID,
    config::{BarPosition, Options},
};
use catplay_carplay::msg::{
    ControllerFeature, Display, DisplayFeature, PrimaryInputDevice, SafeArea, ViewArea,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

pub use tarmac_config::display::DisplayGeometry as Geometry;

pub trait CarPlayDisplay {
    fn view_area(self, options: &Options) -> Option<ViewArea>;
    fn controller_features(
        self,
        options: &Options,
        offered: &[ControllerFeature],
        airplay: bool,
    ) -> Vec<ControllerFeature>;
    fn carplay_display(self, options: &Options, view_enabled: bool) -> Display;
}

// Remember failed attempts across RTSP reconnects, never across receiver
// restarts or changes of canvas. A full-width fallback may be cropped by
// the radio, but preserves the previously working video format and HID.
#[derive(Clone, Default)]
pub struct LayoutHistory(Arc<Mutex<Option<(Geometry, u8)>>>);

#[derive(Default)]
pub struct Projection {
    history: LayoutHistory,
    pub recorded_at: Option<std::time::Instant>,
    pub view_enabled: bool,
    pub first_frame: Arc<AtomicBool>,
    pub lighting: Arc<Lighting>,
    advertised: Option<Geometry>,
}

/// Shared only by the /info responder and the input task for one session.
/// A radio update during SETUP may precede the first frame by several seconds.
#[derive(Default)]
pub struct Lighting(Mutex<Option<bool>>);

impl Lighting {
    pub fn advertised(&self, mode: Option<bool>) {
        *self.0.lock().unwrap() = mode;
    }

    pub fn change(&self, video_ready: bool, latest: Option<bool>) -> Option<bool> {
        let night = latest?;
        let mut previous = self.0.lock().unwrap();
        if !video_ready || *previous == latest {
            return None;
        }
        *previous = latest;
        Some(night)
    }
}

impl LayoutHistory {
    pub fn attempt(&self) -> Projection {
        Projection {
            history: self.clone(),
            ..Default::default()
        }
    }
}

impl Projection {
    pub fn negotiate(
        &mut self,
        g: Geometry,
        options: &Options,
        offered: &[ControllerFeature],
        airplay: bool,
    ) -> Vec<ControllerFeature> {
        if airplay {
            return vec![];
        }
        let mut history = self.history.0.lock().unwrap();
        if !matches!(*history, Some((previous, _)) if previous == g) {
            *history = Some((g, 0));
        }
        let mut enabled = g.controller_features(options, offered, airplay);
        if matches!(*history, Some((_, 2..))) && !enabled.is_empty() {
            eprintln!("CP_LAYOUT_FALLBACK full canvas after two attempts without video");
            enabled.clear();
        }
        self.view_enabled = enabled.contains(&ControllerFeature::ViewAreas);
        enabled
    }

    pub fn advertised_view(&mut self, g: Geometry) {
        self.advertised = Some(g);
    }

    pub fn finish(&self, recorded: bool) {
        let video = self.first_frame.load(Ordering::Acquire);
        eprintln!(
            "CP_SESSION_END recorded={recorded} video={video} view={} record_ms={}",
            self.advertised.is_some(),
            self.recorded_at.map_or(0, |t| t.elapsed().as_millis())
        );
        // Ignore early probes, other head units' vertical insets, and
        // connections where /info never actually included a view area.
        if recorded
            && let Some(g) = self.advertised
            && g.margin_w != 0
            && let Some((current, failures)) = self.history.0.lock().unwrap().as_mut()
            && *current == g
        {
            *failures = if video { 0 } else { failures.saturating_add(1) };
        }
    }
}

impl CarPlayDisplay for Geometry {
    fn view_area(self, options: &Options) -> Option<ViewArea> {
        // AA reports total margins. SafeArea is relative to the view area,
        // so the horizontal offset belongs only on ViewArea itself.
        let (left, width) = self.video_view();
        let top = options.inset_top.unwrap_or(self.margin_h / 2);
        let bottom = options
            .inset_bottom
            .unwrap_or(self.margin_h - self.margin_h / 2);
        let edge = (options.sidebar == BarPosition::Bottom).then_some(1);
        let safe_area = ((top != 0 || bottom != 0)
            && u32::from(top) + u32::from(bottom) + 120 <= u32::from(self.height))
        .then(|| SafeArea {
            origin_x_pixels: 0,
            origin_y_pixels: top.into(),
            width_pixels: width.into(),
            height_pixels: (self.height - top - bottom).into(),
        });
        if self.margin_w == 0 && safe_area.is_none() && edge.is_none() {
            return None;
        }
        Some(ViewArea {
            origin_x_pixels: left.into(),
            origin_y_pixels: 0,
            width_pixels: width.into(),
            height_pixels: self.height.into(),
            safe_area,
            view_area_status_bar_edge: edge,
        })
    }

    fn controller_features(
        self,
        options: &Options,
        offered: &[ControllerFeature],
        airplay: bool,
    ) -> Vec<ControllerFeature> {
        // Do not echo the phone's feature list. In particular, separate iAP
        // channel SETUP is unsupported and would abort projection with 406.
        if !airplay
            && offered.contains(&ControllerFeature::ViewAreas)
            && self.view_area(options).is_some()
        {
            vec![ControllerFeature::ViewAreas]
        } else {
            vec![]
        }
    }

    fn carplay_display(self, options: &Options, view_enabled: bool) -> Display {
        let view = if view_enabled {
            self.view_area(options)
        } else {
            None
        };
        // Scale is defined against the visible width (160 mm at 100%).
        // Report the full physical canvas with the same pixel density.
        let visible_width = view
            .as_ref()
            .map_or(u32::from(self.width), |v| v.width_pixels as u32);
        let (base, _) = options.physical_size(self.width, self.height);
        let physical_w = (base * u32::from(self.width) + visible_width / 2) / visible_width;
        let physical_h = physical_w * u32::from(self.height) / u32::from(self.width);
        eprintln!(
            "CP_DISPLAY negotiated {}x{} scale={} physical={}x{}mm view={}x{} max_fps={}",
            self.width,
            self.height,
            options.scale_percent,
            physical_w,
            physical_h,
            visible_width,
            view.as_ref()
                .map_or(u32::from(self.height), |v| v.height_pixels as u32),
            options.fps
        );
        eprintln!(
            "CP_VIEW_AREA margins=({}, {}) view={:?} safe={:?}",
            self.margin_w,
            self.margin_h,
            view.as_ref().map(|v| (
                v.origin_x_pixels,
                v.origin_y_pixels,
                v.width_pixels,
                v.height_pixels
            )),
            view.as_ref().and_then(|v| v.safe_area.as_ref()).map(|s| (
                s.origin_x_pixels,
                s.origin_y_pixels,
                s.width_pixels,
                s.height_pixels
            ))
        );
        let touch = if options.assist_buttons {
            DisplayFeature::LOWFI_TOUCH
        } else {
            DisplayFeature::HIGHFI_TOUCH
        };
        Display {
            width_pixels: self.width.into(),
            height_pixels: self.height.into(),
            width_physical: physical_w,
            height_physical: physical_h,
            max_fps: Some(options.fps.into()),
            primary_input_device: Some(PrimaryInputDevice::TouchScreen),
            features: touch | DisplayFeature::KNOBS,
            uuid: DISPLAY_UUID.into(),
            initial_view_area: view.as_ref().map(|_| 0),
            view_areas: view.map(|v| vec![v]),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ControllerFeature::{Hevc, IApChannel, ViewAreas};

    #[test]
    fn lighting_catches_up_after_setup_without_replaying_stale_states() {
        let sessions = LayoutHistory::default();
        let first = sessions.attempt().lighting;
        first.advertised(Some(false));
        assert_eq!(first.change(false, Some(true)), None);
        assert_eq!(first.change(true, Some(true)), Some(true));
        assert_eq!(first.change(true, Some(true)), None);
        assert_eq!(first.change(true, None), None);
        assert_eq!(first.change(true, Some(false)), Some(false));
        let next = sessions.attempt().lighting;
        next.advertised(None);
        assert_eq!(next.change(false, Some(true)), None);
        assert_eq!(next.change(true, Some(false)), Some(false));
        next.advertised(Some(true));
        assert_eq!(next.change(true, Some(true)), None);
    }

    #[test]
    fn subaru_layout_is_centered_inside_the_original_video_and_touch_canvas() {
        for (text, w, h, x, visible, mm) in [
            ("1920 1080 926 0", 1920, 1080, 464, 992, 310),
            ("800 480 184 0", 800, 480, 92, 616, 208),
        ] {
            let g = Geometry::parse(text).unwrap();
            let opts = Options::default();
            let d = g.carplay_display(&opts, true);
            assert_eq!(
                (d.width_pixels, d.height_pixels, d.width_physical),
                (w, h, mm)
            );
            assert_eq!(d.initial_view_area, Some(0));
            let areas = d.view_areas.unwrap();
            let v = &areas[0];
            assert_eq!(
                (
                    v.origin_x_pixels,
                    v.origin_y_pixels,
                    v.width_pixels,
                    v.height_pixels
                ),
                (x, 0, visible, h as i32)
            );
            assert!(v.safe_area.is_none());
            let offered = [Hevc, ViewAreas, IApChannel];
            assert_eq!(
                g.controller_features(&opts, &offered, false),
                vec![ViewAreas]
            );
            assert!(g.controller_features(&opts, &offered, true).is_empty());
            assert!(
                g.controller_features(&opts, &[IApChannel], false)
                    .is_empty()
            );
            let larger = g.carplay_display(
                &Options {
                    scale_percent: 125,
                    ..opts
                },
                true,
            );
            assert!(larger.width_physical < mm);
            assert_eq!(larger.view_areas.unwrap()[0].width_pixels, visible);
        }
    }

    #[test]
    fn only_recorded_view_attempts_without_video_trigger_fallback() {
        let opts = Options::default();
        let history = LayoutHistory::default();
        let g = Geometry::parse("1920 1080 926 0").unwrap();
        let attempt = |recorded, advertised, video| {
            let mut session = history.attempt();
            assert_eq!(
                session.negotiate(g, &opts, &[ViewAreas], false),
                vec![ViewAreas]
            );
            if advertised {
                session.advertised_view(g);
            }
            session.first_frame.store(video, Ordering::Release);
            session.finish(recorded);
        };
        attempt(false, true, false);
        attempt(true, false, false);
        attempt(true, true, false);
        attempt(true, true, true); // success resets consecutive misses
        attempt(true, true, false);
        attempt(true, true, false);
        for _ in 0..3 {
            let mut next = history.attempt();
            assert!(next.negotiate(g, &opts, &[ViewAreas], false).is_empty());
            let d = g.carplay_display(&opts, next.view_enabled);
            assert_eq!(
                (
                    d.width_pixels,
                    d.height_pixels,
                    d.width_physical,
                    d.height_physical
                ),
                (1920, 1080, 160, 90)
            );
            assert!(d.view_areas.is_none() && d.initial_view_area.is_none());
            next.finish(true);
        }
        let other = Geometry::parse("800 480 184 0").unwrap();
        assert_eq!(
            history
                .attempt()
                .negotiate(other, &opts, &[ViewAreas], false),
            vec![ViewAreas]
        );
        assert_eq!(
            history.attempt().negotiate(g, &opts, &[ViewAreas], false),
            vec![ViewAreas]
        );
    }

    #[test]
    fn no_view_before_negotiation_or_without_phone_support() {
        let g = Geometry::parse("1920 1080 926 0").unwrap();
        let opts = Options::default();
        let mut session = Projection::default();
        assert!(!session.view_enabled);
        assert!(session.negotiate(g, &opts, &[IApChannel], false).is_empty());
        let d = g.carplay_display(&opts, session.view_enabled);
        assert!(d.view_areas.is_none() && d.initial_view_area.is_none());
        assert_eq!(d.width_physical, 160);
    }

    #[test]
    fn safe_area_is_inside_the_view_and_respects_overrides() {
        let opts = Options::default();
        let g = Geometry::parse("800 480 185 33").unwrap();
        let v = g.view_area(&opts).unwrap();
        assert_eq!((v.origin_x_pixels, v.width_pixels), (94, 612));
        let s = v.safe_area.unwrap();
        assert_eq!(
            (
                s.origin_x_pixels,
                s.origin_y_pixels,
                s.width_pixels,
                s.height_pixels
            ),
            (0, 16, 612, 447)
        );
        let manual = Options {
            inset_top: Some(0),
            inset_bottom: Some(40),
            ..opts
        };
        let s = g.view_area(&manual).unwrap().safe_area.unwrap();
        assert_eq!((s.origin_y_pixels, s.height_pixels), (0, 440));
        assert!(Geometry::parse("800 480 799 0").is_none());
        assert!(Geometry::parse("800 480 0 481").is_none());
    }

    #[test]
    fn bottom_bar_has_a_view_area_on_a_full_screen() {
        let g = Geometry::default();
        let opts = Options::default();
        let full = g.carplay_display(&opts, true);
        assert_eq!((full.width_physical, full.height_physical), (160, 96));
        assert!(full.view_areas.is_none() && full.initial_view_area.is_none());
        assert!(g.controller_features(&opts, &[ViewAreas], false).is_empty());
        let bottom = Options {
            sidebar: BarPosition::Bottom,
            ..opts
        };
        let v = g.view_area(&bottom).unwrap();
        assert_eq!(v.view_area_status_bar_edge, Some(1));
        assert_eq!((v.width_pixels, v.height_pixels), (800, 480));
        assert!(v.safe_area.is_none());
        let vertical = Geometry::parse("800 480 0 32").unwrap();
        let s = vertical.view_area(&bottom).unwrap().safe_area.unwrap();
        assert_eq!(
            (
                s.origin_x_pixels,
                s.origin_y_pixels,
                s.width_pixels,
                s.height_pixels
            ),
            (0, 16, 800, 448)
        );
    }
}
