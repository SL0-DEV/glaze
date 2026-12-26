//! Marking up a capture on the frozen screen, before it is copied: the chosen area stays bright,
//! its edges can still be moved, and a bar beside it has the tools. Everything counts in the
//! display's own pixels.
use crate::picker::Picker;
use glaze_app::{
    glaze_ui::{
        Button as Mouse, Cursor, Image, Op, Point, Rect, Rgba, Role, ShadowLevel,
        el::{self, Align, El, Handled, Justify, KeyCode, PointerEvent, PointerPhase, Tx, el, row, text_input, token},
        icons::Icon,
    },
    icons,
    kit::Button,
    marks::{self, COLOURS, Grip, Mark, Paper, Shape, WIDTHS},
    parts,
};

/// How near an edge a press takes hold of it, and the size of the dots that say so.
const REACH: f32 = 6.0;
const DOT: f32 = 7.0;
/// The bar with the tools, and how far it stays from the area.
const BAR: f32 = 44.0;
const APART: f32 = 12.0;
/// A tool, and a color.
const TOOL: f32 = 32.0;
const COLOUR: f32 = 22.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Arrow,
    Box,
    Pen,
    Marker,
    Text,
    Step,
    Blur,
    Cover,
}

/// Each with its key.
const TOOLS: [(Tool, char, Icon, &str); 8] = [
    (Tool::Arrow, 'A', icons::ARROW, "Arrow"),
    (Tool::Box, 'B', icons::SQUARE, "Box"),
    (Tool::Pen, 'P', Icon::Edit, "Pen"),
    (Tool::Marker, 'H', icons::HIGHLIGHTER, "Highlight"),
    (Tool::Text, 'T', icons::TEXT, "Text"),
    (Tool::Step, 'N', icons::NUMBERED, "Numbered step"),
    (Tool::Blur, 'U', icons::BLUR, "Blur"),
    (Tool::Cover, 'C', Icon::Lock, "Solid cover: nothing under it stays"),
];

enum Held {
    /// The edge, and the area before.
    Edge(Grip, Rect),
    Drawing,
}

pub struct Sketch {
    pub area: Rect,
    /// The display's size and scale.
    screen: (f32, f32),
    scale: f32,
    marks: Vec<Mark>,
    /// Taken back, the last one last.
    undone: Vec<Mark>,
    tool: Tool,
    colour: usize,
    width: usize,
    held: Option<Held>,
    /// The edge under the pointer.
    near: Option<Grip>,
    typing: Option<(Point, String)>,
}

/// What a key or a press on the bar asks of the capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    /// Keep the capture as it is.
    Done,
    /// Choose another area.
    Back,
}

impl Sketch {
    pub fn new(area: Rect, screen: (f32, f32), scale: f32) -> Self {
        Self {
            area,
            screen,
            scale,
            marks: Vec::new(),
            undone: Vec::new(),
            tool: Tool::Arrow,
            colour: 0,
            width: 1,
            held: None,
            near: None,
            typing: None,
        }
    }

    /// The marks, from the area's corner.
    pub fn finish(mut self) -> Vec<Mark> {
        self.finish_text();
        for mark in &mut self.marks {
            mark.shape.shift(-self.area.left, -self.area.top);
        }
        self.marks
    }

    fn mark(&self, shape: Shape) -> Mark {
        let line = marks::line_width((self.area.width(), self.area.height())).max(2.5 * self.scale);
        Mark { shape, colour: COLOURS[self.colour].1, width: line * WIDTHS[self.width].1 }
    }

    fn add(&mut self, shape: Shape) {
        self.undone.clear();
        self.marks.push(self.mark(shape));
    }

    fn finish_text(&mut self) {
        if let Some((at, text)) = self.typing.take()
            && !text.trim().is_empty()
        {
            self.add(Shape::Text(at, text.trim().into()));
        }
    }

    fn undo(&mut self, back: bool) {
        self.finish_text();
        let (from, to) = if back { (&mut self.marks, &mut self.undone) } else { (&mut self.undone, &mut self.marks) };
        to.extend(from.pop());
    }

    /// The wheel over the area makes the lines thinner or thicker.
    pub fn wheel(&mut self, delta: f32) -> bool {
        let before = self.width;
        self.width = if delta > 0.0 { (before + 1).min(WIDTHS.len() - 1) } else { before.saturating_sub(1) };
        self.width != before
    }

    fn grip(&self, at: Point) -> Option<Grip> {
        marks::grip(self.area, at, REACH * self.scale)
    }

    pub fn cursor(&self) -> Cursor {
        let held = match &self.held {
            Some(Held::Edge(grip, _)) => Some(*grip),
            Some(Held::Drawing) => Some((0, 0)),
            None => self.near,
        };
        match held {
            None => Cursor::Arrow,
            Some((0, 0)) if self.tool == Tool::Text => Cursor::Text,
            Some((0, 0)) => Cursor::Crosshair,
            Some((_, 0)) => Cursor::ResizeHorizontal,
            Some((0, _)) => Cursor::ResizeVertical,
            Some((x, y)) if x == y => Cursor::Resize,
            Some(_) => Cursor::ResizeRising,
        }
    }

    /// Whether its edge is being moved: the size is worth a word then, and the tools are not.
    pub fn resizing(&self) -> bool {
        matches!(self.held, Some(Held::Edge(..)))
    }

    /// `at`: in the display's pixels.
    pub fn pointer(&mut self, e: &PointerEvent, at: Point, tx: &mut Tx) -> bool {
        match e.phase {
            PointerPhase::Hover => {
                let near = self.grip(at);
                return std::mem::replace(&mut self.near, near) != near;
            }
            PointerPhase::Down if e.button == Mouse::Left => {
                let typed = self.typing.is_some();
                self.finish_text();
                match self.grip(at) {
                    Some((0, 0)) => self.press(at, typed, tx),
                    Some(edge) => self.held = Some(Held::Edge(edge, self.area)),
                    None => {}
                }
            }
            PointerPhase::Move | PointerPhase::Up => {
                match &self.held {
                    Some(Held::Edge(grip, before)) => {
                        let travel = e.travel();
                        let by = (travel.x * self.scale, travel.y * self.scale);
                        let area = marks::drag(*before, *grip, by, None, self.screen);
                        let (x, y) = (area.left.round(), area.top.round());
                        self.area = Rect::new(x, y, (area.right.round() - x).max(1.0), (area.bottom.round() - y).max(1.0));
                    }
                    Some(Held::Drawing) => {
                        if let Some(mark) = self.marks.last_mut() {
                            mark.shape.extend(at, e.mods.shift);
                        }
                    }
                    None => return false,
                }
                if e.phase == PointerPhase::Up {
                    self.release();
                }
            }
            PointerPhase::Cancel => self.release(),
            PointerPhase::Down => return false,
        }
        true
    }

    fn press(&mut self, at: Point, typed: bool, tx: &mut Tx) {
        let shape = match self.tool {
            // A press beside the text being typed ends it, rather than starting another.
            Tool::Text if typed => return,
            Tool::Text => {
                let size = self.mark(Shape::Pen(Vec::new())).text_size();
                self.typing = Some((Point::new(at.x, at.y - size * 0.7), String::new()));
                tx.focus("typing");
                return;
            }
            Tool::Arrow => Shape::Arrow(at, at),
            Tool::Box => Shape::Box(at, at),
            Tool::Pen => Shape::Pen(vec![at]),
            Tool::Marker => Shape::Marker(at, at),
            Tool::Step => Shape::Step(at, marks::next_step(&self.marks)),
            Tool::Blur => Shape::Blur(at, at),
            Tool::Cover => Shape::Cover(at, at),
        };
        self.add(shape);
        self.held = Some(Held::Drawing);
    }

    fn release(&mut self) {
        if matches!(self.held.take(), Some(Held::Drawing)) {
            self.marks.pop_if(|mark| mark.is_speck());
        }
    }

    pub fn key(&mut self, key: KeyCode, tx: &mut Tx) -> (Handled, Option<Leave>) {
        let ctrl = tx.modifiers().ctrl;
        if self.typing.is_some() {
            if key == KeyCode::ESCAPE {
                self.typing = None;
                return (Handled::Yes, None);
            }
            return (Handled::No, None);
        }
        match key {
            KeyCode::ESCAPE => return (Handled::Yes, Some(Leave::Back)),
            KeyCode::ENTER => return (Handled::Yes, Some(Leave::Done)),
            _ if ctrl && key == KeyCode::of('C') => return (Handled::Yes, Some(Leave::Done)),
            _ if ctrl && key == KeyCode::of('Z') => self.undo(!tx.modifiers().shift),
            _ if ctrl && key == KeyCode::of('Y') => self.undo(false),
            _ => match TOOLS.iter().find(|(_, letter, ..)| !ctrl && key == KeyCode::of(*letter)) {
                Some((tool, ..)) => self.tool = *tool,
                None => return (Handled::No, None),
            },
        }
        (Handled::Yes, None)
    }

    /// The marks and the dots on the area's edge, over the frozen picture.
    pub fn draw(&self, picture: &Image) -> Vec<Op> {
        let paper = Paper { picture, full: self.screen, origin: Point::new(0.0, 0.0), k: 1.0 };
        let mut inside = Vec::new();
        for mark in marks::ordered(&self.marks) {
            mark.draw(&mut inside, &paper);
        }
        let mut ops = vec![Op::Clipped { rect: self.area, ops: inside.into() }];
        let size = (DOT * self.scale).round();
        let middle = self.area.center();
        for x in [self.area.left, middle.x, self.area.right] {
            for y in [self.area.top, middle.y, self.area.bottom] {
                if (x, y) == (middle.x, middle.y) {
                    continue;
                }
                let dot = Rect::new((x - size / 2.0).round(), (y - size / 2.0).round(), size, size);
                let edge = Rgba::new(0.0, 0.0, 0.0, 0.35);
                ops.push(Op::Fill { rect: dot.inflate(self.scale), radius: size / 2.0 + self.scale, color: edge });
                ops.push(Op::Fill { rect: dot, radius: size / 2.0, color: Rgba::new(1.0, 1.0, 1.0, 1.0) });
            }
        }
        ops
    }

    /// The words being typed, where they will be.
    pub fn typing(&self) -> Option<El<Picker>> {
        let (at, typed) = self.typing.as_ref()?;
        // As wide as what is typed, with room for the next letter.
        let mark = self.mark(Shape::Text(*at, format!("{typed}mm").into()));
        Some(
            text_input("typing")
                .value(typed.as_str())
                .label("Text")
                .placeholder("Text")
                .weight(600)
                .text_size((mark.text_size() / self.scale).max(9.0))
                .focus_ring(false)
                .color(mark.colour)
                .absolute(at.x / self.scale, at.y / self.scale)
                .w((mark.bounds().width() / self.scale).max(90.0))
                .on_input(|m: &mut Picker, text| {
                    if let Some((_, typed)) = m.sketch.as_mut().and_then(|s| s.typing.as_mut()) {
                        *typed = text.into();
                    }
                })
                .on_submit(|m: &mut Picker, _| m.sketching(Self::finish_text)),
        )
    }

    /// The tools, colors, and what to do with it: under the area, or where there is room.
    pub fn bar(&self) -> El<Picker> {
        let screen = (self.screen.0 / self.scale, self.screen.1 / self.scale);
        let button = |key: &'static str, name: String, on: bool, inside: El<Picker>| {
            parts::chosen(
                row()
                    .key(key)
                    .size(TOOL)
                    .radius(8.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .role(Role::Button)
                    .label(name.clone())
                    .tooltip(name)
                    .color(token::LABEL)
                    .cascade_ink(),
                on,
            )
            .child(inside)
        };
        let glyph = |icon| el::icon(icon).size(17.0);
        let tools = TOOLS.map(|(tool, letter, icon, name)| {
            button(name, format!("{name} ({letter})"), tool == self.tool, glyph(icon)).on_press(move |m: &mut Picker| {
                m.sketching(|s| {
                    s.finish_text();
                    s.tool = tool;
                });
            })
        });
        let colours = COLOURS.iter().enumerate().map(|(i, (name, colour))| {
            let on = i == self.colour;
            el().key(*name)
                .size(COLOUR)
                .radius(COLOUR / 2.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .role(Role::RadioButton)
                .label(*name)
                .tooltip(*name)
                .checked(on)
                .border(1.5, if on { token::ACCENT } else { Rgba::TRANSPARENT.into() })
                .on_press(move |m: &mut Picker| m.sketching(|s| s.colour = i))
                .child(el().size(14.0).radius(7.0).fill(*colour).border(1.0, token::SEPARATOR))
        });
        let (width, thick) = WIDTHS[self.width];
        let line = el().w(16.0).h((thick * 3.0).round()).radius(3.0).fill(token::LABEL);
        let thickness = button("width", format!("{width} lines (wheel)"), false, line)
            .on_press(|m: &mut Picker| m.sketching(|s| s.width = (s.width + 1) % WIDTHS.len()));
        let undo = parts::enabled(
            button("undo", "Undo (Ctrl+Z)".into(), false, glyph(Icon::Undo))
                .on_press(|m: &mut Picker| m.sketching(|s| s.undo(true))),
            !self.marks.is_empty(),
        );
        let close = button("back", "Choose another area (Esc)".into(), false, glyph(Icon::Close))
            .on_press(|m: &mut Picker| m.leave(Leave::Back));
        let done = Button::new("Done")
            .key("done")
            .on_press(|m: &mut Picker| m.leave(Leave::Done))
            .build()
            .tooltip("Keep it (Enter)");
        // The least it needs; where a display has less, the colors give way.
        let all = 24.0 + TOOL * 11.0 + COLOUR * COLOURS.len() as f32 + 64.0 + 2.0 * 18.0 + 24.0;
        let roomy = screen.0 >= all + 16.0;
        let wide = if roomy { all } else { all - COLOUR * COLOURS.len() as f32 };
        let (left, right) = (self.area.left / self.scale, self.area.right / self.scale);
        let x = ((left + right - wide) / 2.0).min(screen.0 - wide - 8.0).max(8.0);
        let (under, over) = (self.area.bottom / self.scale + APART, self.area.top / self.scale - APART - BAR);
        let y = if under + BAR + 8.0 <= screen.1 {
            under
        } else if over >= 8.0 {
            over
        } else {
            self.area.bottom / self.scale - APART - BAR
        };
        row()
            .key("marks")
            .absolute(x.round(), y.round())
            .w(wide)
            .h(BAR)
            .pad_x(8.0)
            .gap(2.0)
            .radius(14.0)
            .align(Align::Center)
            .justify(Justify::Between)
            .fill(el::Paint::Theme(|t| t.color.elevated.with_alpha(1.0)))
            .shadow_level(ShadowLevel::Popover)
            .cursor(Cursor::Arrow)
            // A press beside its buttons isn't one on the picture under it.
            .on_pointer(|_, _, _| true)
            .children(tools)
            .child(parts::rule())
            .children(roomy.then(|| row().children(colours)))
            .child(thickness)
            .child(parts::rule())
            .child(undo)
            .child(close)
            .child(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_count_from_the_area_and_come_back_after_undo() {
        let mut s = Sketch::new(Rect::new(100.0, 50.0, 200.0, 100.0), (1000.0, 500.0), 1.0);
        let mut tx = Tx::default();
        let at = Point::new(120.0, 60.0);
        s.press(at, false, &mut tx);
        s.release();
        assert!(s.marks.is_empty(), "a click draws no arrow");
        for (tool, to) in [(Tool::Arrow, 180.0), (Tool::Step, 0.0), (Tool::Step, 0.0)] {
            s.tool = tool;
            s.press(at, false, &mut tx);
            s.marks.last_mut().unwrap().shape.extend(Point::new(to, 90.0), false);
            s.release();
        }
        s.undo(true);
        s.undo(true);
        assert_eq!((s.marks.len(), s.undone.len()), (1, 2));
        s.undo(false);
        s.typing = Some((at, " Here ".into()));
        let marks = s.finish();
        assert_eq!(marks[0].shape, Shape::Arrow(Point::new(20.0, 10.0), Point::new(80.0, 40.0)));
        assert_eq!(marks[1].shape, Shape::Step(Point::new(20.0, 10.0), 1));
        assert_eq!(marks[2].shape, Shape::Text(Point::new(20.0, 10.0), "Here".into()));
    }
}
