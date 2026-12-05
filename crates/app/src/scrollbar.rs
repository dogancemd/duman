//! Overlay scrollbar: a thin thumb over the right padding that appears while
//! the view scrolls or the pointer is near the right edge, then fades out.
//! It is hidden when there is no history to scroll (e.g. full-screen apps).

use std::time::{Duration, Instant};

use gpui::{Bounds, Pixels, Point, point, px, size};
use terminal_core::ScrollbarState;

/// Thumb width; it sits inside the terminal's right padding.
pub const WIDTH: Pixels = px(6.);
/// Width of the strip at the right edge that reveals and grabs the bar.
pub const HIT_WIDTH: Pixels = px(12.);
const MARGIN: Pixels = px(2.);
const MIN_THUMB: Pixels = px(24.);
/// Fully visible this long after the last scroll...
pub const HOLD: Duration = Duration::from_millis(900);
/// ...then fades out over this long.
pub const FADE: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarGeometry {
    pub track: Bounds<Pixels>,
    pub thumb: Bounds<Pixels>,
    /// Pointer area that shows and operates the bar.
    pub hit: Bounds<Pixels>,
}

/// Bar layout inside the terminal `bounds`; `None` without scrollback.
pub fn geometry(bounds: Bounds<Pixels>, s: ScrollbarState) -> Option<BarGeometry> {
    if !s.scrollable() {
        return None;
    }
    let track_h = f32::from(bounds.size.height - MARGIN * 2.);
    if track_h <= f32::from(MIN_THUMB) {
        return None;
    }
    let x = bounds.origin.x + bounds.size.width - WIDTH - MARGIN;
    let track = Bounds::new(point(x, bounds.origin.y + MARGIN), size(WIDTH, px(track_h)));
    let thumb_h = (track_h * s.len as f32 / s.total as f32)
        .max(f32::from(MIN_THUMB))
        .min(track_h);
    let scrollable = (s.total - s.len) as f32;
    let frac = (s.offset as f32 / scrollable).clamp(0., 1.);
    let thumb = Bounds::new(
        point(x, track.origin.y + px((track_h - thumb_h) * frac)),
        size(WIDTH, px(thumb_h)),
    );
    let hit = Bounds::new(
        point(
            bounds.origin.x + bounds.size.width - HIT_WIDTH,
            bounds.origin.y,
        ),
        size(HIT_WIDTH, bounds.size.height),
    );
    Some(BarGeometry { track, thumb, hit })
}

impl BarGeometry {
    pub fn hit_test(&self, p: Point<Pixels>) -> bool {
        self.hit.contains(&p)
    }

    pub fn on_thumb(&self, p: Point<Pixels>) -> bool {
        let t = self.thumb;
        p.y >= t.origin.y && p.y < t.origin.y + t.size.height
    }

    /// First visible row when the thumb's top is at `y - grab` (`grab` is
    /// where the thumb was grabbed, measured from its top).
    pub fn row_for(&self, y: Pixels, grab: Pixels, s: ScrollbarState) -> usize {
        let range = f32::from(self.track.size.height - self.thumb.size.height);
        if range <= 0. || !s.scrollable() {
            return 0;
        }
        let frac = (f32::from(y - grab - self.track.origin.y) / range).clamp(0., 1.);
        (frac * (s.total - s.len) as f32).round() as usize
    }
}

/// When the bar is shown.
#[derive(Debug, Default)]
pub struct Fade {
    last_activity: Option<Instant>,
    pub hovered: bool,
    pub dragging: bool,
}

impl Fade {
    /// Scrolling happened: show the bar and restart the hold timer.
    pub fn bump(&mut self, now: Instant) {
        self.last_activity = Some(now);
    }

    /// 0 (hidden) to 1 (fully visible).
    pub fn opacity(&self, now: Instant) -> f32 {
        if self.hovered || self.dragging {
            return 1.;
        }
        let Some(t) = self.last_activity else {
            return 0.;
        };
        let idle = now.saturating_duration_since(t);
        if idle < HOLD {
            1.
        } else if idle < HOLD + FADE {
            1. - (idle - HOLD).as_secs_f32() / FADE.as_secs_f32()
        } else {
            0.
        }
    }

    /// Mid-fade: frames are needed until it reaches 0.
    pub fn fading(&self, now: Instant) -> bool {
        let o = self.opacity(now);
        o > 0. && o < 1.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds() -> Bounds<Pixels> {
        Bounds::new(point(px(0.), px(0.)), size(px(800.), px(404.)))
    }

    fn state(total: u64, offset: u64, len: u64) -> ScrollbarState {
        ScrollbarState { total, offset, len }
    }

    #[test]
    fn no_bar_without_history() {
        assert!(geometry(bounds(), state(24, 0, 24)).is_none());
        assert!(geometry(bounds(), state(0, 0, 0)).is_none());
    }

    #[test]
    fn thumb_size_and_position() {
        // Track: 400 px. A quarter of the content is visible.
        let g = geometry(bounds(), state(100, 75, 25)).unwrap();
        assert_eq!(g.track.size.height, px(400.));
        assert_eq!(g.thumb.size.height, px(100.));
        assert_eq!(g.thumb.origin.y, px(302.), "at the bottom");
        assert_eq!(g.thumb.origin.x, px(800. - 6. - 2.));
        let top = geometry(bounds(), state(100, 0, 25)).unwrap();
        assert_eq!(top.thumb.origin.y, px(2.));
        // Huge scrollback keeps a grabbable thumb.
        let big = geometry(bounds(), state(1_000_000, 0, 25)).unwrap();
        assert_eq!(big.thumb.size.height, MIN_THUMB);
    }

    #[test]
    fn dragging_maps_back_to_rows() {
        let s = state(100, 0, 25);
        let g = geometry(bounds(), s).unwrap();
        // Range of the thumb's top: 300 px for 75 rows.
        assert_eq!(g.row_for(px(2.), px(0.), s), 0);
        assert_eq!(g.row_for(px(152.), px(0.), s), 38);
        assert_eq!(g.row_for(px(352.), px(50.), s), 75);
        assert_eq!(g.row_for(px(9999.), px(0.), s), 75);
        assert_eq!(g.row_for(px(-50.), px(0.), s), 0);
    }

    #[test]
    fn hit_strip_and_thumb() {
        let g = geometry(bounds(), state(100, 0, 25)).unwrap();
        assert!(g.hit_test(point(px(795.), px(200.))));
        assert!(!g.hit_test(point(px(786.), px(200.))));
        assert!(g.on_thumb(point(px(795.), px(50.))));
        assert!(!g.on_thumb(point(px(795.), px(200.))));
    }

    #[test]
    fn fades_after_inactivity() {
        let t = Instant::now();
        let mut f = Fade::default();
        assert_eq!(f.opacity(t), 0.);
        f.bump(t);
        assert_eq!(f.opacity(t + HOLD / 2), 1.);
        let mid = f.opacity(t + HOLD + FADE / 2);
        assert!((mid - 0.5).abs() < 0.01);
        assert!(f.fading(t + HOLD + FADE / 2));
        assert_eq!(f.opacity(t + HOLD + FADE), 0.);
        assert!(!f.fading(t + HOLD + FADE));
        f.hovered = true;
        assert_eq!(f.opacity(t + Duration::from_secs(60)), 1.);
    }
}
