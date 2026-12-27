//! The frozen screen: drag for an area, click for the window under the pointer, or use the bar.
//! One of these covers each display; they share one session.
use glaze_app::{
    Model, Window,
    glaze_ui::{
        Cursor, Image, Op, Point, Rect, Rgba, Role, ShadowLevel, TextRole,
        el::{self, Align, El, Handled, KeyCode, PointerEvent, PointerPhase, Tx, el, row, text, token},
        icons::{Icon, IconPath},
    },
    kit::{Menu, MenuItem},
    ocr::Word,
    parts,
};
use glaze_config::RecordingConfig;
use std::{cell::RefCell, rc::Rc, sync::Arc};

use crate::{screen::Display, sketch::{Leave, Sketch}};

/// Seconds to wait before freezing the screen again, for menus that close when clicked away from.
const DELAYS: [u8; 3] = [3, 5, 10];
/// Less than this and the hand slipped: it was a click.
const SLIP: f32 = 5.0;

/// How a session ends, or starts over.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Choice {
    /// Part of a display, in its device pixels.
    Area(usize, Rect),
    Everything,
    Colour([u8; 4], bool),
    Repeat,
    /// Freeze the screen again after this many seconds.
    Later(u8),
    /// Freeze it again now, with or without the pointer.
    Pointer(bool),
    /// Open live Transparency Board on this display.
    Board(usize),
    Cancel,
}

/// What is made of the chosen part.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Picture,
    Video,
    /// Its words, copied.
    Text,
    /// All of a page, by scrolling down it.
    Scroll,
    /// A window, or a piece of one, kept on top as a live picture.
    Live,
    /// Live transparent drawing overlay over the desktop.
    Board,
}

impl Mode {
    /// It wants a window, not the whole display.
    fn of_window(self) -> bool {
        matches!(self, Self::Scroll | Self::Live)
    }
}

/// A menu of the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opened {
    Later,
    Size,
}

/// What the displays' pickers share.
#[derive(Default)]
pub struct Session {
    pub choice: Option<Choice>,
    /// The display the pointer is on: it has the bar.
    pub here: usize,
    pub with_pointer: bool,
    pub mode: Mode,
    /// The words on each display, once they are read: asked for with the first look for text.
    pub words: Vec<Option<Vec<Word>>>,
    /// Glaze's own reader is on its way, this many percent of it are here.
    pub getting: Option<u8>,
    /// Draw on a picture before it is kept, and the display where that goes on.
    pub markup: bool,
    pub sketching: Option<usize>,
    pub marks: Vec<glaze_app::marks::Mark>,
    /// Only a color is wanted: no bar and no areas, the magnifier follows the pointer.
    pub color: bool,
    pub recording: RecordingConfig,
    pub window: Option<isize>,
    pub displays: usize,
    pub repeat: bool,
    pub preset: usize,
}

impl Session {
    /// The words of a display with their middle in `area`: what a selection there copies.
    pub fn taken(&self, display: usize, area: Rect) -> Vec<Word> {
        let words = self.words.get(display).and_then(Option::as_ref).filter(|_| self.mode == Mode::Text);
        let inside = |word: &&Word| area.contains(word.bounds.center());
        words.map(|words| words.iter().filter(inside).cloned().collect()).unwrap_or_default()
    }
}

/// The lines words stand in, as the places they take, with some air around them.
fn lines(words: &[Word], air: f32) -> Vec<Rect> {
    let mut lines: Vec<(usize, Rect)> = Vec::new();
    for word in words {
        match lines.last_mut() {
            Some((line, rect)) if *line == word.line => *rect = rect.union(word.bounds),
            _ => lines.push((word.line, word.bounds)),
        }
    }
    lines.into_iter().map(|(_, rect)| rect.inflate(air)).collect()
}

pub struct Picker {
    window: Window,
    session: Rc<RefCell<Session>>,
    index: usize,
    display: Rc<Display>,
    /// The pointer, and where a press began, in device pixels.
    at: Option<Point>,
    pressed: Option<Point>,
    adjusted: Option<Rect>,
    pub space: bool,
    menu: Option<Opened>,
    pub sketch: Option<Sketch>,
}

impl Picker {
    /// `pointer` is where it is on the desktop, for the display it is on.
    pub fn new(session: Rc<RefCell<Session>>, index: usize, display: Rc<Display>, pointer: Option<(i32, i32)>) -> Self {
        let at = pointer.map(|(x, y)| Point::new((x - display.at.0) as f32, (y - display.at.1) as f32));
        Self {
            window: Window::default(),
            session,
            index,
            display,
            at,
            pressed: None,
            adjusted: None,
            space: false,
            menu: None,
            sketch: None,
        }
    }
    /// The pointer is on another display now.
    pub fn left(&mut self) {
        (self.at, self.pressed) = (None, None);
    }
    /// The area being dragged out, once it is more than a slip.
    fn dragged(&self) -> Option<Rect> {
        if let Some(rect) = self.adjusted {
            return Some(rect);
        }
        let (from, to) = (self.pressed?, self.at?);
        let preset = self.session.borrow().preset;
        let (width, height) = self.display.size();
        if preset < 4 && (to.x - from.x).hypot(to.y - from.y) < SLIP * self.display.scale {
            return None;
        }
        let raw = area(from, to, self.display.size());
        let (w, h) = match preset {
            1..=3 => {
                let ratio = [1., 1., 4. / 3., 16. / 9.][preset];
                let w = raw.width().min(raw.height() * ratio);
                (w.round().max(1.), (w / ratio).round().max(1.))
            }
            4 => (640., 480.),
            5 => (1280., 720.),
            6 => (1920., 1080.),
            _ => return Some(raw),
        };
        if w > width || h > height {
            return Some(raw);
        }
        let x = if preset >= 4 {
            to.x - w / 2.
        } else if to.x < from.x {
            raw.right - w
        } else {
            raw.left
        };
        let y = if preset >= 4 {
            to.y - h / 2.
        } else if to.y < from.y {
            raw.bottom - h
        } else {
            raw.top
        };
        Some(placed(
            Rect::new(x.round(), y.round(), w, h),
            0.,
            0.,
            false,
            self.display.size(),
        ))
    }
    /// The line of words under the pointer where words are wanted, else the window, or the display
    /// when there is none.
    fn under(&self) -> Option<Rect> {
        let at = self.at?;
        if let Some(line) = self.lines().into_iter().find(|line| line.contains(at)) {
            return Some(line);
        }
        let window = self
            .display
            .windows
            .iter()
            .find(|(w, _)| w.contains(at))
            .map(|(w, _)| *w);
        Some(window.unwrap_or(self.display.whole()))
    }
    /// Every line of words on this display, while words are wanted.
    fn lines(&self) -> Vec<Rect> {
        let session = self.session.borrow();
        let words = session.words.get(self.index).and_then(Option::as_ref);
        words.filter(|_| session.mode == Mode::Text).map_or_else(Vec::new, |words| lines(words, 3.0 * self.display.scale))
    }
    fn colour(&self) -> Option<[u8; 4]> {
        let at = self.at?;
        let image = &self.display.image;
        Some(image.pixel((at.x as u32).min(image.width - 1), (at.y as u32).min(image.height - 1)))
    }
    pub fn choose(&mut self, choice: Choice) {
        let mut session = self.session.borrow_mut();
        match choice {
            Choice::Area(index, area)
                if session.markup
                    && session.mode == Mode::Picture
                    && index == self.index
                    && self.sketch.is_none() =>
            {
                session.sketching = Some(index);
                self.sketch = Some(Sketch::new(area, self.display.size(), self.display.scale));
                (self.pressed, self.adjusted) = (None, None);
            }
            _ => session.choice = Some(choice),
        }
    }
    /// Changes the marks being drawn.
    pub fn sketching(&mut self, change: impl FnOnce(&mut Sketch)) {
        if let Some(sketch) = &mut self.sketch {
            change(sketch);
        }
    }
    /// Ends the drawing: on to what becomes of the capture, or back to choosing an area.
    pub fn leave(&mut self, how: Leave) {
        let Some(sketch) = self.sketch.take() else { return };
        let mut session = self.session.borrow_mut();
        session.sketching = None;
        if how == Leave::Done {
            session.choice = Some(Choice::Area(self.index, sketch.area));
            session.marks = sketch.finish();
        }
    }
    /// Another thing to make of it. Its key again goes back to a picture.
    fn mode(&self, mode: Mode, again: bool) {
        let mut session = self.session.borrow_mut();
        session.mode = if again && session.mode == mode { Mode::Picture } else { mode };
    }
    /// Turns something of the recording on or off.
    fn flip(&self, option: fn(&mut RecordingConfig) -> &mut bool) {
        let on = &mut self.session.borrow_mut().recording;
        *option(on) = !*option(on);
    }
    /// Whether pictures are drawn on first. Asked for while something else is made: a picture is.
    fn mark_up(&self) {
        let mut session = self.session.borrow_mut();
        session.markup = session.mode != Mode::Picture || !session.markup;
        session.mode = Mode::Picture;
    }
    fn whole(&self) -> Choice {
        Choice::Area(self.index, self.display.whole())
    }
}

fn placed(rect: Rect, dx: f32, dy: f32, resize: bool, (w, h): (f32, f32)) -> Rect {
    let axis = |start: f32, len: f32, by: f32, limit: f32| {
        if resize {
            (start, (len + by).clamp(1., (limit - start).max(1.)))
        } else {
            ((start + by).clamp(0., (limit - len).max(0.)).round(), len.min(limit))
        }
    };
    let ((x, w), (y, h)) = (
        axis(rect.left, rect.width(), dx, w),
        axis(rect.top, rect.height(), dy, h),
    );
    Rect::new(x, y, w, h)
}

pub fn colour_text([b, g, r, _]: [u8; 4], rgb: bool) -> String {
    if rgb {
        format!("rgb({r}, {g}, {b})")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}")
    }
}

/// The whole pixels two corners span, both included, inside the display.
fn area(a: Point, b: Point, (w, h): (f32, f32)) -> Rect {
    let axis = |a: f32, b: f32, limit: f32| {
        let (low, high) = (a.min(b).floor().max(0.0), (a.max(b).floor() + 1.0).min(limit));
        (low, (high - low).max(1.0))
    };
    let ((x, w), (y, h)) = (axis(a.x, b.x, w), axis(a.y, b.y, h));
    Rect::new(x, y, w, h)
}

impl Model for Picker {
    type Message = ();
    fn window(&mut self) -> &mut Window {
        &mut self.window
    }
    fn message(&mut self, (): ()) {}

    fn view(&self) -> El<Self> {
        let color = self.session.borrow().color;
        let sketch = self.sketch.as_ref();
        let dragged = sketch.map(|s| s.area).or_else(|| self.dragged().filter(|_| !color));
        let bright = dragged.or_else(|| self.under().filter(|_| self.pressed.is_none()));
        let picture = self.display.image.clone();
        let words = self.session.borrow().mode == Mode::Text;
        let (scale, at) = (self.display.scale, self.at.filter(|_| sketch.is_none() && (color || dragged.is_some() && !words)));
        // What can be copied stands out, and what will be is marked.
        let readable = self.lines();
        let taken = bright.map(|area| self.session.borrow().taken(self.index, area)).unwrap_or_default();
        let (count, taken) = (taken.len(), lines(&taken, 2.0 * scale));
        let zoomed = at.map(|at| Arc::new(magnified(&picture, at, (TIMES * scale).round() as u32)));
        let marks = sketch.map(|s| s.draw(&picture)).unwrap_or_default();
        let selection = sketch.and_then(Sketch::selection_overlay);
        let mut root = el()
            .key("screen")
            .w_full()
            .h_full()
            .cursor(sketch.map_or(Cursor::Crosshair, Sketch::cursor))
            .on_pointer(pointer)
            .on_wheel(|m: &mut Self, e, _| m.sketch.as_mut().is_some_and(|s| s.wheel(e.delta)))
            .on_key(keys)
            .child(
                el::paint(move |f, rect, _| {
                    f.push(Op::Image {
                        rect,
                        image: picture.clone(),
                        opacity: 1.0,
                        source: None,
                    });
                    // Dimming the screen would hide the colors being chosen from.
                    if color {
                        return;
                    }
                    f.push(Op::Fill {
                        rect,
                        radius: 0.0,
                        color: Rgba::new(0.0, 0.0, 0.0, 0.42),
                    });
                    for line in &readable {
                        let part = line.intersect(rect);
                        f.push(Op::Image { rect: part, image: picture.clone(), opacity: 1.0, source: Some(part) });
                    }
                    let Some(area) = bright else { return };
                    // The chosen part on top as it is, so only its own pixels change as it grows.
                    f.push(Op::Image {
                        rect: area,
                        image: picture.clone(),
                        opacity: 1.0,
                        source: Some(area),
                    });
                    for line in &taken {
                        let color = f.theme.color.accent.with_alpha(0.38);
                        f.push(Op::Fill { rect: *line, radius: 3.0 * scale, color });
                    }
                    // A line of words is marked, not framed.
                    if readable.contains(&area) {
                        return;
                    }
                    let line = (1.5 * scale).round().max(1.0);
                    let edge = area.inflate(line / 2.0).intersect(rect.inflate(-line / 2.0));
                    f.push(Op::Stroke {
                        rect: edge,
                        radius: 0.0,
                        width: line,
                        color: Rgba::new(1.0, 1.0, 1.0, 0.95),
                    });
                    for op in &marks {
                        f.push(op.clone());
                    }
                    if let Some(sel) = &selection {
                        let paper = glaze_app::marks::Paper {
                            picture: &picture,
                            full: sel.screen,
                            origin: Point::new(0.0, 0.0),
                            k: 1.0,
                        };
                        let mut sel_ops = Vec::new();
                        sel.mark.draw_selection(
                            &mut sel_ops,
                            &paper,
                            sel.scale,
                            f.theme.color.accent,
                            Rgba::new(1.0, 1.0, 1.0, 1.0),
                            sel.active_handle,
                        );
                        f.push(Op::Clipped {
                            rect: sel.area.inflate(10.0 * sel.scale),
                            ops: sel_ops.into(),
                        });
                    }
                })
                .absolute(0.0, 0.0)
                .w_full()
                .h_full(),
            );
        if let Some(area) = dragged.filter(|_| sketch.is_none_or(Sketch::resizing)) {
            let label = match count {
                0 => format!("{} × {}", area.width(), area.height()),
                words => parts::counted(words, "word", "words"),
            };
            root = root.child(badge(label, area, scale, self.display.size()));
        }
        if let (Some(at), Some(image)) = (at, zoomed) {
            root = root.child(loupe(
                at,
                image,
                scale,
                self.display.size(),
                colour_text(self.colour().unwrap(), false),
            ));
        }
        if let Some(sketch) = sketch {
            return root.children(sketch.typing()).children((!sketch.resizing()).then(|| sketch.bar()));
        }
        let session = self.session.borrow();
        if session.here == self.index && session.sketching.is_none() && self.pressed.is_none() && !color {
            let logical_w = if self.window.size().0 > 0.0 {
                self.window.size().0
            } else {
                self.display.size().0 / scale
            };
            root = root.child(bar(&session, logical_w, self.menu, self.display.size()));
        }
        root
    }
}

/// "640 × 360" by the area's corner, inside the display.
fn badge(label: String, area: Rect, scale: f32, (w, h): (f32, f32)) -> El<Picker> {
    let (width, height) = (label.chars().count() as f32 * 7.6 + 20.0, 26.0);
    let x = (area.left / scale).min(w / scale - width - 8.0).max(8.0);
    let below = area.bottom / scale + 8.0;
    let y = if below + height + 8.0 <= h / scale {
        below
    } else {
        (area.bottom / scale - height - 8.0).max(8.0)
    };
    row()
        .absolute(x, y)
        .w(width)
        .h(height)
        .radius(7.0)
        .align(Align::Center)
        .justify(el::Justify::Center)
        .fill(Rgba::new(0.08, 0.08, 0.09, 0.92))
        .child(text(label).font(TextRole::Callout).color(Rgba::new(1.0, 1.0, 1.0, 1.0)))
}

/// The magnifier shows this many pixels each way, each this many design pixels large.
const SEEN: u32 = 15;
const TIMES: f32 = 8.0;

/// The pixels around the pointer, each a clear square `times` across.
fn magnified(picture: &Image, at: Point, times: u32) -> Image {
    let side = SEEN * times;
    let half = i64::from(SEEN / 2);
    let mut pixels = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let from = (
                at.x as i64 + i64::from(x / times) - half,
                at.y as i64 + i64::from(y / times) - half,
            );
            let inside =
                (0..i64::from(picture.width)).contains(&from.0) && (0..i64::from(picture.height)).contains(&from.1);
            pixels.extend(if inside {
                picture.pixel(from.0 as u32, from.1 as u32)
            } else {
                [20, 20, 20, 255]
            });
        }
    }
    Image {
        width: side,
        height: side,
        pixels,
    }
}

/// A close look at the corner being placed.
fn loupe(at: Point, image: Arc<Image>, scale: f32, (w, h): (f32, f32), colour: String) -> El<Picker> {
    let side = image.width as f32 / scale;
    let gap = 22.0;
    let place = |at: f32, limit: f32| {
        let after = at / scale + gap;
        if after + side + 40.0 <= limit / scale {
            after
        } else {
            at / scale - gap - side
        }
    };
    let one = side / SEEN as f32;
    let middle = side / 2.0 - one / 2.0;
    el().absolute(place(at.x, w), place(at.y, h))
        .size(side)
        .radius(10.0)
        .shadow_level(ShadowLevel::Raised)
        .child(el::image(image).size(side).radius(10.0).absolute(0.0, 0.0))
        .child(
            el().size(side)
                .radius(10.0)
                .absolute(0.0, 0.0)
                .border(1.5, Rgba::new(1.0, 1.0, 1.0, 0.9)),
        )
        .child(
            text(colour)
                .font(TextRole::Callout)
                .color(token::LABEL)
                .fill(token::SURFACE)
                .absolute(23., side + 3.)
                .pad(5.)
                .radius(6.),
        )
        .child(
            el().absolute(middle, middle)
                .size(one)
                .border(1.0, Rgba::new(1.0, 0.25, 0.25, 1.0)),
        )
}

pub const TEXT: Icon = Icon::Path(&IconPath {
    name: "scan-text",
    d: "M3 7V5a2 2 0 0 1 2-2h2 M17 3h2a2 2 0 0 1 2 2v2 M21 17v2a2 2 0 0 1-2 2h-2 M7 21H5a2 2 0 0 1-2-2v-2 M7 8h8 M7 12h10 M7 16h6",
});
pub const MIC_OFF: Icon = Icon::Path(&IconPath {
    name: "mic-off",
    d: "M12 19v3 M15 9.34V5a3 3 0 0 0-5.68-1.33 M16.95 16.95A7 7 0 0 1 5 12v-2 M18.89 13.23A7 7 0 0 0 19 12v-2 M2 2l20 20 M9 9v3a3 3 0 0 0 5.12 2.12",
});

/// The kinds of capture, with their keys.
const MODES: [(Mode, Icon, &str, &str); 6] = [
    (Mode::Picture, Icon::Camera, "Picture", "A picture"),
    (Mode::Video, Icon::Video, "Video", "Record a video (V)"),
    (Mode::Text, TEXT, "Text", "Copy words (T)"),
    (Mode::Scroll, Icon::ArrowDown, "Scroll", "A whole page, by scrolling down it (L)"),
    (Mode::Live, Icon::Eye, "Live", "Keep a window, or a piece of it, live on top (W)"),
    (Mode::Board, glaze_app::icons::BOARD, "Board", "Transparency Board: draw live over the screen (B)"),
];

/// The shapes an area can be held to, by [`Session::preset`]. From the fifth on they are sizes.
const SHAPES: [&str; 7] = ["Free", "Square", "4 ∶ 3", "16 ∶ 9", "640 × 480", "1280 × 720", "1920 × 1080"];

/// The one bar: what is made of the capture on its left, and how on its right.
fn bar(session: &Session, width: f32, open: Option<Opened>, screen: (f32, f32)) -> El<Picker> {
    let compact = width < 800.0;
    let mode = session.mode;
    let on = |el: El<Picker>, on: bool| if on { el.fill(token::FILL).color(token::LABEL) } else { el.color(token::SECONDARY) };
    let piece = |key: &'static str, role: Role| {
        row()
            .key(key)
            .h(34.0)
            .min_w(34.0)
            .gap(7.0)
            .radius(9.0)
            .align(Align::Center)
            .justify(el::Justify::Center)
            .role(role)
            .cascade_ink()
            .cursor(Cursor::Arrow)
    };
    let modes = MODES.map(|(which, glyph, name, hint)| {
        let named = !compact || which == mode;
        on(piece(name, Role::RadioButton), which == mode)
            .label(name)
            .checked(which == mode)
            .tooltip(hint)
            .pad_x(if named { 11.0 } else { 0.0 })
            .child(el::icon(glyph).size(16.0))
            .children(named.then(|| text(name)))
            .on_press(move |m: &mut Picker| {
                if which == Mode::Board {
                    m.choose(Choice::Board(m.index));
                } else {
                    m.mode(which, false);
                }
            })
    });
    // Something that is on or off, by its picture and, where there is room, its name.
    let switch = |glyph: Option<Icon>, name: &'static str, named: bool, hint: &'static str, is: bool| {
        on(piece(hint, Role::Switch), is)
            .label(name)
            .checked(is)
            .tooltip(hint)
            .pad_x(if named { 10.0 } else { 0.0 })
            .children(glyph.map(|glyph| el::icon(glyph).size(16.0)))
            .children(named.then(|| text(name)))
    };
    let tool = |glyph, name: &'static str| {
        piece(name, Role::Button)
            .label(name)
            .tooltip(name)
            .color(token::SECONDARY)
            .child(el::icon(glyph).size(16.0))
    };
    let size = on(tool(Icon::Resize, "What to take (S)"), session.preset != 0)
        .on_press(|m: &mut Picker| m.menu = Some(Opened::Size))
        .overlay((open == Some(Opened::Size)).then(|| sizes(session, screen).overlay()));
    let hint = |words: &str| text(words.to_owned()).color(token::SECONDARY).pad_x(6.0);
    let options = match mode {
        Mode::Picture => row()
            .child(
                switch(Some(Icon::Edit), "Draw on it", false, "Draw on it before it is kept (D)", session.markup)
                    .on_press(|m: &mut Picker| m.mark_up()),
            )
            .child(
                tool(Icon::Timer, "In a moment")
                    .on_press(|m: &mut Picker| m.menu = Some(Opened::Later))
                    .overlay((open == Some(Opened::Later)).then(|| later().overlay())),
            )
            .child({
                let with = session.with_pointer;
                switch(Some(Icon::Pointer), "Pointer", false, "Show the pointer", with)
                    .on_press(move |m: &mut Picker| m.choose(Choice::Pointer(!with)))
            })
            .child(size),
        Mode::Video => {
            let RecordingConfig { sound, mic, pointer, gif, .. } = session.recording;
            let (speaker, voice) = (if sound { Icon::Volume(2) } else { Icon::Mute }, if mic { Icon::Mic } else { MIC_OFF });
            row()
                .child(
                    switch(Some(speaker), "Sound", !compact, "Everything you hear (P)", sound)
                        .on_press(|m: &mut Picker| m.flip(|r| &mut r.sound)),
                )
                .child(
                    switch(Some(voice), "Voice", !compact, "Your microphone (M)", mic)
                        .on_press(|m: &mut Picker| m.flip(|r| &mut r.mic)),
                )
                .child(
                    switch(Some(Icon::Pointer), "Pointer", false, "Show the pointer", pointer)
                        .on_press(|m: &mut Picker| m.flip(|r| &mut r.pointer)),
                )
                .child(
                    switch(None, "GIF", true, "Also save the first 15 seconds as a GIF", gif)
                        .on_press(|m: &mut Picker| m.flip(|r| &mut r.gif)),
                )
                .child(size)
        }
        _ if compact => row(),
        Mode::Text if session.words.iter().any(Option::is_none) => row().child(hint("Reading the screen…")),
        Mode::Text => row().child(match session.getting {
            Some(percent) => hint(&format!("Getting a better reader… {percent}%")),
            None => hint("Drag over words, or click a line"),
        }),
        Mode::Scroll => row().child(hint("Click the page to scroll")),
        Mode::Live => row().child(hint("Click a window, or drag over a piece")),
        Mode::Board => row().child(hint("Draw live over your screen")),
    };
    let wide = (width - 16.0).min(if compact { 510.0 } else { 854.0 });
    row()
        .key("bar")
        .absolute(((width - wide) / 2.0).round(), 24.0)
        .w(wide)
        .h(50.0)
        .pad_x(8.0)
        .gap(2.0)
        .radius(15.0)
        .align(Align::Center)
        .fill(el::Paint::Theme(|t| t.color.elevated.with_alpha(1.0)))
        .shadow_level(ShadowLevel::Popover)
        .cursor(Cursor::Arrow)
        // A press on the bar beside its buttons isn't one on the screen under it.
        .on_pointer(|_, _, _| false)
        .children(modes)
        .child(el().grow(1.0))
        .child(options.gap(2.0).align(Align::Center))
        .child(parts::rule())
        .child(tool(Icon::Close, "Cancel (Esc)").on_press(|m: &mut Picker| m.choose(Choice::Cancel)))
}

/// What to take in one press, and the shape an area is held to.
fn sizes(session: &Session, screen: (f32, f32)) -> Menu<Picker> {
    let mut menu = Menu::new().on_dismiss(|m: &mut Picker| m.menu = None);
    menu = menu.item(MenuItem::new("This display").shortcut("Enter").on_press(|m: &mut Picker| m.choose(m.whole())));
    if session.mode == Mode::Picture {
        if session.displays > 1 {
            menu = menu.item(
                MenuItem::new("Every display").shortcut("Ctrl+A").on_press(|m: &mut Picker| m.choose(Choice::Everything)),
            );
        }
        if session.repeat {
            menu = menu
                .item(MenuItem::new("The last area again").shortcut("R").on_press(|m: &mut Picker| m.choose(Choice::Repeat)));
        }
    }
    menu = menu.section("Shape of an area");
    for (i, name) in SHAPES.into_iter().enumerate() {
        let (w, h) = [(640., 480.), (1280., 720.), (1920., 1080.)][i.saturating_sub(4)];
        menu = menu.item(
            MenuItem::new(name)
                .radio(session.preset == i)
                .disabled(i >= 4 && (w > screen.0 || h > screen.1))
                .on_press(move |m: &mut Picker| {
                    m.session.borrow_mut().preset = i;
                    m.adjusted = None;
                }),
        );
    }
    menu
}

fn later() -> Menu<Picker> {
    DELAYS.into_iter().fold(Menu::new().on_dismiss(|m: &mut Picker| m.menu = None), |menu, seconds| {
        menu.item(
            MenuItem::new(format!("In {seconds} seconds")).on_press(move |m: &mut Picker| m.choose(Choice::Later(seconds))),
        )
    })
}

fn pointer(m: &mut Picker, e: &PointerEvent, tx: &mut Tx) -> bool {
    tx.instant();
    let scale = m.display.scale;
    let at = Point::new(e.at.x * scale, e.at.y * scale);
    if let Some(sketch) = &mut m.sketch {
        return sketch.pointer(e, at, tx);
    }
    if m.session.borrow().sketching.is_some() {
        return false;
    }
    match e.phase {
        PointerPhase::Hover => {
            m.session.borrow_mut().here = m.index;
            let before = m.under();
            m.at = Some(at);
            return m.session.borrow().color || m.under() != before;
        }
        PointerPhase::Down if e.button == glaze_app::glaze_ui::Button::Right => m.choose(Choice::Cancel),
        _ if m.session.borrow().color => {
            m.at = Some(at);
            if e.phase == PointerPhase::Up && let Some(pixel) = m.colour() {
                m.choose(Choice::Colour(pixel, false));
            }
        }
        PointerPhase::Down => {
            m.adjusted = None;
            (m.at, m.pressed) = (Some(at), Some(at));
        }
        PointerPhase::Move => {
            if m.space
                && let (Some(rect), Some(last)) = (m.dragged(), m.at)
            {
                let moved = placed(rect, at.x - last.x, at.y - last.y, false, m.display.size());
                if let Some(p) = &mut m.pressed {
                    p.x += moved.left - rect.left;
                    p.y += moved.top - rect.top;
                }
                m.adjusted = Some(moved);
            } else {
                m.adjusted = None;
            }
            m.at = Some(at);
        }
        PointerPhase::Up => {
            m.at = Some(at);
            if m.dragged().is_none() && m.pressed.is_some() {
                m.session.borrow_mut().window = m
                    .display
                    .windows
                    .iter()
                    .find(|(r, _)| r.contains(at))
                    .map(|(_, id)| *id);
            }
            if let Some(area) = m.dragged().or_else(|| m.under().filter(|_| m.pressed.is_some())) {
                m.choose(Choice::Area(m.index, area));
            }
            m.pressed = None;
        }
        PointerPhase::Cancel => m.pressed = None,
    }
    true
}

fn keys(m: &mut Picker, key: KeyCode, tx: &mut Tx) -> Handled {
    if let Some(sketch) = &mut m.sketch {
        let (handled, leave) = sketch.key(key, tx);
        if let Some(how) = leave {
            m.leave(how);
        }
        return handled;
    }
    if m.session.borrow().color {
        match (key, m.colour()) {
            (KeyCode::ESCAPE, _) => m.choose(Choice::Cancel),
            (KeyCode::ENTER | KeyCode::SPACE, Some(pixel)) => m.choose(Choice::Colour(pixel, false)),
            _ => return Handled::No,
        }
        return Handled::Yes;
    }
    let mode = m.session.borrow().mode;
    // A picture, or the words on one.
    let still = matches!(mode, Mode::Picture | Mode::Text);
    match key {
        // Out of the drag first, then out of the capture.
        KeyCode::ESCAPE if m.menu.is_some() => m.menu = None,
        KeyCode::ESCAPE if m.pressed.take().is_some() || m.adjusted.is_some() => m.adjusted = None,
        KeyCode::SPACE if m.pressed.is_some() => m.space = true,
        KeyCode::LEFT | KeyCode::RIGHT | KeyCode::UP | KeyCode::DOWN => {
            let step = if tx.modifiers().ctrl { 10. } else { 1. };
            let (dx, dy) = match key {
                KeyCode::LEFT => (-step, 0.),
                KeyCode::RIGHT => (step, 0.),
                KeyCode::UP => (0., -step),
                _ => (0., step),
            };
            let rect = m.dragged().or_else(|| m.under()).unwrap_or_else(|| m.display.whole());
            m.adjusted = Some(placed(rect, dx, dy, tx.modifiers().shift, m.display.size()));
        }
        _ if key == KeyCode::of('V') => m.mode(Mode::Video, true),
        _ if key == KeyCode::of('T') => m.mode(Mode::Text, true),
        _ if key == KeyCode::of('L') => m.mode(Mode::Scroll, true),
        _ if key == KeyCode::of('W') => m.mode(Mode::Live, true),
        _ if key == KeyCode::of('B') => m.choose(Choice::Board(m.index)),
        _ if key == KeyCode::of('P') && mode == Mode::Video => m.flip(|r| &mut r.sound),
        _ if key == KeyCode::of('M') && mode == Mode::Video => m.flip(|r| &mut r.mic),
        _ if key == KeyCode::of('D') => m.mark_up(),
        _ if key == KeyCode::of('S') => m.menu = if m.menu == Some(Opened::Size) { None } else { Some(Opened::Size) },
        _ if key == KeyCode::of('C') => {
            if let Some(pixel) = m.colour() {
                m.choose(Choice::Colour(pixel, tx.modifiers().shift));
            }
        }
        _ if key == KeyCode::of('R') && still && m.session.borrow().repeat => m.choose(Choice::Repeat),
        KeyCode::ESCAPE => m.choose(Choice::Cancel),
        KeyCode::ENTER if mode.of_window() && m.dragged().is_none() => {
            if let Some(area) = m.under() {
                m.session.borrow_mut().window = m.display.windows.iter().find(|(r, _)| *r == area).map(|(_, id)| *id);
                m.choose(Choice::Area(m.index, area));
            }
        }
        KeyCode::ENTER => m.choose(m.dragged().map_or_else(|| m.whole(), |r| Choice::Area(m.index, r))),
        _ if tx.modifiers().ctrl && key == KeyCode::of('A') && still => m.choose(Choice::Everything),
        _ => return Handled::No,
    }
    Handled::Yes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker(windows: Vec<Rect>) -> Picker {
        let image = Image {
            width: 400,
            height: 300,
            pixels: vec![128; 400 * 300 * 4],
        };
        let display = Display {
            at: (0, 0),
            scale: 2.0,
            image: Arc::new(image),
            windows: windows.into_iter().map(|r| (r, 0)).collect(),
        };
        Picker::new(Rc::default(), 0, Rc::new(display), None)
    }

    #[test]
    fn keyboard_movement_preserves_size_and_stops_at_the_edge() {
        let r = Rect::new(2., 3., 100., 50.);
        assert_eq!(placed(r, -10., 10., false, (200., 100.)), Rect::new(0., 13., 100., 50.));
        assert_eq!(placed(r, 1., -10., true, (200., 100.)), Rect::new(2., 3., 101., 40.));
        assert_eq!(colour_text([1, 15, 255, 255], false), "#FF0F01");
    }

    #[test]
    fn an_area_is_whole_pixels_inside_the_display_whichever_way_it_is_dragged() {
        let size = (400.0, 300.0);
        let area = |a: (f32, f32), b: (f32, f32)| area(Point::new(a.0, a.1), Point::new(b.0, b.1), size);
        assert_eq!(area((10.2, 20.8), (19.5, 29.1)), Rect::new(10.0, 20.0, 10.0, 10.0));
        assert_eq!(area((19.5, 29.1), (10.2, 20.8)), Rect::new(10.0, 20.0, 10.0, 10.0));
        assert_eq!(area((390.0, 290.0), (900.0, -50.0)), Rect::new(390.0, 0.0, 10.0, 291.0));
    }

    #[test]
    fn a_click_takes_the_front_window_and_the_display_where_there_is_none() {
        let (front, back) = (Rect::new(50.0, 50.0, 100.0, 100.0), Rect::new(0.0, 0.0, 200.0, 200.0));
        let mut p = picker(vec![front, back]);
        for (at, expected) in [
            ((60.0, 60.0), front),
            ((10.0, 10.0), back),
            ((390.0, 290.0), p.display.whole()),
        ] {
            p.at = Some(Point::new(at.0, at.1));
            assert_eq!(p.under(), Some(expected));
        }
        // A hand that shakes while clicking hasn't dragged.
        p.pressed = Some(Point::new(60.0, 60.0));
        p.at = Some(Point::new(66.0, 60.0));
        assert_eq!(p.dragged(), None);
        p.at = Some(Point::new(80.0, 70.0));
        assert_eq!(p.dragged(), Some(Rect::new(60.0, 60.0, 21.0, 11.0)));
        let loupe = magnified(&p.display.image, Point::new(0.0, 0.0), 8);
        assert_eq!((loupe.pixel(0, 0)[0], loupe.pixel(119, 119)[0]), (20, 128));
    }
}
