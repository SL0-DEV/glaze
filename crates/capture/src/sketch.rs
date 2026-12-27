//! Marking up a capture on the frozen screen, before it is copied: the chosen area stays bright,
//! its edges can still be moved, and a bar beside it has the tools. Everything counts in the
//! display's own pixels.
use crate::picker::Picker;
use glaze_app::{
    glaze_ui::{
        Button as Mouse, Cursor, Image, Op, Point, Rect, Rgba, Role, ShadowLevel, TextRole,
        el::{
            self, Align, El, Handled, Justify, KeyCode, PointerEvent, PointerPhase, Tx, el, row,
            text, text_input, token,
        },
        icons::Icon,
    },
    icons,
    kit::Button,
    marks::{self, COLOURS, Grip, Handle, Mark, Paper, Shape, ShapeKind, WIDTHS},
    parts,
};
use std::collections::VecDeque;

/// How near an edge a press takes hold of it, and the size of the dots that say so.
const REACH: f32 = 6.0;
const HANDLE_REACH: f32 = 12.0;
const DOT: f32 = 7.0;
/// The bar with the tools, and how far it stays from the area.
const BAR: f32 = 44.0;
const APART: f32 = 12.0;
/// A tool, and a color.
const TOOL: f32 = 30.0;
const COLOUR: f32 = 20.0;
const MAX_UNDO: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Select,
    Arrow,
    Line,
    Box,
    Ellipse,
    Diamond,
    Pen,
    Highlight,
    Text,
    Step,
    Blur,
    Cover,
    Eraser,
}

impl Tool {
    fn is_shape(self) -> bool {
        matches!(
            self,
            Self::Arrow | Self::Line | Self::Box | Self::Ellipse | Self::Diamond | Self::Blur | Self::Cover
        )
    }

    fn supports_fill(self) -> bool {
        matches!(self, Self::Box | Self::Ellipse | Self::Diamond)
    }
}

/// Each with its key.
const TOOLS: [(Tool, char, Icon, &str); 13] = [
    (Tool::Select, 'V', icons::SELECT, "Select & resize"),
    (Tool::Arrow, 'A', icons::ARROW, "Arrow"),
    (Tool::Line, 'L', icons::LINE, "Line"),
    (Tool::Box, 'R', icons::SQUARE, "Box"),
    (Tool::Ellipse, 'O', icons::ELLIPSE, "Ellipse"),
    (Tool::Diamond, 'D', icons::DIAMOND, "Diamond"),
    (Tool::Pen, 'P', Icon::Edit, "Pen"),
    (Tool::Highlight, 'H', icons::HIGHLIGHTER, "Highlight"),
    (Tool::Text, 'T', icons::TEXT, "Text"),
    (Tool::Step, 'N', icons::NUMBERED, "Numbered step"),
    (Tool::Blur, 'U', icons::BLUR, "Blur"),
    (Tool::Cover, 'K', Icon::Lock, "Solid cover: nothing under it stays"),
    (Tool::Eraser, 'E', icons::ERASER, "Eraser"),
];

enum Held {
    /// The area's edge, and the area before.
    Edge(Grip, Rect),
    /// Drawing a new mark at `marks.last_mut()`.
    Drawing { snapshot_before: Vec<Mark>, is_shape: bool },
    /// Dragging a selected mark to a new place.
    Moving { index: usize, last: Point, snapshot_taken: bool },
    /// Dragging a resize handle on a selected mark.
    Resizing {
        index: usize,
        handle: Handle,
        original: Mark,
        orig_bounds: Rect,
        snapshot_taken: bool,
    },
    /// Sweeping eraser across marks (grouped into one undo step).
    Erasing { snapshot_taken: bool },
}

/// Snapshot of the selected mark for rendering theme-accented resize handles inside `el::paint`.
#[derive(Clone)]
pub struct SelectionOverlay {
    pub area: Rect,
    pub screen: (f32, f32),
    pub scale: f32,
    pub mark: Mark,
    pub active_handle: Option<Handle>,
}

pub struct Sketch {
    pub area: Rect,
    /// The display's size and scale.
    screen: (f32, f32),
    scale: f32,
    marks: Vec<Mark>,
    undo_stack: VecDeque<Vec<Mark>>,
    redo_stack: Vec<Vec<Mark>>,
    tool: Tool,
    colour: usize,
    width: usize,
    filled: bool,
    selected: Option<usize>,
    hovered_handle: Option<Handle>,
    convert_open: bool,
    held: Option<Held>,
    /// The area edge under the pointer.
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
            undo_stack: VecDeque::new(),
            redo_stack: Vec::new(),
            tool: Tool::Arrow,
            colour: 0,
            width: 1,
            filled: false,
            selected: None,
            hovered_handle: None,
            convert_open: false,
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

    fn push_undo(&mut self, snapshot: Vec<Mark>) {
        if self.undo_stack.len() >= MAX_UNDO {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(snapshot);
        self.redo_stack.clear();
    }

    fn snapshot_undo(&mut self) {
        let snap = self.marks.clone();
        self.push_undo(snap);
    }

    fn mark(&self, shape: Shape) -> Mark {
        let line = marks::line_width((self.area.width(), self.area.height())).max(2.5 * self.scale);
        let filled = self.filled && self.tool.supports_fill();
        Mark {
            shape,
            colour: COLOURS[self.colour].1,
            width: line * WIDTHS[self.width].1,
            filled,
        }
    }

    fn selected_mark(&self) -> Option<&Mark> {
        self.selected.and_then(|i| self.marks.get(i))
    }

    fn selected_shape_kind(&self) -> Option<ShapeKind> {
        self.selected_mark().and_then(Mark::shape_kind)
    }

    fn finish_text(&mut self) {
        if let Some((at, text)) = self.typing.take()
            && !text.trim().is_empty()
        {
            self.snapshot_undo();
            let mut mark = self.mark(Shape::Text(at, text.trim().into()));
            mark.filled = false;
            self.marks.push(mark);
        }
    }

    fn undo(&mut self, back: bool) {
        self.finish_text();
        self.convert_open = false;
        self.hovered_handle = None;
        if back {
            if let Some(prev) = self.undo_stack.pop_back() {
                let current = std::mem::replace(&mut self.marks, prev);
                self.redo_stack.push(current);
                self.selected = None;
            }
        } else if let Some(next) = self.redo_stack.pop() {
            let current = std::mem::replace(&mut self.marks, next);
            if self.undo_stack.len() >= MAX_UNDO {
                self.undo_stack.pop_front();
            }
            self.undo_stack.push_back(current);
            self.selected = None;
        }
    }

    fn delete_selected(&mut self) -> bool {
        let Some(index) = self.selected.take().filter(|&i| i < self.marks.len()) else {
            return false;
        };
        self.snapshot_undo();
        self.marks.remove(index);
        self.convert_open = false;
        self.hovered_handle = None;
        true
    }

    fn convert_selected(&mut self, target: ShapeKind) {
        self.convert_open = false;
        let Some(index) = self.selected.filter(|&i| i < self.marks.len()) else {
            return;
        };
        if self.marks[index].shape_kind() == Some(target) {
            return;
        }
        self.snapshot_undo();
        if self.marks[index].convert_shape(target) {
            self.hovered_handle = None;
        }
    }

    fn restyle_selected(&mut self, colour: Option<Rgba>, width_idx: Option<usize>, filled: Option<bool>) {
        let Some(index) = self.selected.filter(|&i| i < self.marks.len()) else {
            return;
        };
        let line = marks::line_width((self.area.width(), self.area.height())).max(2.5 * self.scale);
        let next_w = width_idx.map(|i| line * WIDTHS[i].1);
        let item = &self.marks[index];
        let changed = colour.is_some_and(|c| c != item.colour)
            || next_w.is_some_and(|w| (w - item.width).abs() > 0.01)
            || filled.is_some_and(|f| f != item.filled && item.shape_kind().is_some_and(ShapeKind::supports_fill));
        if !changed {
            return;
        }
        self.snapshot_undo();
        let item = &mut self.marks[index];
        if let Some(c) = colour {
            item.colour = c;
        }
        if let Some(w) = next_w {
            item.width = w;
        }
        if let Some(f) = filled
            && item.shape_kind().is_some_and(ShapeKind::supports_fill)
        {
            item.filled = f;
        }
    }

    fn hit_topmost(&self, at: Point) -> Option<usize> {
        let tol = (8.0 * self.scale).max(6.0);
        self.marks.iter().rposition(|m| m.hit_test(at, tol))
    }

    fn erase_at(&mut self, at: Point, snapshot_taken: &mut bool) -> bool {
        let tol = (12.0 * self.scale).max(8.0);
        if !self.marks.iter().any(|m| m.hit_test(at, tol)) {
            return false;
        }
        if !*snapshot_taken {
            self.snapshot_undo();
            *snapshot_taken = true;
        }
        let before = self.marks.len();
        self.marks.retain(|m| !m.hit_test(at, tol));
        if self.marks.len() != before {
            self.selected = None;
            self.convert_open = false;
            self.hovered_handle = None;
            return true;
        }
        false
    }

    /// The wheel over the area makes the lines thinner or thicker.
    pub fn wheel(&mut self, delta: f32) -> bool {
        let before = self.width;
        self.width = if delta > 0.0 {
            (before + 1).min(WIDTHS.len() - 1)
        } else {
            before.saturating_sub(1)
        };
        if self.width != before {
            let w = self.width;
            self.restyle_selected(None, Some(w), None);
            true
        } else {
            false
        }
    }

    fn grip(&self, at: Point) -> Option<Grip> {
        marks::grip(self.area, at, REACH * self.scale)
    }

    pub fn cursor(&self) -> Cursor {
        match &self.held {
            Some(Held::Edge(grip, _)) => match grip {
                (_, 0) => Cursor::ResizeHorizontal,
                (0, _) => Cursor::ResizeVertical,
                (x, y) if x == y => Cursor::Resize,
                _ => Cursor::ResizeRising,
            },
            Some(Held::Resizing { handle, .. }) => handle.cursor(),
            Some(Held::Moving { .. }) => Cursor::Arrow,
            Some(Held::Drawing { .. } | Held::Erasing { .. }) => Cursor::Crosshair,
            None => {
                if let Some(handle) = self.hovered_handle {
                    return handle.cursor();
                }
                match self.near {
                    None => Cursor::Arrow,
                    Some((0, 0)) if self.tool == Tool::Text => Cursor::Text,
                    Some((0, 0)) if self.tool == Tool::Select => Cursor::Arrow,
                    Some((0, 0)) => Cursor::Crosshair,
                    Some((_, 0)) => Cursor::ResizeHorizontal,
                    Some((0, _)) => Cursor::ResizeVertical,
                    Some((x, y)) if x == y => Cursor::Resize,
                    Some(_) => Cursor::ResizeRising,
                }
            }
        }
    }

    /// Whether its edge is being moved: the size is worth a word then, and the tools are not.
    pub fn resizing(&self) -> bool {
        matches!(self.held, Some(Held::Edge(..)))
    }

    fn try_begin_resize_selected(&mut self, at: Point) -> bool {
        let Some(index) = self.selected.filter(|&i| i < self.marks.len()) else {
            return false;
        };
        let reach = HANDLE_REACH * self.scale;
        let Some(handle) = self.marks[index].hit_handle(at, reach) else {
            return false;
        };
        let original = self.marks[index].clone();
        let orig_bounds = original.selection_bounds();
        self.hovered_handle = Some(handle);
        self.held = Some(Held::Resizing {
            index,
            handle,
            original,
            orig_bounds,
            snapshot_taken: false,
        });
        true
    }

    /// `at`: in the display's pixels.
    pub fn pointer(&mut self, e: &PointerEvent, at: Point, tx: &mut Tx) -> bool {
        match e.phase {
            PointerPhase::Hover => {
                let next_handle = if (self.tool == Tool::Select || self.tool.is_shape())
                    && let Some(mark) = self.selected_mark()
                {
                    mark.hit_handle(at, HANDLE_REACH * self.scale)
                } else {
                    None
                };
                let handle_changed = std::mem::replace(&mut self.hovered_handle, next_handle) != next_handle;
                let near = self.grip(at);
                let grip_changed = std::mem::replace(&mut self.near, near) != near;
                return handle_changed || grip_changed;
            }
            PointerPhase::Down if e.button == Mouse::Right => {
                if self.typing.take().is_some() {
                    return true;
                }
                let mut snap = false;
                return self.erase_at(at, &mut snap);
            }
            PointerPhase::Down if e.button == Mouse::Left => {
                let typed = self.typing.is_some();
                self.finish_text();
                self.convert_open = false;
                // Prioritize resize handles on a selected mark even near the capture area's edge.
                if (self.tool == Tool::Select || self.tool.is_shape())
                    && self.try_begin_resize_selected(at)
                {
                    return true;
                }
                match self.grip(at) {
                    Some((0, 0)) => self.press(at, typed, tx),
                    Some(edge) => {
                        self.selected = None;
                        self.hovered_handle = None;
                        self.held = Some(Held::Edge(edge, self.area));
                    }
                    None => {}
                }
            }
            PointerPhase::Move | PointerPhase::Up => {
                let Some(mut held) = self.held.take() else {
                    return false;
                };
                match &mut held {
                    Held::Edge(grip, before) => {
                        let travel = e.travel();
                        let by = (travel.x * self.scale, travel.y * self.scale);
                        let area = marks::drag(*before, *grip, by, None, self.screen);
                        let (x, y) = (area.left.round(), area.top.round());
                        self.area = Rect::new(
                            x,
                            y,
                            (area.right.round() - x).max(1.0),
                            (area.bottom.round() - y).max(1.0),
                        );
                    }
                    Held::Drawing { .. } => {
                        if let Some(mark) = self.marks.last_mut() {
                            mark.shape.extend(at, e.mods.shift);
                        }
                    }
                    Held::Moving {
                        index,
                        last,
                        snapshot_taken,
                    } => {
                        let dx = at.x - last.x;
                        let dy = at.y - last.y;
                        if dx.hypot(dy) >= 0.5 && *index < self.marks.len() {
                            if !*snapshot_taken {
                                self.snapshot_undo();
                                *snapshot_taken = true;
                            }
                            self.marks[*index].shape.shift(dx, dy);
                            *last = at;
                        }
                    }
                    Held::Resizing {
                        index,
                        handle,
                        original,
                        orig_bounds,
                        snapshot_taken,
                    } => {
                        if *index < self.marks.len() {
                            let updated = Mark::resized_from(
                                original,
                                *orig_bounds,
                                *handle,
                                at,
                                e.mods.shift,
                            );
                            if self.marks[*index] != updated {
                                if !*snapshot_taken {
                                    self.snapshot_undo();
                                    *snapshot_taken = true;
                                }
                                self.marks[*index] = updated;
                            }
                        }
                    }
                    Held::Erasing { snapshot_taken } => {
                        self.erase_at(at, snapshot_taken);
                    }
                }
                self.held = Some(held);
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
        match self.tool {
            Tool::Select => {
                if self.try_begin_resize_selected(at) {
                    return;
                }
                if let Some(index) = self.hit_topmost(at) {
                    self.selected = Some(index);
                    self.hovered_handle = None;
                    self.held = Some(Held::Moving {
                        index,
                        last: at,
                        snapshot_taken: false,
                    });
                } else if let Some(index) = self.selected.filter(|&i| i < self.marks.len())
                    && self.marks[index].selection_bounds().inflate(6.0 * self.scale).contains(at)
                {
                    self.hovered_handle = None;
                    self.held = Some(Held::Moving {
                        index,
                        last: at,
                        snapshot_taken: false,
                    });
                } else {
                    self.selected = None;
                    self.hovered_handle = None;
                }
                return;
            }
            Tool::Eraser => {
                self.selected = None;
                self.hovered_handle = None;
                let mut snap = false;
                self.erase_at(at, &mut snap);
                self.held = Some(Held::Erasing { snapshot_taken: snap });
                return;
            }
            // A press beside the text being typed ends it, rather than starting another.
            Tool::Text if typed => return,
            Tool::Text => {
                self.selected = None;
                self.hovered_handle = None;
                let size = self.mark(Shape::Pen(Vec::new())).text_size();
                self.typing = Some((Point::new(at.x, at.y - size * 0.7), String::new()));
                tx.focus("typing");
                return;
            }
            _ => {}
        }

        let snapshot_before = self.marks.clone();
        let is_shape = self.tool.is_shape();
        let shape = match self.tool {
            Tool::Arrow => Shape::Arrow(at, at),
            Tool::Line => Shape::Line(at, at),
            Tool::Box => Shape::Box(at, at),
            Tool::Ellipse => Shape::Ellipse(at, at),
            Tool::Diamond => Shape::Diamond(at, at),
            Tool::Pen => Shape::Pen(vec![at]),
            Tool::Highlight => Shape::Highlight(vec![at]),
            Tool::Step => Shape::Step(at, marks::next_step(&self.marks)),
            Tool::Blur => Shape::Blur(at, at),
            Tool::Cover => Shape::Cover(at, at),
            Tool::Select | Tool::Text | Tool::Eraser => unreachable!(),
        };
        self.selected = None;
        self.hovered_handle = None;
        self.marks.push(self.mark(shape));
        self.held = Some(Held::Drawing {
            snapshot_before,
            is_shape,
        });
    }

    fn release(&mut self) {
        if let Some(Held::Drawing {
            snapshot_before,
            is_shape,
        }) = self.held.take()
        {
            if self.marks.pop_if(|mark| mark.is_speck()).is_some() {
                return;
            }
            if let Some(last) = self.marks.last_mut() {
                last.shape.simplify(0.70 * self.scale);
            }
            self.push_undo(snapshot_before);
            if is_shape && !self.marks.is_empty() {
                // Auto-select newly drawn shapes so resize handles and Convert light up immediately.
                self.selected = Some(self.marks.len() - 1);
            }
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
            KeyCode::ESCAPE if self.convert_open => self.convert_open = false,
            KeyCode::ESCAPE if self.selected.take().is_some() => self.hovered_handle = None,
            KeyCode::ESCAPE => return (Handled::Yes, Some(Leave::Back)),
            KeyCode::ENTER => return (Handled::Yes, Some(Leave::Done)),
            KeyCode::DELETE | KeyCode::BACKSPACE if self.delete_selected() => {}
            _ if ctrl && key == KeyCode::of('C') => return (Handled::Yes, Some(Leave::Done)),
            _ if ctrl && key == KeyCode::of('Z') => self.undo(!tx.modifiers().shift),
            _ if ctrl && key == KeyCode::of('Y') => self.undo(false),
            _ if !ctrl && key == KeyCode::of('F') => {
                self.filled = !self.filled;
                let f = self.filled;
                self.restyle_selected(None, None, Some(f));
            }
            _ if !ctrl && key == KeyCode::of('C') && self.selected_shape_kind().is_some() => {
                self.convert_open = !self.convert_open;
            }
            // Keep 'B' as a familiar alias for Box alongside 'R'.
            _ if !ctrl && key == KeyCode::of('B') => {
                self.tool = Tool::Box;
                self.convert_open = false;
            }
            _ => match TOOLS.iter().find(|(_, letter, ..)| !ctrl && key == KeyCode::of(*letter)) {
                Some((tool, ..)) => {
                    self.tool = *tool;
                    if *tool != Tool::Select {
                        self.selected = None;
                        self.hovered_handle = None;
                        self.convert_open = false;
                    }
                }
                None => return (Handled::No, None),
            },
        }
        (Handled::Yes, None)
    }

    /// The marks and the dots on the area's edge, over the frozen picture.
    pub fn draw(&self, picture: &Image) -> Vec<Op> {
        let paper = Paper {
            picture,
            full: self.screen,
            origin: Point::new(0.0, 0.0),
            k: 1.0,
        };
        let mut inside = Vec::new();
        for mark in marks::ordered(&self.marks) {
            mark.draw(&mut inside, &paper);
        }
        let mut ops = vec![Op::Clipped {
            rect: self.area,
            ops: inside.into(),
        }];
        let size = (DOT * self.scale).round();
        let middle = self.area.center();
        for x in [self.area.left, middle.x, self.area.right] {
            for y in [self.area.top, middle.y, self.area.bottom] {
                if (x, y) == (middle.x, middle.y) {
                    continue;
                }
                let dot = Rect::new((x - size / 2.0).round(), (y - size / 2.0).round(), size, size);
                let edge = Rgba::new(0.0, 0.0, 0.0, 0.35);
                ops.push(Op::Fill {
                    rect: dot.inflate(self.scale),
                    radius: size / 2.0 + self.scale,
                    color: edge,
                });
                ops.push(Op::Fill {
                    rect: dot,
                    radius: size / 2.0,
                    color: Rgba::new(1.0, 1.0, 1.0, 1.0),
                });
            }
        }
        ops
    }

    /// Seeds sample shapes for `--fixture sketch` visual inspection.
    pub fn seed_fixture(&mut self) {
        let a = self.area;
        let p = |fx: f32, fy: f32| Point::new(a.left + a.width() * fx, a.top + a.height() * fy);
        let w = marks::line_width(self.screen);
        self.marks = vec![
            Mark {
                shape: Shape::Highlight(vec![p(0.08, 0.22), p(0.32, 0.21), p(0.50, 0.23)]),
                colour: COLOURS[2].1,
                width: w,
                filled: false,
            },
            Mark {
                shape: Shape::Box(p(0.10, 0.34), p(0.38, 0.68)),
                colour: COLOURS[4].1,
                width: w,
                filled: true,
            },
            Mark {
                shape: Shape::Arrow(p(0.40, 0.51), p(0.60, 0.51)),
                colour: COLOURS[0].1,
                width: w * 1.1,
                filled: false,
            },
            Mark {
                shape: Shape::Diamond(p(0.63, 0.30), p(0.90, 0.72)),
                colour: COLOURS[3].1,
                width: w,
                filled: true,
            },
        ];
        self.tool = Tool::Select;
        self.selected = Some(3);
    }

    /// Selected mark overlay drawn with the active theme accent inside `el::paint`.
    pub fn selection_overlay(&self) -> Option<SelectionOverlay> {
        let mark = self.selected_mark()?.clone();
        let active_handle = match &self.held {
            Some(Held::Resizing { handle, .. }) => Some(*handle),
            _ => self.hovered_handle,
        };
        Some(SelectionOverlay {
            area: self.area,
            screen: self.screen,
            scale: self.scale,
            mark,
            active_handle,
        })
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

    /// The tools, colors, convert picker, and what to do with it: under the area, or where there is room.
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
        let glyph = |icon| el::icon(icon).size(16.0);
        let selected_shape = self.selected_shape_kind();
        let show_convert = self.convert_open && selected_shape.is_some();

        let (left, right) = (self.area.left / self.scale, self.area.right / self.scale);
        let (under, over) = (
            self.area.bottom / self.scale + APART,
            self.area.top / self.scale - APART - BAR,
        );
        let y = if under + BAR + 8.0 <= screen.1 {
            under
        } else if over >= 8.0 {
            over
        } else {
            self.area.bottom / self.scale - APART - BAR
        };

        if let Some(current) = selected_shape.filter(|_| show_convert) {
            let wide = 560.0_f32.min(screen.0 - 16.0);
            let x = ((left + right - wide) / 2.0)
                .min(screen.0 - wide - 8.0)
                .max(8.0);
            let shapes = ShapeKind::ALL.map(|kind| {
                let icon = match kind {
                    ShapeKind::Box => icons::SQUARE,
                    ShapeKind::Ellipse => icons::ELLIPSE,
                    ShapeKind::Diamond => icons::DIAMOND,
                    ShapeKind::Arrow => icons::ARROW,
                    ShapeKind::Line => icons::LINE,
                };
                let active = kind == current;
                parts::chosen(
                    row()
                        .key(kind.label())
                        .h(30.0)
                        .pad_x(10.0)
                        .gap(6.0)
                        .radius(9.0)
                        .align(Align::Center)
                        .justify(Justify::Center)
                        .role(Role::Button)
                        .label(kind.label())
                        .tooltip(format!("Convert to {}", kind.label()))
                        .color(token::LABEL)
                        .cascade_ink(),
                    active,
                )
                .child(el::icon(icon).size(15.0))
                .child(text(kind.label()).font(TextRole::Callout))
                .on_press(move |m: &mut Picker| m.sketching(|s| s.convert_selected(kind)))
            });
            let back = button("convert-close", "Back to tools (Esc)".into(), false, glyph(Icon::Close))
                .on_press(|m: &mut Picker| m.sketching(|s| s.convert_open = false));
            return row()
                .key("marks")
                .absolute(x.round(), y.round())
                .w(wide)
                .h(BAR)
                .pad_x(10.0)
                .gap(6.0)
                .radius(14.0)
                .align(Align::Center)
                .justify(Justify::Between)
                .fill(el::Paint::Theme(|t| t.color.elevated.with_alpha(1.0)))
                .shadow_level(ShadowLevel::Popover)
                .cursor(Cursor::Arrow)
                .on_pointer(|_, _, _| true)
                .child(text("Convert to").font(TextRole::Callout).color(token::SECONDARY))
                .child(row().gap(4.0).align(Align::Center).children(shapes))
                .child(back);
        }

        let tools = TOOLS.map(|(tool, letter, icon, name)| {
            button(name, format!("{name} ({letter})"), tool == self.tool, glyph(icon)).on_press(
                move |m: &mut Picker| {
                    m.sketching(|s| {
                        s.finish_text();
                        s.tool = tool;
                        if tool != Tool::Select {
                            s.selected = None;
                            s.hovered_handle = None;
                            s.convert_open = false;
                        }
                    });
                },
            )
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
                .on_press(move |m: &mut Picker| {
                    m.sketching(|s| {
                        s.colour = i;
                        s.restyle_selected(Some(COLOURS[i].1), None, None);
                    })
                })
                .child(el().size(13.0).radius(6.5).fill(*colour).border(1.0, token::SEPARATOR))
        });
        let (width, thick) = WIDTHS[self.width];
        let line = el().w(15.0).h((thick * 3.0).round()).radius(3.0).fill(token::LABEL);
        let thickness = button("width", format!("{width} lines (wheel)"), false, line).on_press(|m: &mut Picker| {
            m.sketching(|s| {
                s.width = (s.width + 1) % WIDTHS.len();
                let w = s.width;
                s.restyle_selected(None, Some(w), None);
            })
        });
        let fill = button(
            "fill",
            if self.filled {
                "Shape fill: on (F)".into()
            } else {
                "Shape fill: outline (F)".into()
            },
            self.filled,
            glyph(icons::FILL),
        )
        .on_press(|m: &mut Picker| {
            m.sketching(|s| {
                s.filled = !s.filled;
                let f = s.filled;
                s.restyle_selected(None, None, Some(f));
            })
        });
        let convert = parts::enabled(
            button(
                "convert",
                match selected_shape {
                    Some(k) => format!("Convert {} to another shape (C)", k.label()),
                    None => "Convert shape (select a shape first)".into(),
                },
                false,
                glyph(icons::CONVERT),
            )
            .on_press(|m: &mut Picker| {
                m.sketching(|s| {
                    if s.selected_shape_kind().is_some() {
                        s.convert_open = !s.convert_open;
                    }
                })
            }),
            selected_shape.is_some(),
        );
        let undo = parts::enabled(
            button("undo", "Undo (Ctrl+Z)".into(), false, glyph(Icon::Undo))
                .on_press(|m: &mut Picker| m.sketching(|s| s.undo(true))),
            !self.undo_stack.is_empty(),
        );
        let close = button("back", "Choose another area (Esc)".into(), false, glyph(Icon::Close))
            .on_press(|m: &mut Picker| m.leave(Leave::Back));
        let done = Button::new("Done")
            .key("done")
            .on_press(|m: &mut Picker| m.leave(Leave::Done))
            .build()
            .tooltip("Keep it (Enter)");

        // The least it needs; where a display has less, the colors give way.
        let all = 24.0
            + TOOL * (TOOLS.len() as f32 + 5.0)
            + 2.0 * (TOOLS.len() as f32 + 6.0)
            + COLOUR * COLOURS.len() as f32
            + 64.0
            + 36.0;
        let roomy = screen.0 >= all + 16.0;
        let wide = if roomy { all } else { (all - COLOUR * COLOURS.len() as f32).min(screen.0 - 16.0) };
        let x = ((left + right - wide) / 2.0)
            .min(screen.0 - wide - 8.0)
            .max(8.0);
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
            .children(roomy.then(|| row().gap(1.0).children(colours)))
            .child(thickness)
            .child(fill)
            .child(parts::rule())
            .child(convert)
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
        assert_eq!((s.marks.len(), s.redo_stack.len()), (1, 2));
        s.undo(false);
        s.typing = Some((at, " Here ".into()));
        let marks = s.finish();
        assert_eq!(marks[0].shape, Shape::Arrow(Point::new(20.0, 10.0), Point::new(80.0, 40.0)));
        assert_eq!(marks[1].shape, Shape::Step(Point::new(20.0, 10.0), 1));
        assert_eq!(marks[2].shape, Shape::Text(Point::new(20.0, 10.0), "Here".into()));
    }

    #[test]
    fn newly_drawn_shape_can_be_resized_and_converted_without_deselecting() {
        let mut s = Sketch::new(Rect::new(0.0, 0.0, 600.0, 400.0), (600.0, 400.0), 1.0);
        let mut tx = Tx::default();
        s.tool = Tool::Box;
        s.press(Point::new(100.0, 100.0), false, &mut tx);
        s.marks.last_mut().unwrap().shape.extend(Point::new(220.0, 180.0), false);
        s.release();
        assert_eq!(s.selected, Some(0));
        assert_eq!(s.selected_shape_kind(), Some(ShapeKind::Box));

        // Grabbing SE handle starts Resizing instead of releasing the shape.
        assert!(s.try_begin_resize_selected(Point::new(220.0, 180.0)));
        assert!(matches!(s.held, Some(Held::Resizing { handle: Handle::SouthEast, .. })));

        // Convert selected Box to Diamond and undo back to Box.
        s.held = None;
        s.convert_selected(ShapeKind::Diamond);
        assert_eq!(s.selected_shape_kind(), Some(ShapeKind::Diamond));
        s.undo(true);
        assert_eq!(s.marks[0].shape_kind(), Some(ShapeKind::Box));
    }
}
