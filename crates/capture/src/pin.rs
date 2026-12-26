//! What floats above other windows: a pinned picture, or the live one of a window. And its
//! independently clickable way back from click-through.
use crate::live::{Piece, Screen};
use anyhow::Result;
use glaze_app::{
    Model, Overlay, Place, Window,
    glaze_ui::{
        Button, Cursor, Event, Image, Rgba, Role, ShadowLevel, SurfaceId,
        el::{self, Align, El, Handled, Justify, KeyCode, PointerPhase, token},
        icons::Icon,
        screen_at,
    },
    kit::{Menu, MenuItem},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub enum Action {
    Copy,
    Save,
    Through,
    /// To the window a live picture is of.
    Go,
    Close,
}

pub struct Pin {
    window: Window,
    /// `None`: live, and drawn by the [`Screen`] under this view.
    pub image: Option<Arc<Image>>,
    /// Its size at a zoom of 1.
    shape: (u32, u32),
    zoom: f32,
    limit: f32,
    opacity: f32,
    menu: Option<(f32, f32)>,
    action: Option<Action>,
    shift: (i32, i32),
    note: Option<String>,
    /// The pointer is on it: it has its buttons.
    over: bool,
    corner: Option<Corner>,
}

/// A corner to resize it by: whether it is a right one, and a lower one.
type Corner = (bool, bool);

const PAD: f32 = 18.;
/// How near a corner one resizes, and how far from it the buttons are.
const CORNER: f32 = 12.;
/// How often a live picture looks whether its window is there, and how large.
const FOLLOW: Duration = Duration::from_secs(1);

impl Pin {
    pub fn new(image: Arc<Image>) -> Self {
        Self::of((image.width, image.height), Some(image))
    }
    fn of(shape: (u32, u32), image: Option<Arc<Image>>) -> Self {
        let zoom = (520. / shape.0 as f32).min(360. / shape.1 as f32).min(1.);
        Self {
            image,
            shape,
            zoom,
            limit: 4.,
            window: Window::default(),
            opacity: 1.,
            menu: None,
            action: None,
            shift: (0, 0),
            note: None,
            over: false,
            corner: None,
        }
    }

    /// Bounds a layered window's memory. The actual size may be larger than the display.
    fn at_most(mut self, scale: f32) -> Self {
        self.limit = (4096. / self.shape.0.max(self.shape.1) as f32).clamp(0.02, 4.);
        self.zoom = (self.zoom * scale).min(self.limit);
        self
    }
    /// The view's window: the picture, and room around it for its shadow and its menu.
    fn size(&self, scale: f32) -> (u32, u32) {
        let (w, h) = self.extent();
        let room = (2. * PAD * scale).round() as u32;
        ((w + room).max((250. * scale) as u32), (h + room).max((248. * scale) as u32))
    }
    /// The picture as large as it is shown.
    fn extent(&self) -> (u32, u32) {
        let length = |n: u32| (n as f32 * self.zoom).round().max(1.) as u32;
        (length(self.shape.0), length(self.shape.1))
    }
    /// Where the picture is in its window.
    fn inset(&self, scale: f32) -> (i32, i32) {
        let ((w, h), (pw, ph)) = (self.size(scale), self.extent());
        ((w - pw) as i32 / 2, (h - ph) as i32 / 2)
    }
    fn zoomed(&self, zoom: f32) -> f32 {
        let least = 40. / self.shape.0.max(self.shape.1) as f32;
        zoom.clamp(least.min(self.limit), self.limit)
    }
    /// The corner of the picture at `(x, y)` of its window.
    fn corner(&self, (x, y): (i32, i32), scale: f32) -> Option<Corner> {
        let ((l, t), (w, h)) = (self.inset(scale), self.extent());
        let near = (CORNER * scale) as i32;
        let side = |at: i32, start: i32, long: u32| match (at - start, start + long as i32 - at) {
            (_, far) if far < near => Some(true),
            (close, _) if close < near => Some(false),
            _ => None,
        };
        Some((side(x, l, w)?, side(y, t, h)?))
    }
}

impl Model for Pin {
    type Message = ();
    fn message(&mut self, _: ()) {}
    fn window(&mut self) -> &mut Window {
        &mut self.window
    }
    fn view(&self) -> El<Self> {
        let act = |title, glyph, action| {
            MenuItem::new(title)
                .icon(glyph)
                .on_press(move |p: &mut Pin| p.action = Some(action))
        };
        let live = self.image.is_none();
        let menu = Menu::new();
        let menu = if live {
            menu.item(act("Go to the window", Icon::Window, Action::Go))
        } else {
            menu.item(act("Copy", Icon::Copy, Action::Copy)).item(act("Save a copy", Icon::Download, Action::Save))
        };
        let menu = menu
            .item(
                MenuItem::new("Actual size")
                    .icon(Icon::Resize)
                    .on_press(|p: &mut Pin| p.zoom = p.limit.min(1.)),
            )
            .item(act("Click through", Icon::Pointer, Action::Through))
            .item(act("Close", Icon::Close, Action::Close).shortcut("Esc"))
            .on_dismiss(|p: &mut Pin| p.menu = None);
        let scale = self.window.scale().max(1.);
        let (width, height) = self.window.size();
        let w = self.shape.0 as f32 * self.zoom / scale;
        let h = self.shape.1 as f32 * self.zoom / scale;
        let (left, top) = ((width - w) / 2., (height - h) / 2.);
        let button = |glyph, label: &'static str, x, action| {
            el::row()
                .key(label)
                .absolute(x, top + CORNER)
                .size(28.)
                .radius(14.)
                .align(Align::Center)
                .justify(Justify::Center)
                .fill(Rgba::new(0., 0., 0., 0.6))
                .role(Role::Button)
                .label(label)
                .tooltip(label)
                .on_press(move |p: &mut Pin| p.action = Some(action))
                .child(el::icon(glyph).size(14.).color(Rgba::new(1., 1., 1., 1.)))
        };
        let buttons = self.over && self.menu.is_none() && w >= 96. && h >= 56.;
        // The live picture is under this view, which only has to be there for the pointer. Windows
        // gives it its shadow.
        let picture = match &self.image {
            Some(image) => el::image(image.clone()).opacity(self.opacity).shadow_level(ShadowLevel::Raised),
            None => el::paint(|f, rect, _| f.fill(rect, 0., Rgba::new(0., 0., 0., 2. / 255.))),
        };
        el::el()
            .on_key(|p: &mut Pin, k, _| {
                match k {
                    KeyCode::ESCAPE if p.menu.is_none() => p.action = Some(Action::Close),
                    KeyCode::ENTER if p.menu.is_none() && p.image.is_none() => p.action = Some(Action::Go),
                    KeyCode::LEFT => p.shift.0 -= 1,
                    KeyCode::RIGHT => p.shift.0 += 1,
                    KeyCode::UP => p.shift.1 -= 1,
                    KeyCode::DOWN => p.shift.1 += 1,
                    _ => return Handled::No,
                }
                Handled::Yes
            })
            .child(
                picture
                    .key("pin")
                    .w(w)
                    .h(h)
                    .absolute(left, top)
                    .cursor(match self.corner {
                        Some((right, lower)) if right == lower => Cursor::Resize,
                        Some(_) => Cursor::ResizeRising,
                        None => Cursor::Move,
                    })
                    .tooltip("Drag to move · Wheel or a corner to resize · Ctrl+wheel for opacity")
                    .on_pointer(|p: &mut Pin, e, _| {
                        if e.phase != PointerPhase::Down {
                            return false;
                        }
                        match e.button {
                            Button::Middle => p.action = Some(Action::Close),
                            Button::Right => p.menu = Some((e.at.x, e.at.y)),
                            Button::Left if e.clicks == 2 && p.image.is_none() => p.action = Some(Action::Go),
                            _ => return false,
                        }
                        true
                    })
                    .on_context_menu(|p, x, y| p.menu = Some((x, y)))
                    .on_wheel(|p, e, _| {
                        if e.mods.ctrl {
                            p.opacity = (p.opacity + e.delta * 0.08).clamp(0.12, 1.);
                        } else {
                            p.zoom = p.zoomed(p.zoom * 1.12_f32.powf(e.delta));
                        }
                        true
                    }),
            )
            .children(buttons.then(|| button(Icon::Close, "Close", left + CORNER, Action::Close)))
            .children((buttons && live).then(|| button(Icon::External, "Go to the window", left + w - CORNER - 28., Action::Go)))
            .overlay(self.menu.map(|(x, y)| menu.overlay().at(x, y)))
            .children(self.note.as_ref().map(|line| {
                el::text(line.clone())
                    .absolute(18., 18.)
                    .color(token::LABEL)
                    .fill(token::SURFACE)
                    .pad(8.)
                    .radius(8.)
                    .on_timeout(std::time::Duration::from_secs(4), |p: &mut Pin| p.note = None)
            }))
    }
}

#[derive(Default)]
struct Restore(Window, bool);
impl Model for Restore {
    type Message = ();
    fn message(&mut self, _: ()) {}
    fn window(&mut self) -> &mut Window {
        &mut self.0
    }
    fn view(&self) -> El<Self> {
        let white = Rgba::new(1., 1., 1., 1.);
        el::row()
            .key("unlock")
            .radius(14.)
            .align(Align::Center)
            .justify(Justify::Center)
            .gap(6.)
            .fill(Rgba::new(0., 0., 0., 0.6))
            .role(Role::Button)
            .label("Unlock: clicks no longer go through")
            .on_press(|m: &mut Self| m.1 = true)
            .child(el::icon(Icon::Lock).size(14.).color(white))
            .child(el::text("Unlock").color(white))
    }
}

enum Grab {
    /// By this point of its window.
    Move(i32, i32),
    /// By a corner; the one across stays here.
    Size(Corner, (i32, i32)),
}

pub struct Floating {
    pub id: usize,
    pub pane: Overlay<Pin>,
    restore: Option<Overlay<Restore>>,
    place: Place,
    grab: Option<Grab>,
    live: Option<(Screen, Instant)>,
    pub busy: bool,
    pub closed: bool,
}

impl Floating {
    pub fn new(id: usize, image: Arc<Image>, mut place: Place) -> Result<Self> {
        let pin = Pin::new(image).at_most(place.scale);
        let (l, t, r, b) = screen_at(place.at.0, place.at.1).work;
        place.size = pin.size(place.scale);
        place.at = ((l + r - place.size.0 as i32) / 2, (t + b - place.size.1 as i32) / 2);
        Self::open(id, "Pinned picture", pin, None, place)
    }
    /// The live picture of `piece`, in the lower right corner of the display its window is on.
    /// `before`: how many float already; each goes a little further in.
    pub fn live(id: usize, piece: Piece, before: usize) -> Result<Self> {
        let screen = Screen::new(piece)?;
        let (x, y) = piece.at().unwrap_or_default();
        let display = screen_at(x, y);
        let ((_, _, r, b), scale) = (display.work, display.dpi as f32 / 96.);
        let pin = Pin::of(screen.size(), None).at_most(scale);
        let size = pin.size(scale);
        let away = (28. * scale * before as f32) as i32;
        let place = Place { at: (r - size.0 as i32 - away, b - size.1 as i32 - away), size, scale };
        Self::open(id, "Live window", pin, Some(screen), place)
    }
    fn open(id: usize, title: &str, pin: Pin, screen: Option<Screen>, place: Place) -> Result<Self> {
        let pane = Overlay::new(title, false, pin, place)?;
        pane.focus_on_click();
        let mut floating = Self {
            id,
            pane,
            place,
            restore: None,
            grab: None,
            live: screen.map(|screen| (screen, Instant::now() + FOLLOW)),
            busy: false,
            closed: false,
        };
        floating.under();
        floating.visible(true);
        Ok(floating)
    }
    /// The live picture goes where its view is.
    fn under(&mut self) {
        let Some((screen, _)) = &mut self.live else { return };
        let ((x, y), scale) = (self.place.at, self.place.scale);
        let ((dx, dy), (w, h), opacity) = self.pane.touch(|p| (p.inset(scale), p.extent(), p.opacity));
        screen.place((x + dx, y + dy), (w as i32, h as i32), opacity, self.pane.hwnd());
    }
    pub fn visible(&self, on: bool) {
        self.pane.visible(on && !self.closed);
        if let Some((screen, _)) = &self.live {
            screen.show(on && !self.closed);
        }
        if let Some(r) = &self.restore {
            r.visible(on && !self.closed);
        }
    }
    pub fn input(&mut self, id: SurfaceId, event: &Event) {
        if let Some(r) = &mut self.restore
            && r.id() == id
        {
            r.handle(event);
        }
        if id != self.pane.id() {
            return;
        }
        match event {
            Event::Press(p, Button::Left) if self.pane.touch(|p| p.menu.is_none()) => {
                let (at, scale) = ((p.screen.0 - self.place.at.0, p.screen.1 - self.place.at.1), self.place.scale);
                let (corner, (dx, dy), (w, h)) = self.pane.touch(|p| (p.corner(at, scale), p.inset(scale), p.extent()));
                self.grab = Some(match corner {
                    Some((right, lower)) => Grab::Size((right, lower), (
                        self.place.at.0 + dx + if right { 0 } else { w as i32 },
                        self.place.at.1 + dy + if lower { 0 } else { h as i32 },
                    )),
                    None => Grab::Move(at.0, at.1),
                });
                if let Some((screen, _)) = &mut self.live {
                    screen.stir();
                }
            }
            Event::Move(p) => match self.grab {
                Some(Grab::Move(x, y)) => self.place.at = (p.screen.0 - x, p.screen.1 - y),
                Some(Grab::Size(corner, still)) => self.stretch(corner, still, p.screen),
                None => {
                    let (at, scale) = ((p.screen.0 - self.place.at.0, p.screen.1 - self.place.at.1), self.place.scale);
                    let corner = self.pane.touch(|p| p.corner(at, scale));
                    if self.pane.touch(|p| !p.over || p.corner != corner) {
                        self.pane.update(|p| (p.over, p.corner) = (true, corner));
                    }
                }
            },
            // Its menu wants Escape and the arrows.
            Event::Press(_, Button::Right) => self.pane.focus(),
            Event::Leave if self.pane.touch(|p| p.over) => self.pane.update(|p| (p.over, p.corner) = (false, None)),
            Event::Release(..) | Event::CaptureLost => self.grab = None,
            Event::Close => self.closed = true,
            _ => {}
        }
        self.pane.handle(event);
    }
    /// As large as the pointer at `to` makes it, with the corner across still.
    fn stretch(&mut self, (right, lower): Corner, still: (i32, i32), to: (i32, i32)) {
        let (w, h) = self.pane.touch(|p| p.shape);
        let zoom = ((to.0 - still.0).abs() as f32 / w as f32).max((to.1 - still.1).abs() as f32 / h as f32);
        self.pane.update(|p| p.zoom = p.zoomed(zoom));
        let scale = self.place.scale;
        let (size, (dx, dy), (w, h)) = self.pane.touch(|p| (p.size(scale), p.inset(scale), p.extent()));
        self.place.size = size;
        self.place.at = (
            still.0 - dx - if right { 0 } else { w as i32 },
            still.1 - dy - if lower { 0 } else { h as i32 },
        );
    }
    pub fn say(&mut self, line: String) {
        self.pane.update(|p| p.note = Some(line));
        self.busy = false;
    }
    pub fn frame(&mut self) -> Result<(Option<Instant>, Option<Action>)> {
        let mut wake = self.pane.frame()?;
        if let Some(r) = &mut self.restore {
            wake = r.frame()?.into_iter().chain(wake).min();
            if r.touch(|p| p.1) {
                self.pane.click_through(false);
                self.restore = None;
            }
        }
        if let Some((screen, next)) = &mut self.live {
            if *next <= Instant::now() {
                *next = Instant::now() + FOLLOW;
                if !screen.follow() {
                    self.closed = true;
                }
                let shape = screen.size();
                if self.pane.touch(|p| p.shape != shape) {
                    self.pane.update(|p| p.shape = shape);
                }
            }
            wake = Some(wake.map_or(*next, |at| at.min(*next)));
        }
        let (x, y) = self.place.at;
        let (w, h) = self.place.size;
        let (l, t, r, b) = screen_at(x + w as i32 / 2, y + h as i32 / 2).work;
        let scale = self.place.scale;
        let (size, shift, action) = self
            .pane
            .touch(|p| (p.size(scale), std::mem::take(&mut p.shift), p.action.take()));
        let axis = |pos: i32, old: u32, new: u32, by: i32, start: i32, end: i32| {
            let far = end - new as i32;
            (pos + (old as i32 - new as i32) / 2 + by).clamp(start.min(far), start.max(far))
        };
        self.place.at = (axis(x, w, size.0, shift.0, l, r), axis(y, h, size.1, shift.1, t, b));
        self.place.size = size;
        self.pane.place(self.place)?;
        self.under();
        match action {
            Some(Action::Go) => {
                if let Some((screen, _)) = &self.live {
                    screen.go();
                }
            }
            Some(Action::Close) => {
                self.closed = true;
                self.visible(false);
            }
            Some(Action::Through) => {
                let place = Place {
                    at: (self.place.at.0.max(l) + 12, self.place.at.1.max(t) + 12),
                    size: ((88. * scale) as u32, (28. * scale) as u32),
                    scale,
                };
                self.restore = Some(Overlay::new("Unlock picture", false, Restore::default(), place)?);
                self.pane.click_through(true);
            }
            _ if !self.busy => return Ok((wake, action)),
            _ => {}
        }
        Ok((wake, None))
    }
}

#[test]
fn the_pin_preserves_shape_and_keyboard_nudges_by_one_pixel() -> Result<()> {
    use glaze_app::glaze_ui::{Scheme, el::Runtime};
    use std::time::Duration;
    let pin = Pin::new(Arc::new(Image {
        width: 480,
        height: 270,
        pixels: vec![255; 480 * 270 * 4],
    }));
    let size = pin.size(1.);
    let mut rt = Runtime::new(
        pin,
        |p| p.view().w_full().h_full(),
        glaze_app::look::load(Some(Scheme::Light)),
        size,
        1.,
    )?;
    rt.frame(Duration::ZERO);
    rt.key(KeyCode::RIGHT.0);
    rt.frame(Duration::ZERO);
    assert_eq!(rt.state().shift, (1, 0));
    let (w, h) = rt.state().size(1.);
    assert_eq!((w - 36, h - 36), (480, 270));
    Ok(())
}
