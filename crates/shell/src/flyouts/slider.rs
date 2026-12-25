//! Slider input and the handoff between a fast pointer and a slower device.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use glaze_bars::audio::Volume;
use glaze_ui::{HitId, Rect};

use super::Lanes;

/// Keep the track from pointer-down even if a worker changes the layout.
#[derive(Clone, Copy)]
pub(super) struct Drag {
    pub id: HitId,
    left: f32,
    width: f32,
    pub value: f32,
}

impl Drag {
    /// `cap`: `Panel::slider_cap`.
    pub fn start(id: HitId, rect: Rect, cap: f32, scale: f32, x: f32) -> Self {
        // A slider with an icon reserves the first capsule for the glyph.
        // Match the moving edge of the fill, not the full accessibility hit box.
        // Scrolling can clip the hit vertically without changing the painted track.
        let cap = (cap * scale).round().min(rect.width() / 2.0);
        let mut drag = Self {
            id,
            left: rect.left + cap,
            width: (rect.width() - cap).max(1.0),
            value: 0.0,
        };
        drag.update(x);
        drag
    }

    pub fn update(&mut self, x: f32) {
        self.value = ((x - self.left) / self.width).clamp(0.0, 1.0);
    }
}

pub(super) fn level(volume: Volume) -> f32 {
    if volume.muted { 0.0 } else { volume.level }
}

pub(super) fn master(lanes: &mut Lanes, volume: &mut Option<Volume>, value: f32, done: bool) {
    let Some(audio) = lanes.audio() else { return };
    let target = Volume { level: value, muted: false };
    if *volume != Some(target)
        && !audio.set_level(value, volume.is_some_and(|v| v.muted))
    {
        *volume = audio.read();
        return;
    }
    *volume = if done { audio.read().or(Some(target)) } else { Some(target) };
}

/// One queued write plus one in progress, even for slow DDC/CI monitors.
/// A queued job owns the slot, so closing the flyout cannot lose the last sample.
#[derive(Default)]
pub(super) struct Latest<T>(Arc<Mutex<Option<T>>>);

impl<T: Send + 'static> Latest<T> {
    pub fn push(&self, value: T) -> Option<impl FnOnce() -> T + Send + 'static> {
        if self.0.lock().unwrap().replace(value).is_some() {
            return None;
        }
        let slot = self.0.clone();
        Some(move || slot.lock().unwrap().take().expect("one job per filled slot"))
    }
}

/// Only accept a read started after the last edit. A notification burst during a
/// drag schedules one refresh after the final write on the same FIFO lane.
#[derive(Default)]
pub(super) struct Readback {
    dirty: bool,
    pending: Option<u64>,
}

impl Readback {
    pub fn request(&mut self) {
        self.dirty = true;
    }

    pub fn start(&mut self) -> Option<u64> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if !self.dirty || self.pending.is_some() {
            return None;
        }
        self.dirty = false;
        let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
        self.pending = Some(ticket);
        Some(ticket)
    }

    pub fn accept(&mut self, ticket: u64) -> bool {
        if self.pending != Some(ticket) {
            return false;
        }
        self.pending = None;
        !self.dirty
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_tracks_the_painted_edge_and_clamps_when_captured_outside() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let rect = Rect::new(31.0, 5.0, 228.0 * scale, 32.0 * scale);
            let mut drag = Drag::start(1, rect, 28.0, scale, rect.left + 128.0 * scale);
            assert_eq!(drag.value, 0.5);
            drag.update(rect.left - 100.0);
            assert_eq!(drag.value, 0.0);
            drag.update(rect.right + 20.0);
            assert_eq!(drag.value, 1.0);
        }
    }

    #[test]
    fn stalled_worker_skips_superseded_writes_and_keeps_release_after_close() {
        let queue = Latest::default();
        let first = queue.push(1).unwrap();
        assert!(queue.push(22).is_none());
        assert_eq!(first(), 22);
        let last = queue.push(50).unwrap();
        for level in 51..=97 {
            assert!(queue.push(level).is_none());
        }
        drop(queue);
        assert_eq!(last(), 97);
    }

    #[test]
    fn pre_drag_and_previous_panel_replies_never_roll_back_a_new_value() {
        let mut read = Readback::default();
        read.request();
        let initial = read.start().unwrap();
        read.request();
        assert!(read.start().is_none());
        assert!(!read.accept(initial));
        let final_read = read.start().unwrap();
        assert!(!read.accept(initial));
        assert!(read.accept(final_read));
        assert!(read.start().is_none());
    }
}
