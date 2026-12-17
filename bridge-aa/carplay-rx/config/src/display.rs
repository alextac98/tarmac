//! Android Auto's negotiated display snapshot. Margins are totals across
//! opposite edges. The optional input grid belongs to a separate AA service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayGeometry {
    pub width: u16,
    pub height: u16,
    pub margin_w: u16,
    pub margin_h: u16,
    pub touch: Option<(u16, u16)>,
}

impl Default for DisplayGeometry {
    fn default() -> Self {
        Self {
            width: 800,
            height: 480,
            margin_w: 0,
            margin_h: 0,
            touch: None,
        }
    }
}

impl DisplayGeometry {
    pub fn read(socket: &str) -> Option<Self> {
        Self::parse(&std::fs::read_to_string(format!("{socket}.display")).ok()?)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut fields = text.split_whitespace();
        let [Some(width), Some(height), Some(margin_w), Some(margin_h)] =
            std::array::from_fn(|_| fields.next().and_then(|s| s.parse::<u16>().ok()))
        else {
            return None;
        };
        // Older bridges publish the canvas and margins only.
        let touch = match (fields.next(), fields.next()) {
            (None, None) => None,
            (Some(x), Some(y)) => match (x.parse().ok()?, y.parse().ok()?) {
                (0, 0) => None,
                (x, y) if x > 1 && y > 1 => Some((x, y)),
                _ => return None,
            },
            _ => return None,
        };
        if fields.next().is_some()
            || !matches!((width, height), (800, 480) | (1280, 720) | (1920, 1080))
            || margin_w > width - 320
            || margin_h > height - 240
        {
            return None;
        }
        Some(Self {
            width,
            height,
            margin_w,
            margin_h,
            touch,
        })
    }

    pub fn canvas(self) -> (u32, u32) {
        (self.width.into(), self.height.into())
    }

    pub fn visible_size(self) -> (u16, u16) {
        (self.width - self.margin_w, self.height - self.margin_h)
    }

    // Align both horizontal edges inward for the phone's 4:2:0 encoder.
    // Touch and dashboard coordinates stay in the original AA canvas.
    pub fn video_view(self) -> (u16, u16) {
        let left = self.margin_w.div_ceil(2).next_multiple_of(2);
        (left, self.width - 2 * left)
    }

    // The dashboard requires at least 800 x 450 logical pixels.
    pub fn scale(self) -> f32 {
        let (w, h) = self.visible_size();
        (f32::from(w) / 800.0).min(f32::from(h) / 450.0)
    }

    pub fn safe_insets(self) -> (f32, f32) {
        let divisor = 2.0 * self.scale();
        (
            f32::from(self.margin_w) / divisor,
            f32::from(self.margin_h) / divisor,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_input_and_visible_area_are_independent() {
        let g = DisplayGeometry::parse("1920 1080 926 0 800 450").unwrap();
        assert_eq!(g.canvas(), (1920, 1080));
        assert_eq!(g.touch, Some((800, 450)));
        assert_eq!(g.visible_size(), (994, 1080));
        assert_eq!(g.video_view(), (464, 992));
        assert_eq!(g.scale() * g.safe_insets().0, 463.0);
        assert_eq!(
            DisplayGeometry::parse("800 480 0 0"),
            Some(DisplayGeometry::default())
        );
        for bad in [
            "800 480 0 0 800",
            "800 480 0 0 1 1",
            "800 480 0 0 800 450 extra",
            "800 480 481 0",
        ] {
            assert!(DisplayGeometry::parse(bad).is_none());
        }
    }
}
