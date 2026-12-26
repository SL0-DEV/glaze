//! A bare view above everything else, for processes that aren't one ordinary window: a frozen
//! screen to pick from, a countdown, a card in the corner.
use crate::{Model, host::fit, look};
use anyhow::Result;
use glaze_ui::{
    AnimationFrames, Cursor, Event, Kind, Role, Surface, SurfaceId,
    el::{self, Runtime},
    platform::windows::host as system,
};
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::HWND,
    UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
};

/// Where an overlay goes, in the desktop's own pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub at: (i32, i32),
    pub size: (u32, u32),
    pub scale: f32,
}

/// One such view. The process's loop hands it its own events, then draws it:
/// ```ignore
/// loop {
///     while let Some((id, event)) = next_event() { if id == card.id() { card.handle(&event) } }
///     let wake = card.frame()?;
///     system::wake_at(wake);
///     system::wait();
/// }
/// ```
pub struct Overlay<M: Model> {
    surface: Surface,
    rt: Runtime<M>,
    place: Place,
    started: Instant,
    frames: Option<(AnimationFrames, Instant)>,
    cursor: Cursor,
}

/// How long one frame producer runs before it is renewed, if anything still moves.
const FRAMES: Duration = Duration::from_secs(10);

impl<M: Model> Overlay<M> {
    /// Shows `model` at `place`. With `focus` it takes the keyboard, otherwise it never does,
    /// clicked or not. What the view leaves clear shows the desktop.
    pub fn new(title: &str, focus: bool, mut model: M, place: Place) -> Result<Self> {
        let surface = Surface::new(Kind::Popup { activate: focus }, title, Role::Window)?;
        surface.set_no_activate(!focus);
        fit(&mut model, place.size, place.scale);
        let view = |model: &M| model.view().w_full().h_full();
        let mut rt = Runtime::new(model, view, look::load(None), place.size, place.scale)?;
        rt.set_background(None);
        rt.set_reduced_motion(el::reduced_motion());
        let mut overlay = Self { surface, rt, place, started: Instant::now(), frames: None, cursor: Cursor::Arrow };
        // Drawn while hidden, so it appears finished.
        overlay.rt.present(&mut overlay.surface, place.at)?;
        overlay.surface.show();
        if focus {
            let how = overlay.surface.take_focus();
            log::debug!("{title}: focus {how}");
        }
        Ok(overlay)
    }
    /// Relocate a floating view without losing its input state or animations.
    pub fn place(&mut self, place: Place) -> Result<()> {
        if self.place == place { return Ok(()); }
        if self.place.size != place.size || self.place.scale != place.scale {
            self.rt.set_scale(place.scale);
            self.rt.resize(place.size);
            self.rt.update_instant(|m| { fit(m, place.size, place.scale); });
            self.rt.frame(Duration::ZERO);
        }
        self.place = place;
        self.rt.present(&mut self.surface, place.at)?;
        Ok(())
    }
    /// Let a deliberate click give a floating tool the keyboard, without activating on show.
    pub fn focus_on_click(&self) {
        self.surface.set_no_activate(false);
        self.surface.set_click_activates(vec![glaze_ui::Rect::new(0., 0., 65536., 65536.)]);
    }
    /// Takes the keyboard, also where [`new`](Self::new) left it alone.
    pub fn focus(&self) {
        self.surface.set_no_activate(false);
        // Not within the log line: what is there runs only while such lines are written.
        let how = self.surface.take_focus();
        log::debug!("overlay focus {how}");
    }
    pub fn click_through(&self, through: bool) {
        self.surface.set_click_through(through);
    }
    pub fn visible(&self, show: bool) {
        if show { self.surface.show(); } else { self.surface.hide(); }
    }
    pub fn id(&self) -> SurfaceId {
        self.surface.id()
    }
    pub fn hwnd(&self) -> HWND {
        self.surface.hwnd()
    }
    /// While a button is down the pointer is this view's, also where a quick drag has left it.
    pub fn handle(&mut self, event: &Event) {
        // SAFETY: this thread's own window, and only its own hold is given up.
        unsafe {
            match event {
                Event::Press(..) | Event::DoubleClick(..) => _ = SetCapture(self.hwnd()),
                Event::Release(..) if GetCapture() == self.hwnd() => _ = ReleaseCapture(),
                _ => {}
            }
        }
        match event {
            Event::Key(vk) => self.rt.key_with(*vk, system::modifiers()),
            Event::Invoke(hit) => match self.surface.take_accessibility_action(*hit) {
                Some(action) => {
                    self.rt.accessibility_action(*hit, &action);
                }
                None => self.rt.handle(event),
            },
            _ => {
                self.rt.set_modifiers(system::modifiers());
                self.rt.handle(event);
            }
        }
    }
    /// Changes the state; the view follows with the next [`frame`](Self::frame).
    pub fn update(&mut self, change: impl FnOnce(&mut M)) {
        self.rt.update(change);
    }
    /// Reads or takes something from the state without running the view.
    pub fn touch<R>(&mut self, look: impl FnOnce(&mut M) -> R) -> R {
        self.rt.touch(look)
    }
    /// The pointer's shape over it.
    pub fn cursor(&self) -> Cursor {
        self.cursor
    }
    /// Whether something still moves.
    pub fn animating(&self) -> bool {
        self.rt.animating()
    }
    /// Draws what changed. Returns when it wants to be called again without any event.
    pub fn frame(&mut self) -> Result<Option<Instant>> {
        // Typing in a field goes through Windows' own editor: it follows the focus, and takes back
        // a refused value after.
        self.rt.sync_text_input(&self.surface);
        if self.rt.frame(self.started.elapsed().saturating_sub(self.rt.now())) {
            self.rt.present(&mut self.surface, self.place.at)?;
        }
        self.rt.sync_text_input(&self.surface);
        let cursor = self.rt.cursor();
        if cursor != self.cursor {
            self.surface.set_cursor(cursor);
            self.cursor = cursor;
        }
        if !self.rt.animating() {
            self.frames = None;
        } else if self.frames.as_ref().is_none_or(|(_, since)| since.elapsed() >= FRAMES) {
            self.frames = Some((self.surface.animation_frames(FRAMES), Instant::now()));
        }
        Ok(self.rt.wake_at().map(|at| self.started + at))
    }
}
