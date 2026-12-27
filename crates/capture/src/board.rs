//! Live Transparency Board inside `glaze-capture`: draw shapes, arrows, highlights, text and
//! numbered steps directly over any fullscreen, borderless or windowed application without
//! freezing the screen.
//!
//! Built on two coordinated `glaze_app::Overlay` views:
//! - [`BoardCanvas`]: full-monitor transparent surface (non-activating, click-through when pinned).
//! - [`BoardToolbar`]: draggable Glaze-native floating toolbar (collapses to a compact pill when
//!   pinned) sharing state with the canvas via `Rc<RefCell<BoardCore>>`.

use crate::board_store::{Backdrop, BoardSession, MAX_BOARDS, Store};
use anyhow::{Context, Result};
use glaze_app::{
    Model, Overlay, Place, Window,
    glaze_ui::{
        Button as Mouse, Cursor, Event, Image, Op, Point, Rect, Rgba, Role, ShadowLevel, SurfaceId,
        TextRole,
        el::{
            self, Align, Axis, El, Handled, Justify, KeyCode, PointerEvent, PointerPhase, Tx, col,
            el, row, text, text_input, token,
        },
        icons::Icon,
    },
    icons,
    kit::{Button, ButtonKind},
    marks::{self, COLOURS, Handle, Mark, Paper, Shape, ShapeKind, WIDTHS},
    parts,
};
use glaze_desktop::Monitor;
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
    },
};

const HANDLE_REACH: f32 = 12.0;
const MAX_UNDO: usize = 80;
const SAVE_DEBOUNCE: Duration = Duration::from_millis(800);
const STATUS_TTL: Duration = Duration::from_secs(4);
const EXPANDED_WIDTH: f32 = 772.0;
const EXPANDED_HEIGHT: f32 = 122.0;
const PINNED_WIDTH: f32 = 336.0;
const PINNED_HEIGHT: f32 = 46.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Select,
    Pen,
    Highlight,
    Line,
    Arrow,
    Box,
    Ellipse,
    Diamond,
    Text,
    Step,
    Eraser,
}

impl Tool {
    fn is_shape(self) -> bool {
        matches!(
            self,
            Self::Line | Self::Arrow | Self::Box | Self::Ellipse | Self::Diamond
        )
    }

    fn supports_fill(self) -> bool {
        matches!(self, Self::Box | Self::Ellipse | Self::Diamond)
    }
}

const TOOLS: [(Tool, char, Icon, &str); 11] = [
    (Tool::Select, 'V', icons::SELECT, "Select & resize"),
    (Tool::Pen, 'P', Icon::Edit, "Pen"),
    (Tool::Highlight, 'H', icons::HIGHLIGHTER, "Highlight"),
    (Tool::Line, 'L', icons::LINE, "Line"),
    (Tool::Arrow, 'A', icons::ARROW, "Arrow"),
    (Tool::Box, 'R', icons::SQUARE, "Box"),
    (Tool::Ellipse, 'O', icons::ELLIPSE, "Ellipse"),
    (Tool::Diamond, 'D', icons::DIAMOND, "Diamond"),
    (Tool::Text, 'T', icons::TEXT, "Text"),
    (Tool::Step, 'N', icons::NUMBERED, "Numbered step"),
    (Tool::Eraser, 'E', icons::ERASER, "Eraser"),
];

enum Held {
    Drawing {
        snapshot_before: Vec<Mark>,
        is_shape: bool,
    },
    Moving {
        index: usize,
        last: Point,
        snapshot_taken: bool,
    },
    Resizing {
        index: usize,
        handle: Handle,
        original: Mark,
        orig_bounds: Rect,
        snapshot_taken: bool,
    },
    Erasing {
        snapshot_taken: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoardRequest {
    Close,
    Share,
    Copy,
    NextMonitor,
    FocusCanvas,
    FocusToolbar,
    WindowsCapturePass,
}

/// High-level action surfaced by [`BoardHost::step`] to `session.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardAction {
    Close,
    Share,
    Copy,
}

/// Snapshot of everything needed to composite and export the active Transparency Board.
pub struct ExportSnapshot {
    pub monitor: Monitor,
    pub backdrop: Option<Rgba>,
    pub marks: Vec<Mark>,
    pub board_name: String,
    pub owner: HWND,
}

struct BoardCore {
    session: BoardSession,
    monitor_size: (f32, f32),
    scale: f32,
    monitors_count: usize,
    tool: Tool,
    colour: usize,
    width: usize,
    filled: bool,
    selected: Option<usize>,
    convert_open: bool,
    hovered_handle: Option<Handle>,
    held: Option<Held>,
    typing: Option<(Point, String)>,
    undo_stack: VecDeque<Vec<Mark>>,
    redo_stack: VecDeque<Vec<Mark>>,
    pinned: bool,
    capturing_externally: bool,
    status: Option<(String, Instant)>,
    dirty_since: Option<Instant>,
    request: Option<BoardRequest>,
    canvas_gen: u64,
    toolbar_gen: u64,
    dummy_picture: Arc<Image>,
}

impl BoardCore {
    fn new(
        session: BoardSession,
        monitor_size: (f32, f32),
        scale: f32,
        monitors_count: usize,
        restored: bool,
    ) -> Self {
        let status = restored.then(|| {
            let count = session.boards.len();
            let line = if count == 1 {
                "Restored board from this boot session".into()
            } else {
                format!("Restored {count} boards from this boot session")
            };
            (line, Instant::now() + STATUS_TTL)
        });
        Self {
            session,
            monitor_size,
            scale: scale.max(1.0),
            monitors_count,
            tool: Tool::Pen,
            colour: 0,
            width: 1,
            filled: false,
            selected: None,
            convert_open: false,
            hovered_handle: None,
            held: None,
            typing: None,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            pinned: false,
            capturing_externally: false,
            status,
            dirty_since: None,
            request: None,
            canvas_gen: 1,
            toolbar_gen: 1,
            dummy_picture: Arc::new(Image {
                width: 1,
                height: 1,
                pixels: vec![0, 0, 0, 0],
            }),
        }
    }

    fn touch_canvas(&mut self) {
        self.canvas_gen = self.canvas_gen.wrapping_add(1);
    }

    fn touch_toolbar(&mut self) {
        self.toolbar_gen = self.toolbar_gen.wrapping_add(1);
    }

    fn touch_both(&mut self) {
        self.touch_canvas();
        self.touch_toolbar();
    }

    fn mark_dirty(&mut self) {
        self.dirty_since.get_or_insert_with(Instant::now);
        self.touch_both();
    }

    fn say(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), Instant::now() + STATUS_TTL));
        self.touch_toolbar();
    }

    fn marks(&self) -> &[Mark] {
        &self.session.active_board().marks
    }

    fn marks_mut(&mut self) -> &mut Vec<Mark> {
        &mut self.session.active_board_mut().marks
    }

    fn selected_mark(&self) -> Option<&Mark> {
        let idx = self.selected?;
        self.marks().get(idx)
    }

    fn selected_convertible_kind(&self) -> Option<ShapeKind> {
        self.selected_mark().and_then(Mark::shape_kind)
    }

    fn make_mark(&self, shape: Shape) -> Mark {
        let base = marks::line_width(self.monitor_size);
        let filled = self.filled && matches!(shape, Shape::Box(..) | Shape::Ellipse(..) | Shape::Diamond(..));
        Mark {
            shape,
            colour: COLOURS[self.colour].1,
            width: base * WIDTHS[self.width].1,
            filled,
        }
    }

    fn push_undo_snapshot(&mut self, snapshot: Vec<Mark>) {
        if self.undo_stack.len() >= MAX_UNDO {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(snapshot);
        self.redo_stack.clear();
    }

    fn snapshot_undo(&mut self) {
        let snap = self.marks().to_vec();
        self.push_undo_snapshot(snap);
    }

    fn undo(&mut self) -> bool {
        self.typing = None;
        self.held = None;
        let Some(prev) = self.undo_stack.pop_back() else {
            return false;
        };
        let current = std::mem::replace(self.marks_mut(), prev);
        self.redo_stack.push_back(current);
        self.selected = None;
        self.convert_open = false;
        self.hovered_handle = None;
        self.mark_dirty();
        true
    }

    fn redo(&mut self) -> bool {
        self.typing = None;
        self.held = None;
        let Some(next) = self.redo_stack.pop_back() else {
            return false;
        };
        let current = std::mem::replace(self.marks_mut(), next);
        self.undo_stack.push_back(current);
        self.selected = None;
        self.convert_open = false;
        self.hovered_handle = None;
        self.mark_dirty();
        true
    }

    fn clear_board(&mut self) {
        self.typing = None;
        self.held = None;
        if self.marks().is_empty() {
            return;
        }
        self.snapshot_undo();
        self.marks_mut().clear();
        self.selected = None;
        self.convert_open = false;
        self.hovered_handle = None;
        self.say("Cleared board");
        self.mark_dirty();
    }

    fn select_tool(&mut self, tool: Tool) {
        self.finish_text();
        self.tool = tool;
        self.convert_open = false;
        self.hovered_handle = None;
        if tool != Tool::Select && !tool.is_shape() {
            self.selected = None;
        }
        self.touch_both();
    }

    fn set_colour(&mut self, idx: usize) {
        self.colour = idx.min(COLOURS.len() - 1);
        if let Some(sel) = self.selected
            && sel < self.marks().len()
        {
            self.snapshot_undo();
            self.marks_mut()[sel].colour = COLOURS[self.colour].1;
            self.mark_dirty();
        } else {
            self.touch_both();
        }
    }

    fn set_width(&mut self, idx: usize) {
        self.width = idx.min(WIDTHS.len() - 1);
        if let Some(sel) = self.selected
            && sel < self.marks().len()
        {
            self.snapshot_undo();
            let w = marks::line_width(self.monitor_size) * WIDTHS[self.width].1;
            self.marks_mut()[sel].width = w;
            self.mark_dirty();
        } else {
            self.touch_both();
        }
    }

    fn toggle_fill(&mut self) {
        self.filled = !self.filled;
        let filled = self.filled;
        if let Some(sel) = self.selected
            && let Some(item) = self.marks_mut().get_mut(sel)
            && item.shape_kind().is_some_and(ShapeKind::supports_fill)
        {
            self.snapshot_undo();
            self.marks_mut()[sel].filled = filled;
            self.mark_dirty();
        } else {
            self.touch_both();
        }
    }

    fn convert_selected(&mut self, target: ShapeKind) -> bool {
        let Some(idx) = self.selected.filter(|&i| i < self.marks().len()) else {
            return false;
        };
        if self.marks()[idx].shape_kind() == Some(target) {
            self.convert_open = false;
            self.touch_toolbar();
            return false;
        }
        let mut updated = self.marks()[idx].clone();
        if !updated.convert_shape(target) {
            return false;
        }
        self.snapshot_undo();
        self.marks_mut()[idx] = updated;
        self.convert_open = false;
        self.hovered_handle = None;
        self.say(format!("Converted to {}", target.label()));
        self.mark_dirty();
        true
    }

    fn delete_selected(&mut self) -> bool {
        let Some(idx) = self.selected.take().filter(|&i| i < self.marks().len()) else {
            return false;
        };
        self.snapshot_undo();
        self.marks_mut().remove(idx);
        self.convert_open = false;
        self.hovered_handle = None;
        self.mark_dirty();
        true
    }

    fn switch_board(&mut self, index: usize) {
        if index >= self.session.boards.len() || index == self.session.active {
            return;
        }
        self.finish_text();
        self.held = None;
        self.selected = None;
        self.convert_open = false;
        self.hovered_handle = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.session.active = index;
        self.mark_dirty();
    }

    fn add_board(&mut self) {
        self.finish_text();
        self.held = None;
        if !self.session.add_board() {
            self.say(format!("Maximum {MAX_BOARDS} boards reached"));
            return;
        }
        self.selected = None;
        self.convert_open = false;
        self.hovered_handle = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        let name = self.session.active_board().name.clone();
        self.say(format!("Created {name}"));
        self.mark_dirty();
    }

    fn remove_board(&mut self, index: usize) {
        self.finish_text();
        self.held = None;
        if !self.session.remove_board(index) {
            return;
        }
        self.selected = None;
        self.convert_open = false;
        self.hovered_handle = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.mark_dirty();
    }

    fn cycle_backdrop(&mut self) {
        self.session.backdrop = self.session.backdrop.next();
        self.say(format!("Backdrop: {}", self.session.backdrop.label()));
        self.mark_dirty();
    }

    fn toggle_pin(&mut self) {
        self.finish_text();
        self.held = None;
        self.pinned = !self.pinned;
        if self.pinned {
            self.convert_open = false;
            self.hovered_handle = None;
        }
        self.touch_both();
    }

    fn finish_text(&mut self) {
        let Some((at, typed)) = self.typing.take() else {
            return;
        };
        let mark = self.make_mark(Shape::Text(at, typed.trim().into()));
        if !mark.is_speck() {
            self.snapshot_undo();
            self.marks_mut().push(mark);
            self.mark_dirty();
        } else {
            self.touch_both();
        }
        if !self.pinned {
            self.request = Some(BoardRequest::FocusToolbar);
        }
    }

    fn hit_topmost(&self, at: Point) -> Option<usize> {
        let tol = (8.0 * self.scale).max(6.0);
        self.marks().iter().rposition(|m| m.hit_test(at, tol))
    }

    fn erase_at(&mut self, at: Point, snapshot_taken: &mut bool) -> bool {
        let tol = (12.0 * self.scale).max(8.0);
        if !self.marks().iter().any(|m| m.hit_test(at, tol)) {
            return false;
        }
        if !*snapshot_taken {
            self.snapshot_undo();
            *snapshot_taken = true;
        }
        let before = self.marks().len();
        self.marks_mut().retain(|m| !m.hit_test(at, tol));
        if self.marks().len() != before {
            self.selected = None;
            self.convert_open = false;
            self.hovered_handle = None;
            self.mark_dirty();
            return true;
        }
        false
    }

    fn try_begin_resize_selected(&mut self, at: Point) -> bool {
        let Some(index) = self.selected.filter(|&i| i < self.marks().len()) else {
            return false;
        };
        let reach = HANDLE_REACH * self.scale;
        let Some(handle) = self.marks()[index].hit_handle(at, reach) else {
            return false;
        };
        let original = self.marks()[index].clone();
        let orig_bounds = original.selection_bounds();
        self.hovered_handle = Some(handle);
        self.held = Some(Held::Resizing {
            index,
            handle,
            original,
            orig_bounds,
            snapshot_taken: false,
        });
        self.touch_canvas();
        true
    }

    fn canvas_cursor(&self) -> Cursor {
        if self.pinned {
            return Cursor::Arrow;
        }
        match &self.held {
            Some(Held::Resizing { handle, .. }) => handle.cursor(),
            Some(Held::Moving { .. }) => Cursor::Arrow,
            Some(Held::Drawing { .. } | Held::Erasing { .. }) => Cursor::Crosshair,
            None => {
                if let Some(handle) = self.hovered_handle {
                    return handle.cursor();
                }
                match self.tool {
                    Tool::Select => Cursor::Arrow,
                    Tool::Text => Cursor::Text,
                    _ => Cursor::Crosshair,
                }
            }
        }
    }

    fn canvas_pointer(&mut self, e: &PointerEvent, at: Point, tx: &mut Tx) -> bool {
        if self.pinned {
            return false;
        }
        match e.phase {
            PointerPhase::Hover => {
                let next_handle = if (self.tool == Tool::Select || self.tool.is_shape())
                    && let Some(mark) = self.selected_mark()
                {
                    mark.hit_handle(at, HANDLE_REACH * self.scale)
                } else {
                    None
                };
                if std::mem::replace(&mut self.hovered_handle, next_handle) != next_handle {
                    self.touch_canvas();
                    return true;
                }
                false
            }
            PointerPhase::Down if e.button == Mouse::Right => {
                if self.typing.take().is_some() {
                    self.request = Some(BoardRequest::FocusToolbar);
                    self.touch_both();
                    return true;
                }
                let mut snap = false;
                self.erase_at(at, &mut snap)
            }
            PointerPhase::Down if e.button == Mouse::Left => {
                let was_typing = self.typing.is_some();
                self.finish_text();
                self.convert_open = false;

                if (self.tool == Tool::Select || self.tool.is_shape())
                    && self.try_begin_resize_selected(at)
                {
                    return true;
                }

                match self.tool {
                    Tool::Select => {
                        if let Some(idx) = self.hit_topmost(at) {
                            self.selected = Some(idx);
                            self.hovered_handle = None;
                            self.held = Some(Held::Moving {
                                index: idx,
                                last: at,
                                snapshot_taken: false,
                            });
                            self.touch_both();
                            true
                        } else if self.selected.take().is_some() {
                            self.hovered_handle = None;
                            self.touch_both();
                            true
                        } else {
                            false
                        }
                    }
                    Tool::Eraser => {
                        let mut snapshot_taken = false;
                        self.erase_at(at, &mut snapshot_taken);
                        self.held = Some(Held::Erasing { snapshot_taken });
                        true
                    }
                    Tool::Text => {
                        if !was_typing {
                            self.selected = None;
                            self.typing = Some((at, String::new()));
                            tx.focus("board-typing");
                            self.request = Some(BoardRequest::FocusCanvas);
                            self.touch_both();
                        }
                        true
                    }
                    Tool::Step => {
                        let n = marks::next_step(self.marks());
                        let mark = self.make_mark(Shape::Step(at, n));
                        self.snapshot_undo();
                        self.marks_mut().push(mark);
                        self.selected = Some(self.marks().len() - 1);
                        self.mark_dirty();
                        true
                    }
                    _ => {
                        let shape = match self.tool {
                            Tool::Pen => Shape::Pen(vec![at]),
                            Tool::Highlight => Shape::Highlight(vec![at]),
                            Tool::Line => Shape::Line(at, at),
                            Tool::Arrow => Shape::Arrow(at, at),
                            Tool::Box => Shape::Box(at, at),
                            Tool::Ellipse => Shape::Ellipse(at, at),
                            Tool::Diamond => Shape::Diamond(at, at),
                            Tool::Select | Tool::Text | Tool::Step | Tool::Eraser => unreachable!(),
                        };
                        let snapshot_before = self.marks().to_vec();
                        let mark = self.make_mark(shape);
                        let is_shape = self.tool.is_shape();
                        self.marks_mut().push(mark);
                        self.selected = None;
                        self.hovered_handle = None;
                        self.held = Some(Held::Drawing {
                            snapshot_before,
                            is_shape,
                        });
                        self.touch_both();
                        true
                    }
                }
            }
            PointerPhase::Move => match &mut self.held {
                Some(Held::Drawing { .. }) => {
                    let shift = tx.modifiers().shift;
                    if let Some(last) = self.marks_mut().last_mut() {
                        last.shape.extend(at, shift);
                        self.touch_canvas();
                        return true;
                    }
                    false
                }
                Some(Held::Moving {
                    index,
                    last,
                    snapshot_taken,
                }) => {
                    let (dx, dy) = (at.x - last.x, at.y - last.y);
                    if dx.abs() < 0.01 && dy.abs() < 0.01 {
                        return false;
                    }
                    *last = at;
                    let idx = *index;
                    let needs_snap = !*snapshot_taken;
                    *snapshot_taken = true;
                    if needs_snap {
                        self.snapshot_undo();
                    }
                    if let Some(mark) = self.marks_mut().get_mut(idx) {
                        mark.shape.shift(dx, dy);
                        self.mark_dirty();
                        return true;
                    }
                    false
                }
                Some(Held::Resizing {
                    index,
                    handle,
                    original,
                    orig_bounds,
                    snapshot_taken,
                }) => {
                    let idx = *index;
                    let handle = *handle;
                    let orig = original.clone();
                    let bounds = *orig_bounds;
                    let needs_snap = !*snapshot_taken;
                    *snapshot_taken = true;
                    let shift = tx.modifiers().shift;
                    if needs_snap {
                        self.snapshot_undo();
                    }
                    let resized = Mark::resized_from(&orig, bounds, handle, at, shift);
                    if let Some(slot) = self.marks_mut().get_mut(idx) {
                        *slot = resized;
                        self.mark_dirty();
                        return true;
                    }
                    false
                }
                Some(Held::Erasing { snapshot_taken }) => {
                    let mut snap = *snapshot_taken;
                    let erased = self.erase_at(at, &mut snap);
                    if let Some(Held::Erasing { snapshot_taken }) = &mut self.held {
                        *snapshot_taken = snap;
                    }
                    erased
                }
                None => false,
            },
            PointerPhase::Up | PointerPhase::Cancel => match self.held.take() {
                Some(Held::Drawing {
                    snapshot_before,
                    is_shape,
                }) => {
                    let eps = 1.25 * self.scale;
                    if let Some(last) = self.marks_mut().last_mut() {
                        last.shape.simplify(eps);
                    }
                    let is_speck = self.marks().last().is_some_and(Mark::is_speck);
                    if is_speck {
                        self.marks_mut().pop();
                        self.touch_both();
                    } else {
                        self.push_undo_snapshot(snapshot_before);
                        if is_shape {
                            self.selected = self.marks().len().checked_sub(1);
                        }
                        self.mark_dirty();
                    }
                    true
                }
                Some(Held::Moving { .. } | Held::Resizing { .. } | Held::Erasing { .. }) => {
                    self.touch_both();
                    true
                }
                None => false,
            },
            _ => false,
        }
    }

    fn key(&mut self, key: KeyCode, tx: &mut Tx) -> Handled {
        if self.typing.is_some() {
            if key == KeyCode::ESCAPE {
                self.typing = None;
                self.request = Some(BoardRequest::FocusToolbar);
                self.touch_both();
                return Handled::Yes;
            }
            return Handled::No;
        }
        let mods = tx.modifiers();
        // Plain Print Screen passes straight through to Windows Snipping Tool while temporarily
        // hiding the floating toolbar so the capture sees only the live screen + drawings.
        if key == KeyCode(0x2C) && !mods.alt && !mods.ctrl && !mods.shift {
            self.request = Some(BoardRequest::WindowsCapturePass);
            return Handled::No;
        }
        match key {
            KeyCode::TAB => {
                self.toggle_pin();
                return Handled::Yes;
            }
            KeyCode::ESCAPE => {
                if self.convert_open {
                    self.convert_open = false;
                    self.touch_toolbar();
                } else if self.selected.take().is_some() {
                    self.hovered_handle = None;
                    self.touch_both();
                } else {
                    self.request = Some(BoardRequest::Close);
                }
                return Handled::Yes;
            }
            _ if mods.ctrl && key == KeyCode::of('S') => {
                self.request = Some(BoardRequest::Share);
                return Handled::Yes;
            }
            _ if mods.ctrl && key == KeyCode::of('C') => {
                self.request = Some(BoardRequest::Copy);
                return Handled::Yes;
            }
            _ if mods.ctrl && mods.shift && key == KeyCode::of('Z') => {
                self.redo();
                return Handled::Yes;
            }
            _ if mods.ctrl && key == KeyCode::of('Z') => {
                self.undo();
                return Handled::Yes;
            }
            _ if mods.ctrl && key == KeyCode::of('Y') => {
                self.redo();
                return Handled::Yes;
            }
            _ if mods.ctrl && key == KeyCode::of('N') => {
                self.add_board();
                return Handled::Yes;
            }
            KeyCode::DELETE | KeyCode::BACKSPACE if !self.pinned => {
                if self.delete_selected() {
                    return Handled::Yes;
                }
            }
            _ if !mods.ctrl && !mods.alt => {
                if key == KeyCode::of('M') && self.monitors_count > 1 {
                    self.request = Some(BoardRequest::NextMonitor);
                    return Handled::Yes;
                }
                if key == KeyCode::of('G') {
                    self.cycle_backdrop();
                    return Handled::Yes;
                }
                if self.pinned {
                    return Handled::No;
                }
                if key == KeyCode::of('F') {
                    self.toggle_fill();
                    return Handled::Yes;
                }
                if key == KeyCode::of('C') && self.selected_convertible_kind().is_some() {
                    self.convert_open = !self.convert_open;
                    self.touch_toolbar();
                    return Handled::Yes;
                }
                if let Some((tool, ..)) = TOOLS.iter().find(|(_, ch, ..)| key == KeyCode::of(*ch)) {
                    self.select_tool(*tool);
                    return Handled::Yes;
                }
                // 1..=9 jump straight to board tabs.
                for idx in 0..9usize {
                    let ch = (b'1' + idx as u8) as char;
                    if key == KeyCode::of(ch) && idx < self.session.boards.len() {
                        self.switch_board(idx);
                        return Handled::Yes;
                    }
                }
            }
            _ => {}
        }
        Handled::No
    }

    fn wheel(&mut self, delta: f32) -> bool {
        if self.pinned {
            return false;
        }
        let next = if delta > 0.0 {
            (self.width + 1).min(WIDTHS.len() - 1)
        } else {
            self.width.saturating_sub(1)
        };
        if next != self.width {
            self.set_width(next);
            true
        } else {
            false
        }
    }

    fn active_status(&self) -> Option<&str> {
        let (msg, until) = self.status.as_ref()?;
        (Instant::now() < *until).then_some(msg.as_str())
    }

    fn footer_hint(&self) -> String {
        if let Some(msg) = self.active_status() {
            return msg.to_owned();
        }
        if self.convert_open && self.selected_convertible_kind().is_some() {
            return "Choose a shape to convert the selected element · Esc to cancel".into();
        }
        if let Some(mark) = self.selected_mark() {
            if mark.shape_kind().is_some() {
                return "Drag any handle to resize · Drag inside to move · C to convert · Del to remove".into();
            }
            return "Drag to move · Del to remove · Esc to deselect".into();
        }
        match self.tool {
            Tool::Select => "Click a mark to select & resize · Right-click any mark to erase".into(),
            Tool::Text => "Click anywhere on screen to type · Enter to place · Esc to cancel".into(),
            Tool::Eraser => "Click or drag across marks to erase · Ctrl+Z to undo".into(),
            _ => "Shift constrains angle/ratio · Right-click erases · Tab clicks through · Ctrl+S exports PNG".into(),
        }
    }

    fn canvas_draw_ops(&self) -> Vec<Op> {
        let mut ops = Vec::new();
        let paper = Paper {
            picture: &self.dummy_picture,
            full: self.monitor_size,
            origin: Point::new(0.0, 0.0),
            k: 1.0,
        };
        for mark in marks::ordered(self.marks()) {
            mark.draw(&mut ops, &paper);
        }
        ops
    }
}

/// Full-monitor live drawing surface.
pub struct BoardCanvas {
    window: Window,
    core: Rc<RefCell<BoardCore>>,
}

impl Model for BoardCanvas {
    type Message = ();
    fn window(&mut self) -> &mut Window {
        &mut self.window
    }
    fn message(&mut self, (): ()) {}

    fn view(&self) -> El<Self> {
        let core = self.core.borrow();
        let pinned = core.pinned;
        let hide_chrome = pinned || core.capturing_externally;
        let backdrop = core.session.backdrop.overlay_rgba();
        let ops = core.canvas_draw_ops();
        let scale = core.scale;
        let monitor_size = core.monitor_size;
        let dummy = core.dummy_picture.clone();
        let selected = (!hide_chrome).then(|| core.selected_mark().cloned()).flatten();
        let active_handle = match &core.held {
            Some(Held::Resizing { handle, .. }) => Some(*handle),
            _ => core.hovered_handle,
        };
        let cursor = core.canvas_cursor();
        let typing = core.typing.clone();
        let text_style = typing.as_ref().map(|(at, typed)| {
            let sample = core.make_mark(Shape::Text(*at, format!("{typed}mm").into()));
            (sample.colour, sample.text_size(), sample.bounds().width())
        });
        drop(core);

        let mut root = el()
            .key("board-canvas")
            .w_full()
            .h_full()
            .cursor(cursor)
            .on_pointer(move |m: &mut Self, e, tx| {
                tx.instant();
                let scale = m.core.borrow().scale;
                let at = Point::new(e.at.x * scale, e.at.y * scale);
                m.core.borrow_mut().canvas_pointer(e, at, tx)
            })
            .on_wheel(|m: &mut Self, e, _| m.core.borrow_mut().wheel(e.delta))
            .on_key(|m: &mut Self, key, tx| m.core.borrow_mut().key(key, tx))
            .child(
                el::paint(move |f, rect, _| {
                    if let Some(bg) = backdrop {
                        f.push(Op::Fill {
                            rect,
                            radius: 0.0,
                            color: bg,
                        });
                    } else if !hide_chrome {
                        // Layered popup windows pass through alpha == 0 pixels in Win32; a 2/255
                        // alpha floor keeps interactive drawing responsive over live windows.
                        f.push(Op::Fill {
                            rect,
                            radius: 0.0,
                            color: Rgba::new(0.0, 0.0, 0.0, 2.0 / 255.0),
                        });
                    }
                    for op in &ops {
                        f.push(op.clone());
                    }
                    if let Some(mark) = &selected {
                        let paper = Paper {
                            picture: &dummy,
                            full: monitor_size,
                            origin: Point::new(0.0, 0.0),
                            k: 1.0,
                        };
                        let mut sel_ops = Vec::new();
                        mark.draw_selection(
                            &mut sel_ops,
                            &paper,
                            scale,
                            f.theme.color.accent,
                            Rgba::new(1.0, 1.0, 1.0, 1.0),
                            active_handle,
                        );
                        for op in sel_ops {
                            f.push(op);
                        }
                    }
                })
                .absolute(0.0, 0.0)
                .w_full()
                .h_full(),
            );

        if let (Some((at, typed)), Some((colour, text_size, measured_w))) = (typing, text_style) {
            let x = (at.x / scale).clamp(8.0, (monitor_size.0 / scale - 140.0).max(8.0));
            let y = (at.y / scale).clamp(8.0, (monitor_size.1 / scale - 44.0).max(8.0));
            let w = (measured_w / scale).clamp(110.0, (monitor_size.0 / scale - x - 12.0).max(110.0));
            root = root.child(
                text_input("board-typing")
                    .value(typed.as_str())
                    .label("Board text")
                    .placeholder("Type note…")
                    .weight(600)
                    .text_size((text_size / scale).max(11.0))
                    .focus_ring(false)
                    .color(colour)
                    .absolute(x, y)
                    .w(w)
                    .on_input(|m: &mut Self, next| {
                        let mut core = m.core.borrow_mut();
                        if let Some((_, value)) = &mut core.typing {
                            *value = next.into();
                        }
                        core.touch_canvas();
                    })
                    .on_submit(|m: &mut Self, _| {
                        m.core.borrow_mut().finish_text();
                    }),
            );
        }
        root
    }
}

/// Floating draggable Glaze toolbar (or collapsed Pinned capsule).
pub struct BoardToolbar {
    window: Window,
    core: Rc<RefCell<BoardCore>>,
}

impl Model for BoardToolbar {
    type Message = ();
    fn window(&mut self) -> &mut Window {
        &mut self.window
    }
    fn message(&mut self, (): ()) {}

    fn view(&self) -> El<Self> {
        toolbar_view(&self.core, |m: &mut Self| &m.core)
    }
}

/// Shared toolbar view builder used both by the live [`BoardToolbar`] overlay and [`BoardFixture`].
fn toolbar_view<M: 'static>(
    core_rc: &Rc<RefCell<BoardCore>>,
    get: fn(&mut M) -> &Rc<RefCell<BoardCore>>,
) -> El<M> {
    let core = core_rc.borrow();
    let pinned = core.pinned;
    let active_board_idx = core.session.active;
    let active_board_name = core.session.active_board().name.clone();
    let boards: Vec<(usize, String, usize)> = core
        .session
        .boards
        .iter()
        .enumerate()
        .map(|(i, b)| (i, b.name.clone(), b.marks.len()))
        .collect();
    let can_add_board = boards.len() < MAX_BOARDS;
    let backdrop = core.session.backdrop;
    let tool = core.tool;
    let colour = core.colour;
    let width_idx = core.width;
    let filled = core.filled;
    let can_undo = !core.undo_stack.is_empty();
    let can_redo = !core.redo_stack.is_empty();
    let can_clear = !core.marks().is_empty();
    let has_multi_monitors = core.monitors_count > 1;
    let selected_kind = core.selected_convertible_kind();
    let convert_open = core.convert_open && selected_kind.is_some();
    let fill_applicable =
        tool.supports_fill() || selected_kind.is_some_and(ShapeKind::supports_fill);
    let footer = core.footer_hint();
    drop(core);

    let grip = row()
        .key("board-grip")
        .w(24.0)
        .h(30.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .cursor(Cursor::Grab)
        .tooltip("Drag toolbar")
        .child(el::icon(Icon::Grip).size(15.0).color(token::TERTIARY));

    let icon_btn = |key: String, glyph: Icon, label: &'static str, selected: bool, enabled: bool| {
        let b = row()
            .key(key)
            .size(30.0)
            .radius(8.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .role(Role::Button)
            .label(label)
            .tooltip(label)
            .cursor(Cursor::Arrow)
            .cascade_ink()
            .color(if selected { token::LABEL } else { token::SECONDARY })
            .child(el::icon(glyph).size(15.0));
        parts::enabled(parts::chosen(b, selected), enabled)
    };

    let pill_btn = |key: &'static str, glyph: Icon, title: String, hint: &'static str, selected: bool, enabled: bool| {
        let b = row()
            .key(key)
            .h(30.0)
            .pad_x(9.0)
            .gap(5.0)
            .radius(8.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .role(Role::Button)
            .label(hint)
            .tooltip(hint)
            .cursor(Cursor::Arrow)
            .cascade_ink()
            .color(if selected { token::LABEL } else { token::SECONDARY })
            .child(el::icon(glyph).size(14.0))
            .child(text(title).font(TextRole::Callout));
        parts::enabled(parts::chosen(b, selected), enabled)
    };

    if pinned {
        return row()
            .key("board-toolbar-pinned")
            .w_full()
            .h_full()
            .pad_x(8.0)
            .gap(6.0)
            .radius(15.0)
            .align(Align::Center)
            .fill(el::Paint::Theme(|t| t.color.elevated.with_alpha(1.0)))
            .border(1.0, token::SEPARATOR)
            .shadow_level(ShadowLevel::Popover)
            .cursor(Cursor::Arrow)
            .on_key(move |m: &mut M, key, tx| get(m).borrow_mut().key(key, tx))
            .child(grip)
            .child(
                text(format!("{active_board_name} · Pinned"))
                    .font(TextRole::Callout)
                    .color(token::LABEL)
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(
                Button::new("Unlock")
                    .key("board-unlock")
                    .on_press(move |m: &mut M| get(m).borrow_mut().toggle_pin())
                    .build(),
            )
            .child(
                icon_btn("board-pin-share".into(), icons::SHARE, "Share PNG (Ctrl+S)", false, true)
                    .on_press(move |m: &mut M| get(m).borrow_mut().request = Some(BoardRequest::Share)),
            )
            .child(
                icon_btn("board-pin-done".into(), Icon::Close, "Close board (Esc)", false, true)
                    .on_press(move |m: &mut M| get(m).borrow_mut().request = Some(BoardRequest::Close)),
            );
    }

    // Band 1: grip + board tabs + session actions
    let show_close_tab = boards.len() > 1;
    let board_tabs = boards.into_iter().map(|(idx, name, count)| {
        let active = idx == active_board_idx;
        let tip = if count == 0 {
            format!("{name} (empty)")
        } else {
            format!("{name} ({})", parts::counted(count, "mark", "marks"))
        };
        let label = format!("{}", idx + 1);
        let tab = row()
            .key(format!("board-tab-{idx}"))
            .h(28.0)
            .pad_x(if active && show_close_tab { 8.0 } else { 9.0 })
            .gap(4.0)
            .radius(8.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .role(Role::RadioButton)
            .label(name)
            .checked(active)
            .tooltip(tip)
            .cursor(Cursor::Arrow)
            .cascade_ink()
            .color(if active { token::LABEL } else { token::SECONDARY })
            .on_press(move |m: &mut M| get(m).borrow_mut().switch_board(idx))
            .child(text(label).font(TextRole::Callout))
            .children((active && show_close_tab).then(|| {
                row()
                    .key(format!("board-tab-close-{idx}"))
                    .size(16.0)
                    .radius(4.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .role(Role::Button)
                    .label("Close board tab")
                    .tooltip("Close this board")
                    .on_press(move |m: &mut M| get(m).borrow_mut().remove_board(idx))
                    .child(el::icon(Icon::Close).size(10.0))
            }));
        parts::chosen(tab, active)
    });

    let tabs_strip = row()
        .key("board-tabs")
        .gap(3.0)
        .align(Align::Center)
        .max_w(218.0)
        .scroll(Axis::Horizontal)
        .children(board_tabs);

    let add_tab = icon_btn(
        "board-add".into(),
        Icon::Add,
        "New board (Ctrl+N)",
        false,
        can_add_board,
    )
    .on_press(move |m: &mut M| get(m).borrow_mut().add_board());

    let band1 = row()
        .w_full()
        .h(32.0)
        .gap(4.0)
        .align(Align::Center)
        .child(grip)
        .child(tabs_strip)
        .child(add_tab)
        .child(el().grow(1.0).min_w(4.0))
        .child(
            pill_btn(
                "board-convert",
                icons::CONVERT,
                "Convert".into(),
                "Convert selected shape (C)",
                convert_open,
                selected_kind.is_some(),
            )
            .on_press(move |m: &mut M| {
                let mut core = get(m).borrow_mut();
                if core.selected_convertible_kind().is_some() {
                    core.convert_open = !core.convert_open;
                    core.touch_toolbar();
                }
            }),
        )
        .child(
            pill_btn(
                "board-backdrop",
                icons::BOARD,
                backdrop.label().into(),
                "Cycle backdrop: Clear / Dim / Dark / Light (G)",
                backdrop != Backdrop::Transparent,
                true,
            )
            .on_press(move |m: &mut M| get(m).borrow_mut().cycle_backdrop()),
        )
        .child(
            icon_btn("board-undo".into(), Icon::Undo, "Undo (Ctrl+Z)", false, can_undo)
                .on_press(move |m: &mut M| {
                    get(m).borrow_mut().undo();
                }),
        )
        .child(
            icon_btn("board-redo".into(), Icon::Redo, "Redo (Ctrl+Y)", false, can_redo)
                .on_press(move |m: &mut M| {
                    get(m).borrow_mut().redo();
                }),
        )
        .child(
            icon_btn("board-clear".into(), Icon::Delete, "Clear board", false, can_clear)
                .on_press(move |m: &mut M| get(m).borrow_mut().clear_board()),
        )
        .children(has_multi_monitors.then(|| {
            icon_btn("board-monitor".into(), Icon::Desktop, "Move to next monitor (M)", false, true)
                .on_press(move |m: &mut M| {
                    get(m).borrow_mut().request = Some(BoardRequest::NextMonitor);
                })
        }))
        .child(
            icon_btn("board-pin".into(), Icon::Pin, "Pin / Click-through (Tab)", false, true)
                .on_press(move |m: &mut M| get(m).borrow_mut().toggle_pin()),
        )
        .child(
            icon_btn("board-copy".into(), Icon::Copy, "Copy screen + board (Ctrl+C)", false, true)
                .on_press(move |m: &mut M| get(m).borrow_mut().request = Some(BoardRequest::Copy)),
        )
        .child(
            Button::new("Share")
                .key("board-share")
                .icon(icons::SHARE)
                .on_press(move |m: &mut M| get(m).borrow_mut().request = Some(BoardRequest::Share))
                .build(),
        )
        .child(
            icon_btn("board-done".into(), Icon::Close, "Done — keep session until shutdown (Esc)", false, true)
                .on_press(move |m: &mut M| get(m).borrow_mut().request = Some(BoardRequest::Close)),
        );

    // Band 2: concentric tool + style card OR inline Convert-to strip
    let band2 = if let Some(current_kind) = selected_kind.filter(|_| convert_open) {
        let targets = ShapeKind::ALL.into_iter().map(|kind| {
            let active = kind == current_kind;
            let glyph = match kind {
                ShapeKind::Box => icons::SQUARE,
                ShapeKind::Ellipse => icons::ELLIPSE,
                ShapeKind::Diamond => icons::DIAMOND,
                ShapeKind::Arrow => icons::ARROW,
                ShapeKind::Line => icons::LINE,
            };
            let cell = row()
                .key(format!("board-convert-to-{}", kind.label()))
                .h(30.0)
                .pad_x(10.0)
                .gap(6.0)
                .radius(8.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .role(Role::RadioButton)
                .label(format!("Convert to {}", kind.label()))
                .checked(active)
                .cursor(Cursor::Arrow)
                .cascade_ink()
                .color(if active { token::LABEL } else { token::SECONDARY })
                .on_press(move |m: &mut M| {
                    get(m).borrow_mut().convert_selected(kind);
                })
                .child(el::icon(glyph).size(14.0))
                .child(text(kind.label()).font(TextRole::Callout));
            parts::chosen(cell, active)
        });
        row()
            .key("board-convert-strip")
            .w_full()
            .h(40.0)
            .pad_x(10.0)
            .gap(6.0)
            .radius(10.0)
            .align(Align::Center)
            .fill(token::FILL)
            .child(
                text("Convert selected shape to")
                    .font(TextRole::Callout)
                    .color(token::SECONDARY)
                    .pad_x(4.0),
            )
            .children(targets)
            .child(el().grow(1.0))
            .child(
                Button::new("Cancel")
                    .kind(ButtonKind::Gray)
                    .key("board-convert-cancel")
                    .on_press(move |m: &mut M| {
                        let mut core = get(m).borrow_mut();
                        core.convert_open = false;
                        core.touch_toolbar();
                    })
                    .build(),
            )
    } else {
        let tools = TOOLS.into_iter().map(|(which, ch, glyph, name)| {
            let active = which == tool;
            let b = row()
                .key(format!("board-tool-{ch}"))
                .size(30.0)
                .radius(8.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .role(Role::RadioButton)
                .label(name)
                .checked(active)
                .tooltip(format!("{name} ({ch})"))
                .cursor(Cursor::Arrow)
                .cascade_ink()
                .color(if active { token::LABEL } else { token::SECONDARY })
                .on_press(move |m: &mut M| get(m).borrow_mut().select_tool(which))
                .child(el::icon(glyph).size(15.0));
            parts::chosen(b, active)
        });

        let colours = COLOURS.iter().enumerate().map(|(i, (name, swatch))| {
            let active = i == colour;
            el().key(format!("board-colour-{name}"))
                .size(22.0)
                .radius(11.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .role(Role::RadioButton)
                .label(*name)
                .tooltip(*name)
                .checked(active)
                .cursor(Cursor::Arrow)
                .border(2.0, if active { token::ACCENT } else { Rgba::TRANSPARENT.into() })
                .on_press(move |m: &mut M| get(m).borrow_mut().set_colour(i))
                .child(
                    el().size(14.0)
                        .radius(7.0)
                        .fill(*swatch)
                        .border(1.0, token::SEPARATOR),
                )
        });

        let widths = WIDTHS.iter().enumerate().map(|(i, (name, _))| {
            let active = i == width_idx;
            let dot = [4.0, 6.5, 9.5][i];
            let b = row()
                .key(format!("board-width-{name}"))
                .size(26.0)
                .radius(7.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .role(Role::RadioButton)
                .label(*name)
                .tooltip(format!("{name} stroke"))
                .checked(active)
                .cursor(Cursor::Arrow)
                .on_press(move |m: &mut M| get(m).borrow_mut().set_width(i))
                .child(
                    el().size(dot)
                        .radius(dot / 2.0)
                        .fill(if active { token::ACCENT } else { token::SECONDARY }),
                );
            parts::chosen(b, active)
        });

        let fill_btn = pill_btn(
            "board-fill",
            icons::FILL,
            "Fill".into(),
            "Toggle translucent shape fill (F)",
            filled && fill_applicable,
            fill_applicable,
        )
        .on_press(move |m: &mut M| get(m).borrow_mut().toggle_fill());

        row()
            .key("board-tools-card")
            .w_full()
            .h(40.0)
            .pad_x(8.0)
            .gap(2.0)
            .radius(10.0)
            .align(Align::Center)
            .fill(token::FILL)
            .children(tools)
            .child(parts::rule())
            .child(row().gap(2.0).align(Align::Center).children(colours))
            .child(parts::rule())
            .child(row().gap(2.0).align(Align::Center).children(widths))
            .child(parts::rule())
            .child(fill_btn)
    };

    col()
        .key("board-toolbar")
        .w_full()
        .h_full()
        .pad_x(10.0)
        .pad_y(8.0)
        .gap(6.0)
        .radius(15.0)
        .fill(el::Paint::Theme(|t| t.color.elevated.with_alpha(1.0)))
        .border(1.0, token::SEPARATOR)
        .shadow_level(ShadowLevel::Popover)
        .cursor(Cursor::Arrow)
        .on_key(move |m: &mut M, key, tx| get(m).borrow_mut().key(key, tx))
        .child(band1)
        .child(band2)
        .child(
            row()
                .w_full()
                .h(18.0)
                .pad_x(6.0)
                .align(Align::Center)
                .child(
                    text(footer)
                        .font(TextRole::Footnote)
                        .color(token::SECONDARY)
                        .grow(1.0)
                        .min_w(0.0),
                ),
        )
}

struct CapturePass {
    started: Instant,
    next_poll: Instant,
    saw_overlay: bool,
    was_pinned: bool,
}

/// Live Transparency Board session controller hosted inside `glaze-capture`'s event loop.
pub struct BoardHost {
    store: Store,
    monitors: Vec<Monitor>,
    monitor_index: usize,
    core: Rc<RefCell<BoardCore>>,
    canvas: Overlay<BoardCanvas>,
    toolbar: Overlay<BoardToolbar>,
    toolbar_place: Place,
    drag: Option<(i32, i32)>,
    was_pinned: bool,
    capture_pass: Option<CapturePass>,
    last_canvas_gen: u64,
    last_toolbar_gen: u64,
}

impl BoardHost {
    /// Opens the live Transparency Board on `preferred_monitor` (or the monitor holding the pointer).
    pub fn open(preferred_monitor: Option<usize>) -> Result<Self> {
        let monitors = glaze_desktop::monitor_infos();
        anyhow::ensure!(!monitors.is_empty(), "No active display found for Transparency Board");
        let pointer = crate::screen::pointer();
        let monitor_index = preferred_monitor
            .filter(|&i| i < monitors.len())
            .or_else(|| {
                monitors.iter().position(|m| {
                    pointer.0 >= m.rect.x
                        && pointer.0 < m.rect.x + m.rect.width
                        && pointer.1 >= m.rect.y
                        && pointer.1 < m.rect.y + m.rect.height
                })
            })
            .unwrap_or(0);
        let monitor = &monitors[monitor_index];
        let scale = (monitor.dpi as f32 / 96.0).max(1.0);
        let monitor_size = (monitor.rect.width as f32, monitor.rect.height as f32);

        let store = Store::open().context("opening boot-scoped board session")?;
        let (session, restored) = store.load();
        let core = Rc::new(RefCell::new(BoardCore::new(
            session,
            monitor_size,
            scale,
            monitors.len(),
            restored,
        )));

        let canvas_place = Place {
            at: (monitor.rect.x, monitor.rect.y),
            size: (monitor.rect.width as u32, monitor.rect.height as u32),
            scale,
        };
        let toolbar_place = default_toolbar_place(monitor, scale, false);

        let canvas = Overlay::new(
            "Transparency Board",
            false,
            BoardCanvas {
                window: Window::default(),
                core: core.clone(),
            },
            canvas_place,
        )?;
        let toolbar = Overlay::new(
            "Transparency Board Toolbar",
            true,
            BoardToolbar {
                window: Window::default(),
                core: core.clone(),
            },
            toolbar_place,
        )?;
        raise_topmost(toolbar.hwnd());

        let (c_gen, t_gen) = {
            let c = core.borrow();
            (c.canvas_gen, c.toolbar_gen)
        };
        Ok(Self {
            store,
            monitors,
            monitor_index,
            core,
            canvas,
            toolbar,
            toolbar_place,
            drag: None,
            was_pinned: false,
            capture_pass: None,
            last_canvas_gen: c_gen,
            last_toolbar_gen: t_gen,
        })
    }

    /// Temporarily hides only the floating toolbar and enables canvas click-through so Windows'
    /// own capture engine (`Win+Shift+S` / `Print Screen`) captures the live screen + drawings
    /// cleanly without toolbar clutter, then restores automatically when Windows Snipping Tool
    /// finishes.
    pub fn begin_windows_capture_pass(&mut self) {
        {
            let mut core = self.core.borrow_mut();
            core.finish_text();
            core.capturing_externally = true;
            core.touch_canvas();
        }
        let was_pinned = self
            .capture_pass
            .as_ref()
            .map_or(self.was_pinned, |p| p.was_pinned);
        self.toolbar.visible(false);
        self.canvas.click_through(true);
        self.sync_views();
        let _ = self.canvas.frame();
        let now = Instant::now();
        self.capture_pass = Some(CapturePass {
            started: now,
            next_poll: now + Duration::from_millis(150),
            saw_overlay: false,
            was_pinned,
        });
    }

    pub fn visible(&self, show: bool) {
        self.canvas.visible(show);
        self.toolbar.visible(show && self.capture_pass.is_none());
        if show && self.capture_pass.is_none() {
            raise_topmost(self.toolbar.hwnd());
        }
    }

    pub fn say(&mut self, msg: impl Into<String>) {
        self.core.borrow_mut().say(msg);
        self.sync_views();
    }

    /// Snapshots the active board + monitor geometry for composited PNG export / copy.
    pub fn export_snapshot(&self) -> ExportSnapshot {
        let mut core = self.core.borrow_mut();
        core.finish_text();
        let monitor = self.monitors[self.monitor_index].clone();
        ExportSnapshot {
            monitor,
            backdrop: core.session.backdrop.overlay_rgba(),
            marks: core.marks().to_vec(),
            board_name: core.session.active_board().name.clone(),
            owner: self.toolbar.hwnd(),
        }
    }

    pub fn flush_save(&mut self) {
        let mut core = self.core.borrow_mut();
        core.finish_text();
        core.dirty_since = None;
        if let Err(error) = self.store.save(&core.session) {
            log::warn!("saving transparency board session: {error:#}");
        }
    }

    pub fn reset_session(&mut self) {
        crate::board_store::clear_all();
        let mut core = self.core.borrow_mut();
        core.typing = None;
        core.held = None;
        core.selected = None;
        core.convert_open = false;
        core.hovered_handle = None;
        core.undo_stack.clear();
        core.redo_stack.clear();
        core.session = BoardSession::default();
        core.dirty_since = None;
        core.say("Board session cleared");
        core.touch_both();
    }

    pub fn input(&mut self, id: SurfaceId, event: &Event) {
        if id == self.toolbar.id() {
            match event {
                Event::Close => {
                    self.core.borrow_mut().request = Some(BoardRequest::Close);
                    return;
                }
                Event::Press(p, Mouse::Left) if p.at.x <= 34.0 && p.at.y <= 46.0 => {
                    self.drag = Some((
                        p.screen.0 - self.toolbar_place.at.0,
                        p.screen.1 - self.toolbar_place.at.1,
                    ));
                    self.toolbar.handle(event);
                    return;
                }
                Event::Move(p) if self.drag.is_some() => {
                    let (dx, dy) = self.drag.unwrap();
                    let monitor = &self.monitors[self.monitor_index];
                    self.toolbar_place.at = clamp_toolbar_origin(
                        (p.screen.0 - dx, p.screen.1 - dy),
                        self.toolbar_place.size,
                        monitor,
                    );
                    let _ = self.toolbar.place(self.toolbar_place);
                    raise_topmost(self.toolbar.hwnd());
                    return;
                }
                Event::Release(..) | Event::CaptureLost if self.drag.is_some() => {
                    self.drag = None;
                }
                _ => {}
            }
            self.toolbar.handle(event);
        } else if id == self.canvas.id() {
            if matches!(event, Event::Close) {
                self.core.borrow_mut().request = Some(BoardRequest::Close);
                return;
            }
            self.canvas.handle(event);
            if matches!(event, Event::Press(..)) {
                raise_topmost(self.toolbar.hwnd());
            }
        }
    }

    fn sync_views(&mut self) -> bool {
        let (c_gen, t_gen) = {
            let c = self.core.borrow();
            (c.canvas_gen, c.toolbar_gen)
        };
        let mut changed = false;
        if c_gen != self.last_canvas_gen {
            self.last_canvas_gen = c_gen;
            self.canvas.update(|_| {});
            changed = true;
        }
        if t_gen != self.last_toolbar_gen {
            self.last_toolbar_gen = t_gen;
            self.toolbar.update(|_| {});
            changed = true;
        }
        changed
    }

    fn switch_monitor(&mut self) -> Result<()> {
        let refreshed = glaze_desktop::monitor_infos();
        if !refreshed.is_empty() {
            self.monitors = refreshed;
        }
        if self.monitors.len() <= 1 {
            return Ok(());
        }
        self.monitor_index = (self.monitor_index + 1) % self.monitors.len();
        let monitor = &self.monitors[self.monitor_index];
        let scale = (monitor.dpi as f32 / 96.0).max(1.0);
        let pinned = self.core.borrow().pinned;
        {
            let mut core = self.core.borrow_mut();
            core.finish_text();
            core.monitor_size = (monitor.rect.width as f32, monitor.rect.height as f32);
            core.scale = scale;
            core.monitors_count = self.monitors.len();
            core.say(format!("Switched to display {}", self.monitor_index + 1));
            core.touch_both();
        }
        let canvas_place = Place {
            at: (monitor.rect.x, monitor.rect.y),
            size: (monitor.rect.width as u32, monitor.rect.height as u32),
            scale,
        };
        self.toolbar_place = default_toolbar_place(monitor, scale, pinned);
        self.canvas.place(canvas_place)?;
        self.toolbar.place(self.toolbar_place)?;
        raise_topmost(self.toolbar.hwnd());
        Ok(())
    }

    /// Steps both overlays, handles debounced boot-session persistence and pin/monitor transitions.
    pub fn step(&mut self) -> Result<(Option<Instant>, Option<BoardAction>)> {
        let now = Instant::now();
        // Expire transient status banner cleanly.
        let mut wake: Option<Instant> = None;

        // If Windows' capture overlay is snipping this open board, keep the toolbar hidden until
        // Snipping Tool finishes or cancels, then restore automatically.
        if let Some(pass) = &mut self.capture_pass {
            if now >= pass.next_poll {
                pass.next_poll = now + Duration::from_millis(150);
                let active = crate::capture_ext::windows_capture_overlay_active();
                if active {
                    pass.saw_overlay = true;
                }
                let elapsed = now.saturating_duration_since(pass.started);
                let finished = (pass.saw_overlay && !active)
                    || (!pass.saw_overlay && elapsed >= Duration::from_secs(3))
                    || elapsed >= Duration::from_secs(60);
                if finished {
                    let was_pinned = pass.was_pinned;
                    let saw = pass.saw_overlay;
                    self.capture_pass = None;
                    {
                        let mut core = self.core.borrow_mut();
                        core.capturing_externally = false;
                        core.touch_canvas();
                        if saw {
                            core.say("Captured with Windows Snipping Tool");
                        }
                    }
                    self.canvas.click_through(was_pinned);
                    self.toolbar.visible(true);
                    if !was_pinned {
                        self.toolbar.focus();
                    }
                    raise_topmost(self.toolbar.hwnd());
                    wake = Some(Instant::now());
                } else {
                    wake = Some(pass.next_poll);
                }
            } else {
                wake = Some(pass.next_poll);
            }
        }
        {
            let mut core = self.core.borrow_mut();
            if let Some((_, until)) = &core.status {
                if now >= *until {
                    core.status = None;
                    core.touch_toolbar();
                } else {
                    wake = Some(*until);
                }
            }
            if let Some(dirty_at) = core.dirty_since {
                let save_at = dirty_at + SAVE_DEBOUNCE;
                if now >= save_at {
                    core.dirty_since = None;
                    if let Err(error) = self.store.save(&core.session) {
                        log::warn!("saving transparency board session: {error:#}");
                    }
                } else {
                    wake = Some(wake.map_or(save_at, |w| w.min(save_at)));
                }
            }
        }

        self.sync_views();
        if let Some(next) = self.canvas.frame()? {
            wake = Some(wake.map_or(next, |w| w.min(next)));
        }
        if let Some(next) = self.toolbar.frame()? {
            wake = Some(wake.map_or(next, |w| w.min(next)));
        }
        // If either overlay mutated shared state during its frame, refresh the sibling immediately.
        if self.sync_views() {
            if let Some(next) = self.canvas.frame()? {
                wake = Some(wake.map_or(next, |w| w.min(next)));
            }
            if let Some(next) = self.toolbar.frame()? {
                wake = Some(wake.map_or(next, |w| w.min(next)));
            }
        }

        // Apply pin state transition (click-through canvas + collapsed/expanded toolbar resize).
        let pinned = self.core.borrow().pinned;
        if pinned != self.was_pinned {
            self.was_pinned = pinned;
            self.canvas.click_through(pinned);
            let monitor = &self.monitors[self.monitor_index];
            let scale = self.toolbar_place.scale;
            let old_center_x = self.toolbar_place.at.0 + self.toolbar_place.size.0 as i32 / 2;
            let new_size = toolbar_pixel_size(monitor, scale, pinned);
            let new_origin = clamp_toolbar_origin(
                (old_center_x - new_size.0 as i32 / 2, self.toolbar_place.at.1),
                new_size,
                monitor,
            );
            self.toolbar_place = Place {
                at: new_origin,
                size: new_size,
                scale,
            };
            self.toolbar.place(self.toolbar_place)?;
            if !pinned {
                self.toolbar.focus();
            }
            raise_topmost(self.toolbar.hwnd());
            wake = Some(Instant::now());
        }

        let req = self.core.borrow_mut().request.take();
        match req {
            Some(BoardRequest::FocusCanvas) => {
                self.canvas.focus();
                raise_topmost(self.toolbar.hwnd());
            }
            Some(BoardRequest::FocusToolbar) => {
                if !pinned {
                    self.toolbar.focus();
                }
                raise_topmost(self.toolbar.hwnd());
            }
            Some(BoardRequest::WindowsCapturePass) => {
                self.begin_windows_capture_pass();
                wake = Some(Instant::now());
            }
            Some(BoardRequest::NextMonitor) => {
                self.switch_monitor()?;
                wake = Some(Instant::now());
            }
            Some(BoardRequest::Share) => {
                self.flush_save();
                return Ok((wake, Some(BoardAction::Share)));
            }
            Some(BoardRequest::Copy) => {
                self.flush_save();
                return Ok((wake, Some(BoardAction::Copy)));
            }
            Some(BoardRequest::Close) => {
                self.flush_save();
                return Ok((wake, Some(BoardAction::Close)));
            }
            None => {}
        }

        Ok((wake, None))
    }
}

impl Drop for BoardHost {
    fn drop(&mut self) {
        self.flush_save();
    }
}

fn toolbar_pixel_size(monitor: &Monitor, scale: f32, pinned: bool) -> (u32, u32) {
    let max_logical_w = (monitor.work.width as f32 / scale - 24.0).max(320.0);
    let (w, h) = if pinned {
        (PINNED_WIDTH.min(max_logical_w), PINNED_HEIGHT)
    } else {
        (EXPANDED_WIDTH.min(max_logical_w), EXPANDED_HEIGHT)
    };
    ((w * scale).round() as u32, (h * scale).round() as u32)
}

fn clamp_toolbar_origin((x, y): (i32, i32), size: (u32, u32), monitor: &Monitor) -> (i32, i32) {
    let min_x = monitor.work.x + 8;
    let max_x = (monitor.work.x + monitor.work.width - size.0 as i32 - 8).max(min_x);
    let min_y = monitor.work.y + 8;
    let max_y = (monitor.work.y + monitor.work.height - size.1 as i32 - 8).max(min_y);
    (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
}

fn default_toolbar_place(monitor: &Monitor, scale: f32, pinned: bool) -> Place {
    let size = toolbar_pixel_size(monitor, scale, pinned);
    let x = monitor.work.x + (monitor.work.width - size.0 as i32) / 2;
    let y = monitor.work.y + (18.0 * scale).round() as i32;
    Place {
        at: clamp_toolbar_origin((x, y), size, monitor),
        size,
        scale,
    }
}

fn raise_topmost(hwnd: HWND) {
    // SAFETY: repositions only our own top-level overlay window without stealing focus.
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
}

/// Headless fixture view (`--fixture board|board-convert|board-pinned`) showing a live-style
/// desktop background with Transparency Board annotations and its floating Glaze toolbar.
pub struct BoardFixture {
    window: Window,
    core: Rc<RefCell<BoardCore>>,
    background: Option<Arc<Image>>,
}

impl BoardFixture {
    pub fn new(variant: &str, background: Option<Image>) -> Self {
        let size = background
            .as_ref()
            .map_or((1280.0, 720.0), |img| (img.width as f32, img.height as f32));
        let mut session = BoardSession {
            backdrop: Backdrop::Transparent,
            ..Default::default()
        };
        session.active_board_mut().marks = vec![
            Mark {
                shape: Shape::Highlight(vec![
                    Point::new(140.0, 270.0),
                    Point::new(260.0, 266.0),
                    Point::new(380.0, 272.0),
                ]),
                colour: COLOURS[2].1,
                width: 4.0,
                filled: false,
            },
            Mark {
                shape: Shape::Box(Point::new(160.0, 320.0), Point::new(400.0, 470.0)),
                colour: COLOURS[4].1,
                width: 4.0,
                filled: true,
            },
            Mark {
                shape: Shape::Arrow(Point::new(410.0, 395.0), Point::new(595.0, 395.0)),
                colour: COLOURS[0].1,
                width: 4.5,
                filled: false,
            },
            Mark {
                shape: Shape::Diamond(Point::new(610.0, 310.0), Point::new(830.0, 480.0)),
                colour: COLOURS[3].1,
                width: 4.0,
                filled: true,
            },
            Mark {
                shape: Shape::Ellipse(Point::new(910.0, 325.0), Point::new(1130.0, 465.0)),
                colour: COLOURS[1].1,
                width: 4.0,
                filled: true,
            },
            Mark {
                shape: Shape::Step(Point::new(160.0, 320.0), 1),
                colour: COLOURS[0].1,
                width: 4.0,
                filled: false,
            },
            Mark {
                shape: Shape::Text(Point::new(195.0, 380.0), Arc::from("Capture Engine")),
                colour: COLOURS[6].1,
                width: 4.0,
                filled: false,
            },
            Mark {
                shape: Shape::Text(Point::new(672.0, 382.0), Arc::from("Router")),
                colour: COLOURS[6].1,
                width: 4.0,
                filled: false,
            },
        ];
        session.add_board();
        session.active = 0;

        let mut core = BoardCore::new(session, size, 1.0, 2, false);
        core.tool = Tool::Select;
        core.selected = Some(3); // Diamond selected with resize handles visible
        match variant {
            "board-convert" => {
                core.convert_open = true;
            }
            "board-pinned" => {
                core.pinned = true;
                core.selected = None;
            }
            _ => {}
        }
        Self {
            window: Window::default(),
            core: Rc::new(RefCell::new(core)),
            background: background.map(Arc::new),
        }
    }
}

impl Model for BoardFixture {
    type Message = ();
    fn window(&mut self) -> &mut Window {
        &mut self.window
    }
    fn message(&mut self, (): ()) {}

    fn view(&self) -> El<Self> {
        let core = self.core.borrow();
        let pinned = core.pinned;
        let ops = core.canvas_draw_ops();
        let scale = self.window.scale().max(1.0);
        let win = self.window.size();
        let win_w = if win.0 > 0.0 {
            win.0
        } else {
            core.monitor_size.0 / scale
        };
        let monitor_size = core.monitor_size;
        let dummy = core.dummy_picture.clone();
        let selected = (!pinned).then(|| core.selected_mark().cloned()).flatten();
        drop(core);

        let bg = self.background.clone();
        let (bar_w, bar_h) = if pinned {
            (PINNED_WIDTH.min(win_w - 24.0), PINNED_HEIGHT)
        } else {
            (EXPANDED_WIDTH.min(win_w - 24.0), EXPANDED_HEIGHT)
        };
        let bar_x = ((win_w - bar_w) / 2.0).round().max(12.0);

        el()
            .key("board-fixture")
            .w_full()
            .h_full()
            .child(
                el::paint(move |f, rect, _| {
                    if let Some(image) = &bg {
                        f.push(Op::Image {
                            rect,
                            image: image.clone(),
                            opacity: 1.0,
                            source: None,
                        });
                    } else {
                        // Simulated desktop app surface so transparency and contrast are clear.
                        f.push(Op::Fill {
                            rect,
                            radius: 0.0,
                            color: Rgba::new(0.11, 0.13, 0.17, 1.0),
                        });
                        let card = Rect::new(
                            rect.left + 80.0 * scale,
                            rect.top + 180.0 * scale,
                            rect.width() - 160.0 * scale,
                            rect.height() - 240.0 * scale,
                        );
                        f.push(Op::Fill {
                            rect: card,
                            radius: 14.0 * scale,
                            color: Rgba::new(0.15, 0.17, 0.22, 1.0),
                        });
                    }
                    for op in &ops {
                        f.push(op.clone());
                    }
                    if let Some(mark) = &selected {
                        let paper = Paper {
                            picture: &dummy,
                            full: monitor_size,
                            origin: Point::new(0.0, 0.0),
                            k: 1.0,
                        };
                        let mut sel_ops = Vec::new();
                        mark.draw_selection(
                            &mut sel_ops,
                            &paper,
                            scale,
                            f.theme.color.accent,
                            Rgba::new(1.0, 1.0, 1.0, 1.0),
                            None,
                        );
                        for op in sel_ops {
                            f.push(op);
                        }
                    }
                })
                .absolute(0.0, 0.0)
                .w_full()
                .h_full(),
            )
            .child(
                el().absolute(bar_x, 18.0)
                    .w(bar_w)
                    .h(bar_h)
                    .child(toolbar_view(&self.core, |m: &mut Self| &m.core)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_core() -> BoardCore {
        BoardCore::new(BoardSession::default(), (1920.0, 1080.0), 1.0, 2, false)
    }

    fn pointer_event(phase: PointerPhase, at: Point) -> PointerEvent {
        PointerEvent {
            phase,
            button: Mouse::Left,
            at,
            local: at,
            delta: Point::new(0.0, 0.0),
            origin: at,
            size: (1920.0, 1080.0),
            mods: Default::default(),
            clicks: 1,
        }
    }

    #[test]
    fn newly_drawn_shape_resizes_and_converts_without_deselecting() {
        let mut core = test_core();
        let mut tx = Tx::default();
        core.select_tool(Tool::Box);

        assert!(core.canvas_pointer(
            &pointer_event(PointerPhase::Down, Point::new(200.0, 200.0)),
            Point::new(200.0, 200.0),
            &mut tx,
        ));
        assert!(core.canvas_pointer(
            &pointer_event(PointerPhase::Move, Point::new(400.0, 320.0)),
            Point::new(400.0, 320.0),
            &mut tx,
        ));
        assert!(core.canvas_pointer(
            &pointer_event(PointerPhase::Up, Point::new(400.0, 320.0)),
            Point::new(400.0, 320.0),
            &mut tx,
        ));
        assert_eq!(core.selected, Some(0));

        // Grab SouthEast corner right away (while Box tool is still selected).
        assert!(core.canvas_pointer(
            &pointer_event(PointerPhase::Down, Point::new(400.0, 320.0)),
            Point::new(400.0, 320.0),
            &mut tx,
        ));
        assert!(core.canvas_pointer(
            &pointer_event(PointerPhase::Move, Point::new(500.0, 420.0)),
            Point::new(500.0, 420.0),
            &mut tx,
        ));
        assert!(core.canvas_pointer(
            &pointer_event(PointerPhase::Up, Point::new(500.0, 420.0)),
            Point::new(500.0, 420.0),
            &mut tx,
        ));
        assert_eq!(core.selected, Some(0));
        assert_eq!(
            core.marks()[0].selection_bounds(),
            Rect::new(200.0, 200.0, 300.0, 220.0)
        );

        // Convert to Diamond and Ellipse, then Undo back.
        assert!(core.convert_selected(ShapeKind::Diamond));
        assert_eq!(core.marks()[0].shape_kind(), Some(ShapeKind::Diamond));
        assert!(core.convert_selected(ShapeKind::Ellipse));
        assert_eq!(core.marks()[0].shape_kind(), Some(ShapeKind::Ellipse));
        assert!(core.undo());
        assert_eq!(core.marks()[0].shape_kind(), Some(ShapeKind::Diamond));
        assert!(core.redo());
        assert_eq!(core.marks()[0].shape_kind(), Some(ShapeKind::Ellipse));
    }

    #[test]
    fn board_and_sketch_fixtures_layout_cleanly_inside_frame() -> Result<()> {
        use glaze_app::glaze_ui::{Scheme, el::Runtime};
        let size = (1280u32, 720u32);
        let snap_dir = std::env::var_os("GLAZE_SNAPS").map(std::path::PathBuf::from);
        if let Some(dir) = &snap_dir {
            std::fs::create_dir_all(dir)?;
        }

        for (variant, scheme, expected_keys) in [
            (
                "board",
                Scheme::Dark,
                &["board-toolbar", "board-tools-card", "board-share", "board-convert"][..],
            ),
            (
                "board",
                Scheme::Light,
                &["board-toolbar", "board-tools-card", "board-share"][..],
            ),
            (
                "board-convert",
                Scheme::Dark,
                &["board-toolbar", "board-convert-strip", "board-convert-to-Ellipse"][..],
            ),
            (
                "board-pinned",
                Scheme::Dark,
                &["board-toolbar-pinned", "board-unlock", "board-pin-share"][..],
            ),
        ] {
            let fixture = BoardFixture::new(variant, None);
            let mut rt = Runtime::new(
                fixture,
                |m| m.view().w_full().h_full(),
                glaze_app::look::load(Some(scheme)),
                size,
                1.0,
            )?;
            rt.frame(Duration::ZERO);
            for key in expected_keys {
                let rect = rt
                    .find(key)
                    .unwrap_or_else(|| panic!("fixture {variant} missing key {key}"));
                assert!(
                    rect.right <= size.0 as f32 + 0.5 && rect.bottom <= size.1 as f32 + 0.5,
                    "fixture {variant} key {key} overflowed frame: {rect:?}"
                );
            }
            if let Some(dir) = &snap_dir {
                let suffix = if scheme == Scheme::Dark { "dark" } else { "light" };
                std::fs::write(
                    dir.join(format!("{variant}-{suffix}.png")),
                    el::png(&rt.snap()?),
                )?;
            }
        }

        // Also verify Capture's picker (with Board mode button) and refined Sketch markup bar.
        let bg = Arc::new(Image {
            width: 1280,
            height: 720,
            pixels: vec![34; 1280 * 720 * 4],
        });
        let display = Rc::new(crate::screen::Display {
            at: (0, 0),
            scale: 1.0,
            image: bg,
            windows: vec![(Rect::new(140.0, 120.0, 820.0, 500.0), 0)],
        });
        for (name, open_sketch) in [("picker", false), ("sketch", true)] {
            let session = Rc::new(RefCell::new(crate::picker::Session {
                displays: 2,
                markup: open_sketch,
                ..Default::default()
            }));
            let mut picker = crate::picker::Picker::new(session, 0, display.clone(), None);
            if open_sketch {
                picker.choose(crate::picker::Choice::Area(
                    0,
                    Rect::new(150.0, 100.0, 980.0, 490.0),
                ));
                picker.sketching(crate::sketch::Sketch::seed_fixture);
            }
            let mut rt = Runtime::new(
                picker,
                |m| m.view().w_full().h_full(),
                glaze_app::look::load(Some(Scheme::Dark)),
                size,
                1.0,
            )?;
            rt.frame(Duration::ZERO);
            let anchor = if open_sketch { "marks" } else { "bar" };
            let rect = rt.find(anchor).expect("capture bar must be visible");
            assert!(
                rect.left >= 0.0 && rect.right <= size.0 as f32 + 0.5,
                "{name} bar overflowed: {rect:?}"
            );
            if let Some(dir) = &snap_dir {
                std::fs::write(dir.join(format!("{name}-dark.png")), el::png(&rt.snap()?))?;
            }
        }
        Ok(())
    }
}
