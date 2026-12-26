//! A live picture of another window in one of ours. Windows draws it, without us.

use glaze_config::tiling::Rect;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::*;

pub struct Picture(isize);

impl Picture {
    /// Of `source` in our window `on`, over the pictures that were there before.
    pub fn of(source: HWND, on: HWND) -> Option<Self> {
        // SAFETY: let go once, in `drop`.
        unsafe { DwmRegisterThumbnail(on, source) }.ok().map(Self)
    }

    /// Shows the part `from` of the window at `at`, as far as that is on `display`, which our window
    /// covers.
    pub fn show(&self, at: Rect, from: Rect, display: Rect, opacity: u8) {
        let cut = cut(at, from, display);
        let native = |r: Rect| {
            let [left, top, right, bottom] = [r.x, r.y, r.x + r.w, r.y + r.h].map(|v| v.round() as i32);
            RECT { left, top, right, bottom }
        };
        let (to, from) = cut.map_or(Default::default(), |(to, from)| (native(to), native(from)));
        let properties = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_VISIBLE
                | DWM_TNP_RECTDESTINATION
                | DWM_TNP_RECTSOURCE
                | DWM_TNP_OPACITY
                | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: to,
            rcSource: from,
            opacity,
            fVisible: (opacity > 0 && to.right > to.left && to.bottom > to.top).into(),
            fSourceClientAreaOnly: false.into(),
        };
        // SAFETY: a thumbnail of ours.
        let _ = unsafe { DwmUpdateThumbnailProperties(self.0, &properties) };
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: ours, and let go only here.
        let _ = unsafe { DwmUnregisterThumbnail(self.0) };
    }
}

/// The part of a picture at `at` that is on `display`, seen from there, and the part of what is
/// in it, `from`, that belongs in that.
fn cut(at: Rect, from: Rect, display: Rect) -> Option<(Rect, Rect)> {
    let (x, y) = (at.x.max(display.x), at.y.max(display.y));
    let (right, bottom) = ((at.x + at.w).min(display.x + display.w), (at.y + at.h).min(display.y + display.h));
    (right > x && bottom > y).then(|| {
        let (w, h) = (right - x, bottom - y);
        let (across, down) = (from.w / at.w, from.h / at.h);
        let of = Rect { x: from.x + (x - at.x) * across, y: from.y + (y - at.y) * down, w: w * across, h: h * down };
        (Rect { x: x - display.x, y: y - display.y, w, h }, of)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn at(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn a_picture_is_cut_at_the_edge_of_its_display_and_not_squeezed() {
        let display = at(1000.0, 0.0, 600.0, 1000.0);
        let (to, from) = cut(at(1300.0, 100.0, 800.0, 400.0), at(7.0, 0.0, 800.0, 400.0), display).unwrap();
        assert_eq!(to, at(300.0, 100.0, 300.0, 400.0));
        assert_eq!(from, at(7.0, 0.0, 300.0, 400.0));
        let (to, from) = cut(at(900.0, 100.0, 800.0, 400.0), at(7.0, 0.0, 1600.0, 800.0), display).unwrap();
        assert_eq!(to, at(0.0, 100.0, 600.0, 400.0));
        assert_eq!(from, at(207.0, 0.0, 1200.0, 800.0));
        assert!(cut(at(100.0, 100.0, 800.0, 400.0), at(7.0, 0.0, 800.0, 400.0), display).is_none());
    }
}
