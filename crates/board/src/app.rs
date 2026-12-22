//! Interactive Transparency Board application state, input handling, multi-monitor support,
//! inline text editing, floating toolbar dragging, and debounced boot-session persistence.

use std::time::{Duration, Instant};

use anyhow::Result;
use glaze_desktop::{Monitor, monitor_infos};
use glaze_ui::interact::Response;
use glaze_ui::{
    Button, Event, Interaction, Kind, Rect, Rgba, Role, Surface, SurfaceId, TextField, TextStyle,
    Theme, Ui,
};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_BACK, VK_CONTROL, VK_DELETE, VK_ESCAPE, VK_SHIFT,
    VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
};

use crate::export;
use crate::look;
use crate::model::{
    BoardState, Bounds, Item, ItemKind, MAX_STROKE_POINTS, ResizeHandle, Tool, constrain_angle,
    constrain_square, estimate_text_box, simplify_rdp,
};
use crate::render::{
    CanvasOverlay, CanvasParams, RenderCache, TEXT_EDITOR_PAD, build_canvas, build_text_editor,
};
use crate::session::SessionStore;
use crate::toolbar::{
    HIT_DRAG, NoticeTone, ToolbarAction, ToolbarParams, build_toolbar, decode_hit,
    toolbar_logical_size,
};

/// Coalesces rapid drawing edits into one compact disk write once the hand pauses.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(800);
/// How long export/clipboard confirmation stays visible in the footer before reverting to hints.
const NOTICE_DURATION: Duration = Duration::from_secs(4);
/// Minimum DIP distance between consecutive sampled pen/highlighter points during live drag.
const MIN_SAMPLE_DIST: f32 = 1.75;
/// Ramer-Douglas-Peucker simplification tolerance on stroke finish (in logical DIPs).
const SIMPLIFY_EPSILON: f32 = 0.70;
/// Text sizes in DIPs corresponding to the 4 stroke width presets.
const TEXT_SIZES: [f32; 4] = [15.0, 20.0, 26.0, 34.0];
/// Generous logical DIP hit radius around selection resize handles so corners never miss.
const HANDLE_HIT_RADIUS: f32 = 12.0;

enum Gesture {
    /// Freehand pen or highlighter stroke in progress.
    Stroke(Item),
    /// Straight line, arrow, rect, ellipse or diamond drag in progress.
    Shape { start: [f32; 2], item: Item },
    /// Dragging a selected item to a new position.
    MoveItem {
        item_id: u64,
        last: [f32; 2],
        snapshot_taken: bool,
    },
    /// Dragging a corner, edge, or endpoint handle of a selected item to resize it.
    ResizeItem {
        handle: ResizeHandle,
        original: Item,
        orig_bounds: Bounds,
        snapshot_taken: bool,
    },
    /// Sweeping eraser across items (grouped into a single undo step).
    Erase {
        at: [f32; 2],
        snapshot_taken: bool,
    },
}

struct ActiveText {
    at: [f32; 2],
    size: f32,
    box_size: (f32, f32),
    color: [u8; 3],
    surface: Surface,
    field: TextField,
    editing_item_id: Option<u64>,
    dirty: bool,
}

struct ToolbarDrag {
    pointer_start: (i32, i32),
    origin_start: (i32, i32),
}

struct StatusNotice {
    text: String,
    tone: NoticeTone,
    expires: Instant,
}

pub struct App {
    pub state: BoardState,
    pub store: SessionStore,
    pub closing: bool,
    pub theme: Theme,
    monitors: Vec<Monitor>,
    monitor_idx: usize,
    canvas: Surface,
    toolbar: Surface,
    toolbar_origin: (i32, i32),
    toolbar_drag: Option<ToolbarDrag>,
    toolbar_interaction: Interaction,
    cache: RenderCache,
    pinned: bool,
    convert_open: bool,
    hovered_handle: Option<ResizeHandle>,
    gesture: Option<Gesture>,
    eraser_hover: Option<[f32; 2]>,
    active_text: Option<ActiveText>,
    save_due: Option<Instant>,
    notice: Option<StatusNotice>,
    canvas_dirty: bool,
    toolbar_dirty: bool,
}

impl App {
    pub fn new(ui: &mut Ui, store: SessionStore) -> Result<Self> {
        let data = store.load();
        let state = BoardState::new(data);
        let theme = look::load();
        let monitors = current_monitors();
        let monitor_idx = cursor_monitor_index(&monitors);

        // Keep the full-screen canvas non-activating so it never triggers Windows/Glaze
        // fullscreen-game detection or minimizes games underneath. The compact floating toolbar
        // owns keyboard focus for shortcuts (Esc, Ctrl+Z, Tab, tool hotkeys).
        let canvas = Surface::new(
            Kind::Popup { activate: false },
            "Transparency Board",
            Role::Canvas,
        )?;
        let toolbar = Surface::new(
            Kind::Popup { activate: true },
            "Transparency Board Toolbar",
            Role::Toolbar,
        )?;

        let m = &monitors[monitor_idx];
        let scale = monitor_scale(m);
        let toolbar_origin = default_toolbar_origin(m, scale, false);

        let mut app = Self {
            state,
            store,
            closing: false,
            theme,
            monitors,
            monitor_idx,
            canvas,
            toolbar,
            toolbar_origin,
            toolbar_drag: None,
            toolbar_interaction: Interaction::default(),
            cache: RenderCache::default(),
            pinned: false,
            convert_open: false,
            hovered_handle: None,
            gesture: None,
            eraser_hover: None,
            active_text: None,
            save_due: None,
            notice: None,
            canvas_dirty: true,
            toolbar_dirty: true,
        };
        app.present(ui)?;
        app.canvas.show();
        app.toolbar.show();
        let _ = app.toolbar.take_focus();
        app.raise_toolbar();
        Ok(app)
    }

    fn monitor(&self) -> &Monitor {
        &self.monitors[self.monitor_idx]
    }

    fn scale(&self) -> f32 {
        monitor_scale(self.monitor())
    }

    /// Re-focuses and unpins the board (when launched again with `--show`).
    pub fn show_and_focus(&mut self, ui: &mut Ui) -> Result<()> {
        if self.pinned {
            self.set_pinned(false);
        }
        self.present(ui)?;
        self.canvas.show();
        self.toolbar.show();
        let _ = self.toolbar.take_focus();
        self.raise_toolbar();
        Ok(())
    }

    /// Reloads Glaze theme tokens live when `config.json` / `bars.json` / `palette.json` change.
    pub fn reload_look(&mut self) {
        self.theme = look::load();
        self.canvas_dirty = true;
        self.toolbar_dirty = true;
    }

    /// Keeps the floating toolbar directly above the full-screen topmost canvas without stealing focus.
    fn raise_toolbar(&self) {
        // SAFETY: our own topmost toolbar window; SWP_NOACTIVATE keeps keyboard focus on canvas.
        let _ = unsafe {
            SetWindowPos(
                self.toolbar.hwnd(),
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
    }

    /// Saves pending changes if dirty and marks clean.
    pub fn flush_save(&mut self) {
        self.save_due = None;
        if !self.state.dirty {
            return;
        }
        if let Err(err) = self.store.save(&self.state.data) {
            log::warn!("saving Transparency Board session: {err:#}");
        } else {
            self.state.dirty = false;
        }
    }

    /// Finishes any open text entry, saves session state, and closes cleanly.
    pub fn close_and_save(&mut self) {
        self.commit_text();
        self.flush_save();
        self.toolbar.hide();
        self.canvas.hide();
        self.toolbar.release();
        self.canvas.release();
        self.closing = true;
    }

    /// Clears temporary boot-session files immediately (Windows shutdown / logoff).
    pub fn handle_shutdown(&mut self) {
        self.cancel_text();
        self.toolbar.hide();
        self.canvas.hide();
        if let Err(err) = self.store.clear() {
            log::warn!("clearing Transparency Board session on shutdown: {err:#}");
        }
        self.closing = true;
    }

    fn schedule_save(&mut self) {
        if self.state.dirty {
            self.save_due = Some(Instant::now() + SAVE_DEBOUNCE);
        }
    }

    /// Runs due debounced saves and transient status expiry, returning the next timeout in
    /// milliseconds (`u32::MAX` when idle).
    pub fn tick(&mut self, ui: &mut Ui) -> u32 {
        let now = Instant::now();
        let mut next_ms = u32::MAX;

        if let Some(due) = self.save_due {
            if now >= due {
                self.flush_save();
            } else {
                let ms = due
                    .saturating_duration_since(now)
                    .as_millis()
                    .clamp(1, u32::MAX as u128 - 1) as u32;
                next_ms = next_ms.min(ms);
            }
        }

        if let Some(notice) = &self.notice {
            if now >= notice.expires {
                self.notice = None;
                self.toolbar_dirty = true;
                let _ = self.present(ui);
            } else {
                let ms = notice
                    .expires
                    .saturating_duration_since(now)
                    .as_millis()
                    .clamp(1, u32::MAX as u128 - 1) as u32;
                next_ms = next_ms.min(ms);
            }
        }

        next_ms
    }

    fn set_notice(&mut self, text: impl Into<String>, tone: NoticeTone) {
        self.notice = Some(StatusNotice {
            text: text.into(),
            tone,
            expires: Instant::now() + NOTICE_DURATION,
        });
        self.toolbar_dirty = true;
    }

    /// Presents any dirty surfaces (canvas and/or floating toolbar).
    pub fn present(&mut self, ui: &mut Ui) -> Result<()> {
        let m = self.monitor().clone();
        let scale = monitor_scale(&m);
        let size = (m.rect.width.max(1) as u32, m.rect.height.max(1) as u32);

        if self.canvas_dirty {
            let overlay = if let Some(editing) = &self.active_text {
                CanvasOverlay::EditingItem(editing.editing_item_id)
            } else if let Some(Gesture::Stroke(item) | Gesture::Shape { item, .. }) = &self.gesture
            {
                CanvasOverlay::Draft(item)
            } else if let Some(Gesture::Erase { at, .. }) = &self.gesture {
                CanvasOverlay::EraserCursor {
                    at: *at,
                    radius: self.eraser_radius(),
                }
            } else if !self.pinned
                && self.state.data.tool == Tool::Eraser
                && let Some(at) = self.eraser_hover
            {
                CanvasOverlay::EraserCursor {
                    at,
                    radius: self.eraser_radius(),
                }
            } else {
                CanvasOverlay::None
            };

            let active_handle = match &self.gesture {
                Some(Gesture::ResizeItem { handle, .. }) => Some(*handle),
                _ => self.hovered_handle,
            };

            let list = build_canvas(
                &mut self.cache,
                &mut ui.text,
                CanvasParams {
                    theme: &self.theme,
                    board: self.state.active(),
                    size,
                    scale,
                    pinned: self.pinned,
                    selected: self.state.selected,
                    active_handle,
                    overlay,
                },
            );
            self.canvas
                .present_sparse(ui, (m.rect.x, m.rect.y), size, list)?;
            self.canvas_dirty = false;
        }

        if let Some(editing) = &mut self.active_text
            && editing.dirty
        {
            let (list, popup_size, inner) = build_text_editor(
                &self.theme,
                editing.box_size,
                editing.color,
                &editing.field,
                scale,
            );
            editing.field.set_rect(inner);
            let pad_x = (TEXT_EDITOR_PAD.0 * scale).round() as i32;
            let pad_y = (TEXT_EDITOR_PAD.1 * scale).round() as i32;
            let origin = (
                m.rect.x + (editing.at[0] * scale).round() as i32 - pad_x,
                m.rect.y + (editing.at[1] * scale).round() as i32 - pad_y,
            );
            editing.surface.present(ui, origin, popup_size, list)?;
            editing.surface.show();
            editing.dirty = false;
        }

        if self.toolbar_dirty {
            let notice = self
                .notice
                .as_ref()
                .map(|n| (n.text.as_str(), n.tone));
            let frame = build_toolbar(
                &mut ui.text,
                ToolbarParams {
                    theme: &self.theme,
                    state: &self.state,
                    interaction: &self.toolbar_interaction,
                    scale,
                    pinned: self.pinned,
                    multi_monitor: self.monitors.len() > 1,
                    glass_available: self.toolbar.glass_available(),
                    convert_open: self.convert_open,
                    notice,
                },
            );
            self.toolbar_origin = clamp_toolbar_origin(self.toolbar_origin, frame.size, &m);
            self.toolbar.set_glass(frame.glass);
            self.toolbar
                .present(ui, self.toolbar_origin, frame.size, frame.list)?;
            self.toolbar_dirty = false;
            self.raise_toolbar();
        }
        Ok(())
    }

    pub fn handle_event(&mut self, ui: &mut Ui, id: SurfaceId, event: Event) -> Result<()> {
        if self.active_text.as_ref().is_some_and(|ed| ed.surface.id() == id) {
            self.handle_text_surface_event(ui, event);
        } else if id == self.toolbar.id() {
            self.handle_toolbar_event(ui, event);
        } else if id == self.canvas.id() {
            self.handle_canvas_event(ui, event);
        }
        self.present(ui)
    }

    fn handle_text_surface_event(&mut self, ui: &mut Ui, event: Event) {
        match event {
            Event::TextChanged => {
                self.refresh_active_text_box(ui);
                if let Some(ed) = &mut self.active_text {
                    ed.dirty = true;
                }
            }
            Event::TextSubmit => {
                self.commit_text();
            }
            Event::Key(vk) if vk == VK_ESCAPE.0 => {
                self.cancel_text();
            }
            _ => {}
        }
    }

    // --- Toolbar events -----------------------------------------------------------------------

    fn handle_toolbar_event(&mut self, ui: &mut Ui, event: Event) {
        if let Some(drag) = &self.toolbar_drag {
            match event {
                Event::Move(p) => {
                    let dx = p.screen.0 - drag.pointer_start.0;
                    let dy = p.screen.1 - drag.pointer_start.1;
                    let next = (drag.origin_start.0 + dx, drag.origin_start.1 + dy);
                    let m = self.monitor();
                    let (lw, lh) = toolbar_logical_size(self.pinned);
                    let s = self.scale();
                    let size = ((lw * s).round() as u32, (lh * s).round() as u32);
                    let clamped = clamp_toolbar_origin(next, size, m);
                    if clamped != self.toolbar_origin {
                        self.toolbar_origin = clamped;
                        let _ = self.toolbar.move_to(clamped);
                        self.raise_toolbar();
                    }
                    return;
                }
                Event::Release(_, Button::Left) | Event::CaptureLost | Event::Cancelled => {
                    self.toolbar_drag = None;
                    release_capture();
                    self.toolbar_dirty = true;
                    return;
                }
                _ => {}
            }
        }

        // Keyboard shortcuts land on the compact focused toolbar (keeping the full-screen canvas
        // non-activating so Windows/Glaze never misclassifies the overlay as a fullscreen game).
        if let Event::Key(vk) = event {
            self.handle_key(ui, vk);
            return;
        }

        // Start dragging the toolbar when pressing the grip or empty toolbar background.
        if let Event::Press(p, Button::Left) = event {
            let hit = self.toolbar.shown().hit_at(p.at).map(|h| h.id);
            if hit.is_none() || hit == Some(HIT_DRAG) {
                self.toolbar_drag = Some(ToolbarDrag {
                    pointer_start: p.screen,
                    origin_start: self.toolbar_origin,
                });
                set_capture(self.toolbar.hwnd());
                return;
            }
        }

        let response = self.toolbar_interaction.handle(self.toolbar.shown(), &event);
        match response {
            Response::Unchanged => {}
            Response::Redraw => self.toolbar_dirty = true,
            Response::Activate(hit) => {
                self.toolbar_dirty = true;
                if let Some(action) = decode_hit(hit) {
                    self.apply_toolbar_action(ui, action);
                }
            }
        }
    }

    fn apply_toolbar_action(&mut self, ui: &mut Ui, action: ToolbarAction) {
        self.commit_text();
        match action {
            ToolbarAction::Tool(tool) => {
                if self.state.set_tool(tool) {
                    self.eraser_hover = None;
                    if self.state.selected_shape_kind().is_none() {
                        self.convert_open = false;
                        self.hovered_handle = None;
                    }
                    self.canvas_dirty = true;
                    self.toolbar_dirty = true;
                    self.schedule_save();
                }
            }
            ToolbarAction::Color(idx) => {
                if self.state.set_color(idx) {
                    self.canvas_dirty = true;
                    self.toolbar_dirty = true;
                    self.schedule_save();
                }
            }
            ToolbarAction::Width(idx) => {
                if self.state.set_width(idx) {
                    self.canvas_dirty = true;
                    self.toolbar_dirty = true;
                    self.schedule_save();
                }
            }
            ToolbarAction::ToggleFill => {
                self.state.toggle_fill();
                self.canvas_dirty = true;
                self.toolbar_dirty = true;
                self.schedule_save();
            }
            ToolbarAction::Undo => {
                if self.state.undo() {
                    self.convert_open = false;
                    self.hovered_handle = None;
                    self.canvas_dirty = true;
                    self.toolbar_dirty = true;
                    self.schedule_save();
                }
            }
            ToolbarAction::Redo => {
                if self.state.redo() {
                    self.convert_open = false;
                    self.hovered_handle = None;
                    self.canvas_dirty = true;
                    self.toolbar_dirty = true;
                    self.schedule_save();
                }
            }
            ToolbarAction::Clear => {
                if self.state.clear_active() {
                    self.convert_open = false;
                    self.hovered_handle = None;
                    self.cache.clear();
                    self.canvas_dirty = true;
                    self.toolbar_dirty = true;
                    self.flush_save();
                }
            }
            ToolbarAction::CycleBackdrop => {
                self.state.cycle_backdrop();
                self.canvas_dirty = true;
                self.toolbar_dirty = true;
                self.schedule_save();
            }
            ToolbarAction::TogglePin => {
                self.set_pinned(!self.pinned);
                self.flush_save();
            }
            ToolbarAction::NextMonitor => {
                self.switch_next_monitor(ui);
            }
            ToolbarAction::Share => {
                self.convert_open = false;
                self.share_png(ui);
            }
            ToolbarAction::ToggleConvert => {
                if self.state.selected_shape_kind().is_some() {
                    self.convert_open = !self.convert_open;
                } else {
                    self.convert_open = false;
                }
                self.toolbar_dirty = true;
            }
            ToolbarAction::ConvertTo(target) => {
                self.convert_open = false;
                if self.state.convert_selected_shape(target) {
                    self.hovered_handle = None;
                    self.set_notice(format!("Converted to {}", target.label()), NoticeTone::Notice);
                    self.canvas_dirty = true;
                    self.schedule_save();
                }
                self.toolbar_dirty = true;
            }
            ToolbarAction::Close => {
                self.close_and_save();
            }
            ToolbarAction::NewBoard => {
                if self.state.new_board() {
                    self.convert_open = false;
                    self.hovered_handle = None;
                    self.cache.clear();
                    self.canvas_dirty = true;
                    self.toolbar_dirty = true;
                    self.flush_save();
                }
            }
            ToolbarAction::SwitchBoard(idx) => {
                if self.state.switch_board(idx) {
                    self.convert_open = false;
                    self.hovered_handle = None;
                    self.cache.clear();
                    self.canvas_dirty = true;
                    self.toolbar_dirty = true;
                    self.flush_save();
                }
            }
            ToolbarAction::DeleteBoard(idx) => {
                if self.state.delete_board(idx) {
                    self.convert_open = false;
                    self.hovered_handle = None;
                    self.cache.clear();
                    self.canvas_dirty = true;
                    self.toolbar_dirty = true;
                    self.flush_save();
                }
            }
        }
    }

    // --- Canvas events ------------------------------------------------------------------------

    fn handle_canvas_event(&mut self, ui: &mut Ui, event: Event) {
        match event {
            Event::Activated => {
                self.raise_toolbar();
            }
            Event::Press(p, Button::Left) => {
                let dip = self.to_dip(p.at);
                if self.active_text.is_some() {
                    self.commit_text();
                    let _ = self.toolbar.take_focus();
                    return;
                }
                if !self.pinned {
                    let _ = self.toolbar.take_focus();
                    self.raise_toolbar();
                }
                self.begin_primary_press(ui, dip);
            }
            Event::DoubleClick(p, Button::Left) => {
                let dip = self.to_dip(p.at);
                if self.active_text.is_some() {
                    return;
                }
                // Double-clicking an existing text item edits it in place.
                if let Some(item_id) = self.state.hit_topmost(dip, 8.0)
                    && let Some(item) = self.state.active().items.iter().find(|it| it.id == item_id).cloned()
                    && let ItemKind::Text { at, text, size } = item.kind
                {
                    self.begin_text_edit(ui, at, Some((item.id, text, item.color, size)));
                    return;
                }
                self.begin_primary_press(ui, dip);
            }
            Event::Press(p, Button::Right) => {
                if self.active_text.is_some() {
                    self.cancel_text();
                    return;
                }
                if self.gesture.is_some() {
                    self.gesture = None;
                    release_capture();
                    self.canvas_dirty = true;
                    return;
                }
                // Right-click while idle quick-erases the item right under the pointer.
                let dip = self.to_dip(p.at);
                let mut snap = false;
                if self.state.erase_at(dip, self.eraser_radius(), &mut snap) > 0 {
                    self.canvas_dirty = true;
                    self.toolbar_dirty = true;
                    self.schedule_save();
                }
            }
            Event::Move(p) => {
                let dip = self.to_dip(p.at);
                if self.gesture.is_some() {
                    self.update_gesture(dip);
                } else if !self.pinned {
                    if self.state.data.tool == Tool::Eraser {
                        self.eraser_hover = Some(dip);
                        self.canvas_dirty = true;
                    } else if (self.state.data.tool == Tool::Select
                        || self.state.data.tool.is_shape())
                        && let Some(item) = self.state.selected_item()
                    {
                        let next = item.hit_resize_handle(dip, HANDLE_HIT_RADIUS);
                        if next != self.hovered_handle {
                            self.hovered_handle = next;
                            self.canvas_dirty = true;
                        }
                    } else if self.hovered_handle.take().is_some() {
                        self.canvas_dirty = true;
                    }
                }
            }
            Event::Leave => {
                if self.eraser_hover.take().is_some() || self.hovered_handle.take().is_some() {
                    self.canvas_dirty = true;
                }
            }
            Event::Release(_, Button::Left) => {
                self.finish_gesture();
            }
            Event::CaptureLost | Event::Cancelled => {
                if self.gesture.take().is_some() {
                    self.canvas_dirty = true;
                }
            }
            Event::Wheel(_, delta) => {
                if self.active_text.is_none() {
                    let step = if delta > 0 { 1 } else { -1 };
                    if self.state.step_width(step) {
                        self.canvas_dirty = true;
                        self.toolbar_dirty = true;
                        self.schedule_save();
                    }
                }
            }
            Event::Key(vk) => {
                self.handle_key(ui, vk);
            }
            _ => {}
        }
    }

    fn try_begin_resize_selected(&mut self, dip: [f32; 2]) -> bool {
        let Some(item) = self.state.selected_item().cloned() else {
            return false;
        };
        let Some(handle) = item.hit_resize_handle(dip, HANDLE_HIT_RADIUS) else {
            return false;
        };
        let orig_bounds = item.selection_bounds();
        self.hovered_handle = Some(handle);
        self.gesture = Some(Gesture::ResizeItem {
            handle,
            original: item,
            orig_bounds,
            snapshot_taken: false,
        });
        set_capture(self.canvas.hwnd());
        self.canvas_dirty = true;
        self.toolbar_dirty = true;
        true
    }

    fn begin_primary_press(&mut self, ui: &mut Ui, dip: [f32; 2]) {
        if self.convert_open {
            self.convert_open = false;
            self.toolbar_dirty = true;
        }
        let tool = self.state.data.tool;
        match tool {
            Tool::Select => {
                // 1. Resize handles on the currently selected element always take priority so
                //    grabbing a corner/edge/endpoint never releases the selection.
                if self.try_begin_resize_selected(dip) {
                    return;
                }
                // 2. Clicking on any item selects it and starts moving.
                if let Some(hit) = self.state.hit_topmost(dip, 8.0) {
                    self.state.selected = Some(hit);
                    self.hovered_handle = None;
                    self.gesture = Some(Gesture::MoveItem {
                        item_id: hit,
                        last: dip,
                        snapshot_taken: false,
                    });
                    set_capture(self.canvas.hwnd());
                } else if let Some(sel) = self.state.selected_item()
                    && sel.selection_bounds().inflate(6.0).contains(dip)
                {
                    // 3. Dragging inside the hollow interior of an already-selected shape moves it.
                    let hit = sel.id;
                    self.hovered_handle = None;
                    self.gesture = Some(Gesture::MoveItem {
                        item_id: hit,
                        last: dip,
                        snapshot_taken: false,
                    });
                    set_capture(self.canvas.hwnd());
                } else {
                    self.state.selected = None;
                    self.hovered_handle = None;
                }
                self.canvas_dirty = true;
                self.toolbar_dirty = true;
            }
            Tool::Pen | Tool::Highlighter => {
                self.state.selected = None;
                self.hovered_handle = None;
                let kind = if tool == Tool::Pen {
                    ItemKind::Freehand { points: vec![dip] }
                } else {
                    ItemKind::Highlight { points: vec![dip] }
                };
                self.gesture = Some(Gesture::Stroke(Item {
                    id: 0,
                    color: self.state.active_color(),
                    width: self.state.active_width(),
                    filled: false,
                    kind,
                }));
                set_capture(self.canvas.hwnd());
                self.canvas_dirty = true;
                self.toolbar_dirty = true;
            }
            Tool::Line | Tool::Arrow | Tool::Rect | Tool::Ellipse | Tool::Diamond => {
                // Allow grabbing a resize handle on the just-added (or selected) shape right away
                // without forcing a tool switch to Select.
                if self.try_begin_resize_selected(dip) {
                    return;
                }
                self.state.selected = None;
                self.hovered_handle = None;
                let kind = make_shape_kind(tool, dip, dip);
                self.gesture = Some(Gesture::Shape {
                    start: dip,
                    item: Item {
                        id: 0,
                        color: self.state.active_color(),
                        width: self.state.active_width(),
                        filled: self.state.data.filled && tool.supports_fill(),
                        kind,
                    },
                });
                set_capture(self.canvas.hwnd());
                self.canvas_dirty = true;
                self.toolbar_dirty = true;
            }
            Tool::Text => {
                self.state.selected = None;
                self.hovered_handle = None;
                if let Some(hit) = self.state.hit_topmost(dip, 8.0)
                    && let Some(item) = self.state.active().items.iter().find(|it| it.id == hit).cloned()
                    && let ItemKind::Text { at, text, size } = item.kind
                {
                    self.begin_text_edit(ui, at, Some((item.id, text, item.color, size)));
                } else {
                    self.begin_text_edit(ui, dip, None);
                }
            }
            Tool::Eraser => {
                self.state.selected = None;
                self.hovered_handle = None;
                let mut snap = false;
                let erased = self.state.erase_at(dip, self.eraser_radius(), &mut snap);
                self.gesture = Some(Gesture::Erase {
                    at: dip,
                    snapshot_taken: snap,
                });
                set_capture(self.canvas.hwnd());
                self.canvas_dirty = true;
                if erased > 0 {
                    self.toolbar_dirty = true;
                    self.schedule_save();
                }
            }
        }
    }

    fn update_gesture(&mut self, dip: [f32; 2]) {
        let shift = key_down(VK_SHIFT.0);
        let eraser_r = self.eraser_radius();
        let Some(mut gesture) = self.gesture.take() else {
            return;
        };
        match &mut gesture {
            Gesture::Stroke(item) => {
                if let ItemKind::Freehand { points } | ItemKind::Highlight { points } = &mut item.kind
                    && points.len() < MAX_STROKE_POINTS
                {
                    let far_enough = points.last().is_none_or(|last| {
                        (dip[0] - last[0]).hypot(dip[1] - last[1]) >= MIN_SAMPLE_DIST
                    });
                    if far_enough {
                        points.push(dip);
                        self.canvas_dirty = true;
                    }
                }
            }
            Gesture::Shape { start, item } => {
                let end = match &item.kind {
                    ItemKind::Line { .. } | ItemKind::Arrow { .. } if shift => {
                        constrain_angle(*start, dip)
                    }
                    ItemKind::Rect { .. } | ItemKind::Ellipse { .. } | ItemKind::Diamond { .. }
                        if shift =>
                    {
                        constrain_square(*start, dip)
                    }
                    _ => dip,
                };
                match &mut item.kind {
                    ItemKind::Line { to, .. }
                    | ItemKind::Arrow { to, .. }
                    | ItemKind::Rect { to, .. }
                    | ItemKind::Ellipse { to, .. }
                    | ItemKind::Diamond { to, .. } => *to = end,
                    _ => {}
                }
                self.canvas_dirty = true;
            }
            Gesture::MoveItem {
                item_id,
                last,
                snapshot_taken,
            } => {
                let dx = dip[0] - last[0];
                let dy = dip[1] - last[1];
                if dx.hypot(dy) >= 0.5 {
                    if !*snapshot_taken {
                        self.state.push_undo_snapshot();
                        *snapshot_taken = true;
                    }
                    self.state.translate_item_live(*item_id, dx, dy);
                    *last = dip;
                    self.canvas_dirty = true;
                    self.toolbar_dirty = true;
                }
            }
            Gesture::ResizeItem {
                handle,
                original,
                orig_bounds,
                snapshot_taken,
            } => {
                let updated = Item::resized_from(original, *orig_bounds, *handle, dip, shift);
                let changed = self
                    .state
                    .active()
                    .items
                    .iter()
                    .find(|it| it.id == original.id)
                    .is_some_and(|cur| *cur != updated);
                if changed {
                    if !*snapshot_taken {
                        self.state.push_undo_snapshot();
                        *snapshot_taken = true;
                    }
                    self.state.replace_item_live(updated);
                    self.canvas_dirty = true;
                    self.toolbar_dirty = true;
                }
            }
            Gesture::Erase { at, snapshot_taken } => {
                *at = dip;
                if self.state.erase_at(dip, eraser_r, snapshot_taken) > 0 {
                    self.toolbar_dirty = true;
                }
                self.canvas_dirty = true;
            }
        }
        self.gesture = Some(gesture);
    }

    fn finish_gesture(&mut self) {
        let Some(gesture) = self.gesture.take() else {
            return;
        };
        release_capture();
        match gesture {
            Gesture::Stroke(mut item) => {
                if let ItemKind::Freehand { points } | ItemKind::Highlight { points } =
                    &mut item.kind
                    && points.len() > 3
                {
                    *points = simplify_rdp(points, SIMPLIFY_EPSILON);
                }
                self.state
                    .add_item(item.color, item.width, item.filled, item.kind);
                self.schedule_save();
            }
            Gesture::Shape { start, item } => {
                let end = match &item.kind {
                    ItemKind::Line { to, .. }
                    | ItemKind::Arrow { to, .. }
                    | ItemKind::Rect { to, .. }
                    | ItemKind::Ellipse { to, .. }
                    | ItemKind::Diamond { to, .. } => *to,
                    _ => start,
                };
                // Ignore accidental zero-pixel micro clicks on shape tools.
                if (end[0] - start[0]).hypot(end[1] - start[1]) >= 3.0
                    && let Some(id) =
                        self.state
                            .add_item(item.color, item.width, item.filled, item.kind)
                {
                    // Auto-select the newly drawn shape so resize handles and Convert light up
                    // immediately without needing an extra click.
                    self.state.selected = Some(id);
                    self.hovered_handle = None;
                    self.schedule_save();
                }
            }
            Gesture::MoveItem { snapshot_taken, .. }
            | Gesture::ResizeItem { snapshot_taken, .. }
            | Gesture::Erase { snapshot_taken, .. } => {
                if snapshot_taken {
                    self.schedule_save();
                }
            }
        }
        self.canvas_dirty = true;
        self.toolbar_dirty = true;
    }

    // --- Inline text editing ------------------------------------------------------------------

    fn begin_text_edit(
        &mut self,
        ui: &mut Ui,
        at: [f32; 2],
        existing: Option<(u64, String, [u8; 3], f32)>,
    ) {
        self.commit_text();
        let scale = self.scale();
        let (editing_item_id, initial_text, color, size) = match existing {
            Some((id, text, color, size)) => (Some(id), text, color, size),
            None => (
                None,
                String::new(),
                self.state.active_color(),
                TEXT_SIZES[self.state.data.width_index],
            ),
        };
        let box_size = compute_text_edit_box(&mut ui.text, &initial_text, size, scale);
        let m = self.monitor();
        let max_x = (m.rect.width as f32 / scale - box_size.0 - 20.0).max(16.0);
        let max_y = (m.rect.height as f32 / scale - box_size.1 - 20.0).max(16.0);
        let clamped_at = [at[0].clamp(16.0, max_x), at[1].clamp(16.0, max_y)];

        let Ok(surface) = Surface::new(
            Kind::Popup { activate: true },
            "Transparency Board Text",
            Role::TextInput,
        ) else {
            return;
        };
        let pad_x = (TEXT_EDITOR_PAD.0 * scale).round();
        let pad_y = (TEXT_EDITOR_PAD.1 * scale).round();
        let inner = Rect::new(
            pad_x,
            pad_y,
            (box_size.0 * scale).round(),
            (box_size.1 * scale).round(),
        );
        let Ok(field) = TextField::new(
            surface.hwnd(),
            inner,
            false,
            size * scale,
            Rgba::rgb8(color, 1.0),
        ) else {
            return;
        };
        let mut style = TextStyle::new("Segoe UI", size * scale);
        style.weight = 600;
        field.set_style(&style, Rgba::rgb8(color, 1.0));
        if !initial_text.is_empty() {
            let _ = field.set_text(&initial_text);
        }
        surface.set_text_field(Some(field.clone()));
        let mut editing = ActiveText {
            at: clamped_at,
            size,
            box_size,
            color,
            surface,
            field,
            editing_item_id,
            dirty: true,
        };
        // Present and focus immediately so the first keystroke lands in the RichEdit field.
        let (list, popup_size, inner) = build_text_editor(
            &self.theme,
            editing.box_size,
            editing.color,
            &editing.field,
            scale,
        );
        editing.field.set_rect(inner);
        let origin = (
            m.rect.x + (editing.at[0] * scale).round() as i32 - pad_x as i32,
            m.rect.y + (editing.at[1] * scale).round() as i32 - pad_y as i32,
        );
        if editing.surface.present(ui, origin, popup_size, list).is_ok() {
            editing.surface.show();
            let _ = editing.surface.take_focus();
            editing.field.focus();
            editing.dirty = false;
            self.active_text = Some(editing);
            self.canvas_dirty = true;
        }
    }

    fn refresh_active_text_box(&mut self, ui: &mut Ui) {
        let scale = self.scale();
        let Some(editing) = &mut self.active_text else {
            return;
        };
        let content = editing.field.text().unwrap_or_default();
        let next_size = compute_text_edit_box(&mut ui.text, &content, editing.size, scale);
        if (next_size.0 - editing.box_size.0).abs() > 2.0
            || (next_size.1 - editing.box_size.1).abs() > 2.0
        {
            editing.box_size = next_size;
            editing.dirty = true;
        }
    }

    fn commit_text(&mut self) {
        let Some(editing) = self.active_text.take() else {
            return;
        };
        let content = editing.field.text().unwrap_or_default();
        editing.surface.set_text_field(None);
        editing.surface.hide();
        drop(editing.surface);
        let trimmed = content.trim().to_owned();
        if let Some(id) = editing.editing_item_id {
            if self.state.update_text_item(id, trimmed) {
                self.schedule_save();
            }
        } else if !trimmed.is_empty() {
            self.state.add_item(
                editing.color,
                self.state.active_width(),
                false,
                ItemKind::Text {
                    at: editing.at,
                    text: trimmed,
                    size: editing.size,
                },
            );
            self.schedule_save();
        }
        if !self.pinned {
            let _ = self.toolbar.take_focus();
        }
        self.canvas_dirty = true;
        self.toolbar_dirty = true;
    }

    fn cancel_text(&mut self) {
        if let Some(editing) = self.active_text.take() {
            editing.surface.set_text_field(None);
            editing.surface.hide();
            drop(editing.surface);
            if !self.pinned {
                let _ = self.toolbar.take_focus();
            }
            self.canvas_dirty = true;
        }
    }

    // --- Keyboard shortcuts -------------------------------------------------------------------

    fn handle_key(&mut self, ui: &mut Ui, vk: u16) {
        if self.active_text.is_some() {
            if vk == VK_ESCAPE.0 {
                self.cancel_text();
            }
            return;
        }
        let ctrl = key_down(VK_CONTROL.0);
        let shift = key_down(VK_SHIFT.0);

        if vk == VK_ESCAPE.0 {
            if self.gesture.take().is_some() {
                release_capture();
                self.canvas_dirty = true;
                return;
            }
            if self.convert_open {
                self.convert_open = false;
                self.toolbar_dirty = true;
                return;
            }
            if self.state.selected.take().is_some() {
                self.hovered_handle = None;
                self.canvas_dirty = true;
                self.toolbar_dirty = true;
                return;
            }
            self.close_and_save();
            return;
        }
        if vk == VK_TAB.0 && !ctrl {
            self.set_pinned(!self.pinned);
            self.flush_save();
            return;
        }
        if ctrl {
            match vk {
                0x5A if shift => self.apply_toolbar_action(ui, ToolbarAction::Redo), // Ctrl+Shift+Z
                0x5A => self.apply_toolbar_action(ui, ToolbarAction::Undo),          // Ctrl+Z
                0x59 => self.apply_toolbar_action(ui, ToolbarAction::Redo),          // Ctrl+Y
                0x53 => self.apply_toolbar_action(ui, ToolbarAction::Share),         // Ctrl+S
                0x43 => self.copy_board_to_clipboard(ui),                            // Ctrl+C
                0x4E => self.apply_toolbar_action(ui, ToolbarAction::NewBoard),      // Ctrl+N
                k if k == VK_DELETE.0 && shift => {
                    self.apply_toolbar_action(ui, ToolbarAction::Clear);
                }
                0x31..=0x39 => {
                    let idx = (vk - 0x31) as usize;
                    self.apply_toolbar_action(ui, ToolbarAction::SwitchBoard(idx));
                }
                _ => {}
            }
            return;
        }

        match vk {
            k if k == VK_DELETE.0 || k == VK_BACK.0 => {
                if let Some(sel) = self.state.selected
                    && self.state.delete_item(sel)
                {
                    self.convert_open = false;
                    self.hovered_handle = None;
                    self.canvas_dirty = true;
                    self.toolbar_dirty = true;
                    self.schedule_save();
                }
            }
            0x56 | 0x30 => self.apply_toolbar_action(ui, ToolbarAction::Tool(Tool::Select)),      // V / 0
            0x50 | 0x31 => self.apply_toolbar_action(ui, ToolbarAction::Tool(Tool::Pen)),         // P / 1
            0x48 | 0x32 => self.apply_toolbar_action(ui, ToolbarAction::Tool(Tool::Highlighter)), // H / 2
            0x4C | 0x33 => self.apply_toolbar_action(ui, ToolbarAction::Tool(Tool::Line)),        // L / 3
            0x41 | 0x34 => self.apply_toolbar_action(ui, ToolbarAction::Tool(Tool::Arrow)),       // A / 4
            0x52 | 0x35 => self.apply_toolbar_action(ui, ToolbarAction::Tool(Tool::Rect)),        // R / 5
            0x4F | 0x36 => self.apply_toolbar_action(ui, ToolbarAction::Tool(Tool::Ellipse)),     // O / 6
            0x44 | 0x37 => self.apply_toolbar_action(ui, ToolbarAction::Tool(Tool::Diamond)),     // D / 7
            0x54 | 0x38 => self.apply_toolbar_action(ui, ToolbarAction::Tool(Tool::Text)),        // T / 8
            0x45 | 0x39 => self.apply_toolbar_action(ui, ToolbarAction::Tool(Tool::Eraser)),      // E / 9
            0x46 => self.apply_toolbar_action(ui, ToolbarAction::ToggleFill),                     // F
            0x43 => self.apply_toolbar_action(ui, ToolbarAction::ToggleConvert),                  // C
            0x42 => self.apply_toolbar_action(ui, ToolbarAction::CycleBackdrop),                  // B
            0x4D if self.monitors.len() > 1 => {
                self.apply_toolbar_action(ui, ToolbarAction::NextMonitor); // M
            }
            0xDB => {
                // '['
                if self.state.step_width(-1) {
                    self.canvas_dirty = true;
                    self.toolbar_dirty = true;
                    self.schedule_save();
                }
            }
            0xDD => {
                // ']'
                if self.state.step_width(1) {
                    self.canvas_dirty = true;
                    self.toolbar_dirty = true;
                    self.schedule_save();
                }
            }
            _ => {}
        }
    }

    // --- Pin (click-through) and multi-monitor ------------------------------------------------

    fn set_pinned(&mut self, pinned: bool) {
        if self.pinned == pinned {
            return;
        }
        self.commit_text();
        if self.gesture.take().is_some() {
            release_capture();
        }
        self.pinned = pinned;
        self.convert_open = false;
        self.hovered_handle = None;
        self.eraser_hover = None;
        self.canvas.set_click_through(pinned);
        self.toolbar.set_no_activate(pinned);
        // Re-center horizontally around the previous toolbar center when toggling full/pill size,
        // and keep the bottom edge anchored if the toolbar sits in the lower half of the display.
        let m = self.monitor();
        let s = self.scale();
        let (old_lw, old_lh) = toolbar_logical_size(!pinned);
        let (new_lw, new_lh) = toolbar_logical_size(pinned);
        let old_w = (old_lw * s).round() as i32;
        let old_h = (old_lh * s).round() as i32;
        let new_w = (new_lw * s).round() as u32;
        let new_h = (new_lh * s).round() as u32;
        let center_x = self.toolbar_origin.0 + old_w / 2;
        let mid_y = m.rect.y + m.rect.height / 2;
        let next_y = if self.toolbar_origin.1 + old_h / 2 >= mid_y {
            self.toolbar_origin.1 + old_h - new_h as i32
        } else {
            self.toolbar_origin.1
        };
        let proposed = (center_x - (new_w as i32) / 2, next_y);
        self.toolbar_origin = clamp_toolbar_origin(proposed, (new_w, new_h), m);
        self.toolbar_interaction.reset();
        self.canvas_dirty = true;
        self.toolbar_dirty = true;
        if !pinned {
            let _ = self.toolbar.take_focus();
        }
    }

    // --- Share (export screen + board as PNG) & clipboard copy --------------------------------

    fn capture_screen_and_board_while_hidden(&mut self, ui: &mut Ui) -> Result<export::RgbImage> {
        let m = self.monitor().clone();
        let scale = monitor_scale(&m);
        let (w, h, screen_bgra) = export::capture_monitor_bgra(&m)?;
        let list = build_canvas(
            &mut self.cache,
            &mut ui.text,
            CanvasParams {
                theme: &self.theme,
                board: self.state.active(),
                size: (w, h),
                scale,
                // Pinned=true omits the 1/255 hit-capture veil on Transparent backdrop while
                // keeping Dim / Blackboard / Whiteboard backdrops intact, with no handles/cursor.
                pinned: true,
                selected: None,
                active_handle: None,
                overlay: CanvasOverlay::None,
            },
        );
        let board_img = glaze_ui::render(ui, &list, w, h)?;
        export::composite_premul_bgra_over_screen(w, h, &screen_bgra, &board_img.pixels)
    }

    fn restore_surfaces(&mut self, ui: &mut Ui) {
        self.toolbar_interaction.reset();
        self.canvas_dirty = true;
        self.toolbar_dirty = true;
        let _ = self.present(ui);
        self.canvas.show();
        self.toolbar.show();
        if !self.pinned {
            let _ = self.toolbar.take_focus();
        }
        self.raise_toolbar();
    }

    fn share_png(&mut self, ui: &mut Ui) {
        self.commit_text();
        if self.gesture.take().is_some() {
            release_capture();
        }
        self.eraser_hover = None;

        // Hide Transparency Board's own windows + glass backdrop so the screen capture shows only
        // the apps/desktop underneath, and so Windows' Save As dialog opens completely unobstructed.
        self.toolbar.hide();
        self.canvas.hide();
        export::flush_dwm();

        let captured = self.capture_screen_and_board_while_hidden(ui);
        let board_name = self.state.active().name.clone();
        let outcome = match captured {
            Ok(image) => match export::pick_save_png_path(&board_name) {
                Some(path) => match export::write_png(&image, &path) {
                    Ok(()) => {
                        let name = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("board.png");
                        log::info!("exported Transparency Board PNG to {}", path.display());
                        Some((format!("Saved {name}"), NoticeTone::Notice))
                    }
                    Err(err) => {
                        log::warn!("exporting Transparency Board PNG: {err:#}");
                        Some((format!("Couldn't export PNG: {err}"), NoticeTone::Problem))
                    }
                },
                None => None,
            },
            Err(err) => {
                log::warn!("capturing screen for Transparency Board PNG: {err:#}");
                Some((format!("Couldn't capture screen: {err}"), NoticeTone::Problem))
            }
        };

        if let Some((msg, tone)) = outcome {
            self.set_notice(msg, tone);
        }
        self.restore_surfaces(ui);
    }

    fn copy_board_to_clipboard(&mut self, ui: &mut Ui) {
        self.commit_text();
        if self.gesture.take().is_some() {
            release_capture();
        }
        self.eraser_hover = None;

        self.toolbar.hide();
        self.canvas.hide();
        export::flush_dwm();
        let captured = self.capture_screen_and_board_while_hidden(ui);
        self.restore_surfaces(ui);

        match captured.and_then(|image| export::copy_to_clipboard(&image)) {
            Ok(()) => self.set_notice("Copied screen + board to clipboard", NoticeTone::Notice),
            Err(err) => {
                log::warn!("copying Transparency Board to clipboard: {err:#}");
                self.set_notice(format!("Couldn't copy image: {err}"), NoticeTone::Problem);
            }
        }
    }

    fn switch_next_monitor(&mut self, _ui: &mut Ui) {
        self.monitors = current_monitors();
        if self.monitors.len() <= 1 {
            return;
        }
        self.monitor_idx = (self.monitor_idx + 1) % self.monitors.len();
        let m = self.monitor();
        let scale = monitor_scale(m);
        self.toolbar_origin = default_toolbar_origin(m, scale, self.pinned);
        self.cache.clear();
        self.canvas_dirty = true;
        self.toolbar_dirty = true;
        if !self.pinned {
            let _ = self.toolbar.take_focus();
        }
    }

    fn to_dip(&self, p: glaze_ui::Point) -> [f32; 2] {
        let s = self.scale();
        [p.x / s, p.y / s]
    }

    fn eraser_radius(&self) -> f32 {
        (self.state.active_width() * 2.2).clamp(12.0, 32.0)
    }
}

fn make_shape_kind(tool: Tool, from: [f32; 2], to: [f32; 2]) -> ItemKind {
    match tool {
        Tool::Line => ItemKind::Line { from, to },
        Tool::Arrow => ItemKind::Arrow { from, to },
        Tool::Rect => ItemKind::Rect { from, to },
        Tool::Ellipse => ItemKind::Ellipse { from, to },
        Tool::Diamond => ItemKind::Diamond { from, to },
        _ => ItemKind::Line { from, to },
    }
}

fn compute_text_edit_box(text: &mut glaze_ui::Text, content: &str, size: f32, scale: f32) -> (f32, f32) {
    let mut style = TextStyle::new("Segoe UI", size * scale);
    style.weight = 600;
    let (mw, mh) = if content.is_empty() {
        (0.0, size * scale * 1.35)
    } else {
        text.measure(content, &style)
    };
    let (est_w, est_h) = estimate_text_box(content, size);
    let w = (mw / scale + 28.0).max(est_w + 20.0).clamp(180.0, 560.0);
    let h = (mh / scale + 4.0).max(est_h).max(size * 1.45);
    (w, h)
}

fn current_monitors() -> Vec<Monitor> {
    let mut mons = monitor_infos();
    if mons.is_empty() {
        mons.push(Monitor {
            device: "DISPLAY1".into(),
            rect: glaze_desktop::Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            work: glaze_desktop::Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1040,
            },
            dpi: 96,
            primary: true,
        });
    }
    mons
}

fn cursor_monitor_index(monitors: &[Monitor]) -> usize {
    let mut pt = POINT::default();
    // SAFETY: writes cursor screen coordinates into a local POINT.
    if unsafe { GetCursorPos(&mut pt) }.is_ok()
        && let Some(idx) = monitors
            .iter()
            .position(|m| m.rect.contains_point(pt.x, pt.y))
    {
        return idx;
    }
    monitors.iter().position(|m| m.primary).unwrap_or(0)
}

fn monitor_scale(m: &Monitor) -> f32 {
    (m.dpi.max(96) as f32) / 96.0
}

fn default_toolbar_origin(m: &Monitor, scale: f32, pinned: bool) -> (i32, i32) {
    let (lw, lh) = toolbar_logical_size(pinned);
    let w = (lw * scale).round() as i32;
    let h = (lh * scale).round() as i32;
    let margin = (24.0 * scale).round() as i32;
    let x = m.rect.x + (m.rect.width - w) / 2;
    let y = m.rect.y + m.rect.height - h - margin;
    clamp_toolbar_origin((x, y), (w as u32, h as u32), m)
}

fn clamp_toolbar_origin(origin: (i32, i32), size: (u32, u32), m: &Monitor) -> (i32, i32) {
    let pad = 8;
    let min_x = m.rect.x + pad;
    let min_y = m.rect.y + pad;
    let max_x = (m.rect.x + m.rect.width - size.0 as i32 - pad).max(min_x);
    let max_y = (m.rect.y + m.rect.height - size.1 as i32 - pad).max(min_y);
    (origin.0.clamp(min_x, max_x), origin.1.clamp(min_y, max_y))
}

fn key_down(vk: u16) -> bool {
    // SAFETY: read-only key state query on the calling UI thread.
    unsafe { GetKeyState(i32::from(vk)) < 0 }
}

fn set_capture(hwnd: windows::Win32::Foundation::HWND) {
    // SAFETY: captures mouse input to our own window during an active drag.
    unsafe {
        let _ = SetCapture(hwnd);
    }
}

fn release_capture() {
    // SAFETY: releases our own window's mouse capture.
    unsafe {
        let _ = ReleaseCapture();
    }
}
