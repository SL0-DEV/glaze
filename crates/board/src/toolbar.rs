//! Floating Glaze-native toolbar for Transparency Board.
//!
//! Built strictly on Glaze's UI kit (`glaze_ui::Frame`, matching `edit-pill.png` and
//! `flyouts/kit.rs`):
//! - **No outlines**: controls are fills and washes inside concentric cards (`theme.radius.card`);
//!   only `Frame::surface` draws the glass/surface body (and Solid's hairline when glass is off).
//! - **Style-aware geometry**: controls use `f.control_radius(h)` (capsules/circles in Liquid &
//!   One UI, crisp rounded rects in Fluent, Solid & Mono), built-in `ButtonKind` pills,
//!   `quiet_icon_button`, and the kit's spacing (`metrics.pad`, `metrics.gap`, `metrics.control`).
//! - **Quiet edit-pill rhythm**: board tabs + actions + primary **Done** pill on top, tools &
//!   style inside a concentric card, and one calm `Footnote` hint line underneath.

use glaze_ui::icons::{Icon, IconPath};
use glaze_ui::layout::Align;
use glaze_ui::{
    ButtonKind, DisplayList, Frame, Glass, HitId, Interaction, Op, Rect, Rgba, Role, Text,
    TextRole, Theme,
};

use crate::model::{BoardState, MAX_BOARDS, PALETTE, ShapeKind, Tool, WIDTHS};

// --- Hit IDs ----------------------------------------------------------------------------------

pub const HIT_DRAG: HitId = 1;
pub const HIT_TOOL_BASE: HitId = 100; // 100..109 -> Tool::ALL
pub const HIT_COLOR_BASE: HitId = 200; // 200..207 -> PALETTE
pub const HIT_WIDTH_BASE: HitId = 300; // 300..303 -> WIDTHS
pub const HIT_FILL: HitId = 350;
pub const HIT_UNDO: HitId = 400;
pub const HIT_REDO: HitId = 401;
pub const HIT_CLEAR: HitId = 402;
pub const HIT_BACKDROP: HitId = 403;
pub const HIT_PIN: HitId = 404;
pub const HIT_MONITOR: HitId = 405;
pub const HIT_CLOSE: HitId = 406;
pub const HIT_SHARE: HitId = 407;
pub const HIT_CONVERT: HitId = 408;
pub const HIT_BOARD_ADD: HitId = 410;
pub const HIT_BOARD_TAB_BASE: HitId = 500; // 500..515 -> switch board i
pub const HIT_BOARD_DEL_BASE: HitId = 600; // 600..615 -> delete board i
pub const HIT_CONVERT_SHAPE_BASE: HitId = 700; // 700..704 -> ShapeKind::ALL

/// Actions triggered by clicking a toolbar control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarAction {
    Tool(Tool),
    Color(usize),
    Width(usize),
    ToggleFill,
    Undo,
    Redo,
    Clear,
    CycleBackdrop,
    TogglePin,
    NextMonitor,
    Share,
    ToggleConvert,
    ConvertTo(ShapeKind),
    Close,
    NewBoard,
    SwitchBoard(usize),
    DeleteBoard(usize),
}

/// Decodes a toolbar hit id into its action (`None` for drag grip or empty body).
pub fn decode_hit(id: HitId) -> Option<ToolbarAction> {
    match id {
        HIT_FILL => Some(ToolbarAction::ToggleFill),
        HIT_UNDO => Some(ToolbarAction::Undo),
        HIT_REDO => Some(ToolbarAction::Redo),
        HIT_CLEAR => Some(ToolbarAction::Clear),
        HIT_BACKDROP => Some(ToolbarAction::CycleBackdrop),
        HIT_PIN => Some(ToolbarAction::TogglePin),
        HIT_MONITOR => Some(ToolbarAction::NextMonitor),
        HIT_SHARE => Some(ToolbarAction::Share),
        HIT_CONVERT => Some(ToolbarAction::ToggleConvert),
        HIT_CLOSE => Some(ToolbarAction::Close),
        HIT_BOARD_ADD => Some(ToolbarAction::NewBoard),
        id if (HIT_CONVERT_SHAPE_BASE..HIT_CONVERT_SHAPE_BASE + ShapeKind::ALL.len() as u32)
            .contains(&id) =>
        {
            Some(ToolbarAction::ConvertTo(
                ShapeKind::ALL[(id - HIT_CONVERT_SHAPE_BASE) as usize],
            ))
        }
        id if (HIT_TOOL_BASE..HIT_TOOL_BASE + Tool::ALL.len() as u32).contains(&id) => {
            Some(ToolbarAction::Tool(Tool::ALL[(id - HIT_TOOL_BASE) as usize]))
        }
        id if (HIT_COLOR_BASE..HIT_COLOR_BASE + PALETTE.len() as u32).contains(&id) => {
            Some(ToolbarAction::Color((id - HIT_COLOR_BASE) as usize))
        }
        id if (HIT_WIDTH_BASE..HIT_WIDTH_BASE + WIDTHS.len() as u32).contains(&id) => {
            Some(ToolbarAction::Width((id - HIT_WIDTH_BASE) as usize))
        }
        id if (HIT_BOARD_TAB_BASE..HIT_BOARD_TAB_BASE + MAX_BOARDS as u32).contains(&id) => {
            Some(ToolbarAction::SwitchBoard((id - HIT_BOARD_TAB_BASE) as usize))
        }
        id if (HIT_BOARD_DEL_BASE..HIT_BOARD_DEL_BASE + MAX_BOARDS as u32).contains(&id) => {
            Some(ToolbarAction::DeleteBoard((id - HIT_BOARD_DEL_BASE) as usize))
        }
        _ => None,
    }
}

/// Human-readable status sentence matching Glaze's edit pill footer style.
pub fn hover_hint(id: Option<HitId>, state: &BoardState, pinned: bool) -> String {
    let Some(id) = id else {
        if let Some(kind) = state.selected_shape_kind() {
            return format!(
                "{} selected · Drag handles to resize (Shift keeps ratio) · C to convert · Del to remove",
                kind.label()
            );
        }
        if state.selected_item().is_some() {
            return "Selected · Drag handles to resize · Drag to move · Del to remove".into();
        }
        return format!(
            "{} · Drag to draw · Right-click to erase · Ctrl+S to share · Tab to pin · Esc when done",
            state.data.tool.label()
        );
    };
    if id == HIT_DRAG {
        return "Drag to move toolbar".into();
    }
    match decode_hit(id) {
        Some(ToolbarAction::Tool(tool)) => match tool {
            Tool::Line | Tool::Arrow => format!("{} · Hold Shift for 45° snap", tool.label()),
            Tool::Rect | Tool::Ellipse | Tool::Diamond => {
                format!("{} · Hold Shift for 1:1 shape", tool.label())
            }
            Tool::Text => "Text (T) · Click anywhere to type · Enter commits".into(),
            Tool::Select => "Select (V) · Drag to move · Del to remove".into(),
            _ => tool.label().into(),
        },
        Some(ToolbarAction::Color(i)) => format!("Color · {}", PALETTE[i].name),
        Some(ToolbarAction::Width(i)) => format!("Stroke width · {:.0} px ([ / ] or scroll)", WIDTHS[i]),
        Some(ToolbarAction::ToggleFill) => {
            if state.data.filled {
                "Shape fill · On (F)".into()
            } else {
                "Shape fill · Outline only (F)".into()
            }
        }
        Some(ToolbarAction::Undo) => "Undo (Ctrl+Z)".into(),
        Some(ToolbarAction::Redo) => "Redo (Ctrl+Y)".into(),
        Some(ToolbarAction::Clear) => "Clear active board (undoable)".into(),
        Some(ToolbarAction::CycleBackdrop) => {
            format!("Backdrop · {} (B to cycle)", state.active().backdrop.label())
        }
        Some(ToolbarAction::TogglePin) => {
            if pinned {
                "Resume drawing (Tab)".into()
            } else {
                "Pin overlay & click through to apps underneath (Tab)".into()
            }
        }
        Some(ToolbarAction::NextMonitor) => "Move Transparency Board to next display (M)".into(),
        Some(ToolbarAction::Share) => {
            "Share · Export screen + board as PNG (Ctrl+S) · Ctrl+C copies".into()
        }
        Some(ToolbarAction::ToggleConvert) => {
            if let Some(kind) = state.selected_shape_kind() {
                format!("Convert {} to another shape (C)", kind.label())
            } else {
                "Convert shape · Select or draw a shape first".into()
            }
        }
        Some(ToolbarAction::ConvertTo(target)) => {
            format!("Convert selected shape to {}", target.label())
        }
        Some(ToolbarAction::Close) => "Done (Esc) · Keeps boards until PC shutdown".into(),
        Some(ToolbarAction::NewBoard) => "New board (Ctrl+N)".into(),
        Some(ToolbarAction::SwitchBoard(i)) => {
            let name = state
                .data
                .boards
                .get(i)
                .map_or("Board", |b| b.name.as_str());
            format!("Switch to {name} (Ctrl+{})", i + 1)
        }
        Some(ToolbarAction::DeleteBoard(_)) => "Remove board".into(),
        None => "Transparency Board".into(),
    }
}

// --- Custom Lucide-grid (24x24) SVG icon paths ------------------------------------------------

static ICON_SELECT: IconPath = IconPath {
    name: "board-select",
    d: "M5 3l14 9-6.5 1.5L10 20 5 3Z",
};
static ICON_PEN: IconPath = IconPath {
    name: "board-pen",
    d: "M17 3a2.85 2.83 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5Z",
};
static ICON_HIGHLIGHTER: IconPath = IconPath {
    name: "board-highlighter",
    d: "m9 11-6 6v3h9l3-3M22 12l-4.6 4.6a2 2 0 0 1-2.8 0l-5.2-5.2a2 2 0 0 1 0-2.8L14 4",
};
static ICON_LINE: IconPath = IconPath {
    name: "board-line",
    d: "M5 19L19 5",
};
static ICON_ARROW: IconPath = IconPath {
    name: "board-arrow",
    d: "M5 19L19 5M11 5h8v8",
};
static ICON_RECT: IconPath = IconPath {
    name: "board-rect",
    d: "M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6Z",
};
static ICON_ELLIPSE: IconPath = IconPath {
    name: "board-ellipse",
    d: "M12 5a7 7 0 1 0 0 14 7 7 0 1 0 0-14Z",
};
static ICON_DIAMOND: IconPath = IconPath {
    name: "board-diamond",
    d: "M12 3l9 9-9 9-9-9 9-9Z",
};
static ICON_TEXT: IconPath = IconPath {
    name: "board-text",
    d: "M5 6V4h14v2M12 4v16M9 20h6",
};
static ICON_ERASER: IconPath = IconPath {
    name: "board-eraser",
    d: "m7 21-4.3-4.3c-1-1-1-2.5 0-3.4l9.6-9.6c1-1 2.5-1 3.4 0l5.6 5.6c1 1 1 2.5 0 3.4L13 21M22 21H7M5 11l9 9",
};
static ICON_FILL: IconPath = IconPath {
    name: "board-fill",
    d: "M12 2.7l5.7 5.7a8 8 0 1 1-11.4 0L12 2.7Z",
};
static ICON_SHARE: IconPath = IconPath {
    name: "board-share",
    d: "M4 12v8a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-8M16 6l-4-4-4 4M12 2v13",
};
static ICON_CONVERT: IconPath = IconPath {
    name: "board-convert",
    d: "M8 3 4 7l4 4M4 7h16M16 21l4-4-4-4M20 17H4",
};

fn shape_icon(kind: ShapeKind) -> Icon {
    match kind {
        ShapeKind::Rect => Icon::Path(&ICON_RECT),
        ShapeKind::Ellipse => Icon::Path(&ICON_ELLIPSE),
        ShapeKind::Diamond => Icon::Path(&ICON_DIAMOND),
        ShapeKind::Arrow => Icon::Path(&ICON_ARROW),
        ShapeKind::Line => Icon::Path(&ICON_LINE),
    }
}

fn tool_icon(tool: Tool) -> Icon {
    match tool {
        Tool::Select => Icon::Path(&ICON_SELECT),
        Tool::Pen => Icon::Path(&ICON_PEN),
        Tool::Highlighter => Icon::Path(&ICON_HIGHLIGHTER),
        Tool::Line => Icon::Path(&ICON_LINE),
        Tool::Arrow => Icon::Path(&ICON_ARROW),
        Tool::Rect => Icon::Path(&ICON_RECT),
        Tool::Ellipse => Icon::Path(&ICON_ELLIPSE),
        Tool::Diamond => Icon::Path(&ICON_DIAMOND),
        Tool::Text => Icon::Path(&ICON_TEXT),
        Tool::Eraser => Icon::Path(&ICON_ERASER),
    }
}

/// Output of laying out the floating toolbar for one frame.
pub struct ToolbarFrame {
    pub list: DisplayList,
    pub size: (u32, u32),
    pub glass: Option<Glass>,
}

/// Tone for a transient status message in the footer (matching Glaze's edit pill `Tone`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeTone {
    /// Outcome of a recent action (e.g. `"Saved Board 1.png"`).
    Notice,
    /// Action failed (e.g. `"Couldn't export PNG"`).
    Problem,
}

/// Parameters for laying out the floating toolbar for one frame.
pub struct ToolbarParams<'a> {
    pub theme: &'a Theme,
    pub state: &'a BoardState,
    pub interaction: &'a Interaction,
    pub scale: f32,
    pub pinned: bool,
    pub multi_monitor: bool,
    pub glass_available: bool,
    pub convert_open: bool,
    pub notice: Option<(&'a str, NoticeTone)>,
}

/// Logical dimensions of the full drawing toolbar vs collapsed pinned pill.
pub fn toolbar_logical_size(pinned: bool) -> (f32, f32) {
    if pinned {
        (344.0, 52.0)
    } else {
        (808.0, 128.0)
    }
}

/// Builds the floating toolbar [`DisplayList`], physical pixel size, and optional glass shape
/// strictly on Glaze's kit (`Frame::surface`, concentric cards, style-aware controls, no outlines).
pub fn build_toolbar(text: &mut Text, params: ToolbarParams<'_>) -> ToolbarFrame {
    let ToolbarParams {
        theme,
        state,
        interaction,
        scale,
        pinned,
        multi_monitor,
        glass_available,
        convert_open,
        notice,
    } = params;

    let (lw, lh) = toolbar_logical_size(pinned);
    let w = (lw * scale).round() as u32;
    let h = (lh * scale).round() as u32;
    let full = Rect::new(0.0, 0.0, w as f32, h as f32);

    let mut f = Frame::new(text, theme, scale, interaction);
    // Capsule pill when collapsed/pinned in capsule styles; panel radius otherwise.
    let glass = if pinned && theme.radius.control.is_none() {
        f.surface_shaped(full, full.height() * 0.5, glass_available)
    } else {
        f.surface(full, glass_available)
    };

    if pinned {
        build_pinned_pill(&mut f, full, state);
    } else {
        build_full_panel(
            &mut f,
            full,
            state,
            multi_monitor,
            convert_open,
            interaction.hover,
            notice,
        );
    }

    ToolbarFrame {
        list: f.list,
        size: (w, h),
        glass,
    }
}

fn build_pinned_pill(f: &mut Frame<'_>, full: Rect, state: &BoardState) {
    let pad = f.px((f.theme.metrics.pad - 6.0).clamp(8.0, 10.0));
    let inner = full.inflate(-pad);
    let control = inner.height();
    let gap = f.px(f.theme.metrics.gap - 2.0);

    let (grip, rest) = inner.take_left(f.px(22.0), f.px(4.0));
    f.hit(HIT_DRAG, grip, Role::Button, "Drag toolbar", true, None);
    f.icon(grip, Icon::Grip, 14.0, f.theme.color.tertiary);

    let (done_w, _) = f.button_size("Done", false);
    let (done_r, rest) = rest.take_right(done_w, gap);
    f.button(HIT_CLOSE, done_r, "Done", None, ButtonKind::Filled, true);

    let (draw_w, _) = f.button_size("Draw", false);
    let (draw_r, rest) = rest.take_right(draw_w, f.px(4.0));
    f.button(HIT_PIN, draw_r, "Draw", None, ButtonKind::Gray, true);

    let (share_r, title_r) = rest.take_right(control, gap);
    style_icon_button(
        f,
        HIT_SHARE,
        share_r,
        Icon::Path(&ICON_SHARE),
        "Share screen + board as PNG (Ctrl+S)",
        false,
        true,
    );

    let label = format!("{} · Pinned", state.active().name);
    f.text_in(
        Rect::new(title_r.left, inner.top, title_r.width(), control),
        &label,
        TextRole::Callout,
        f.theme.color.label,
        Align::Start,
    );
}

fn build_full_panel(
    f: &mut Frame<'_>,
    full: Rect,
    state: &BoardState,
    multi_monitor: bool,
    convert_open: bool,
    hovered: Option<HitId>,
    notice: Option<(&str, NoticeTone)>,
) {
    let pad = f.px((f.theme.metrics.pad - 4.0).max(10.0));
    let gap = f.px((f.theme.metrics.gap - 2.0).max(6.0));
    let control = f.px(f.theme.metrics.control);
    let inner = full.inflate(-pad);

    // 3 vertical bands matching Glaze's edit pill & Control Center rhythm:
    // 1. Header control row (Grip · Boards segmented track · + | Backdrop · Undo/Redo · Clear · Monitor · Pin · Share · Done)
    // 2. Concentric tool/style card (`theme.color.card`, `theme.radius.card`, zero outlines)
    // 3. Calm `Footnote` status line (`theme.color.tertiary`, matching `edit-pill.png`)
    let (top_row, rest) = inner.take_top(control, gap);
    let foot_h = f.line(TextRole::Footnote);
    let (status_row, card_area) = rest.take_bottom(foot_h, f.px(6.0));

    // --- Band 1: Header row -------------------------------------------------------------------
    let (grip, row_rest) = top_row.take_left(f.px(20.0), f.px(4.0));
    f.hit(HIT_DRAG, grip, Role::Button, "Drag to move toolbar", true, None);
    f.icon(grip, Icon::Grip, 14.0, f.theme.color.tertiary);

    // Right side: primary Done pill, Share pill, Pin, Monitor, Clear, Undo/Redo, Backdrop
    let (done_w, _) = f.button_size("Done", false);
    let (done_r, right_rest) = row_rest.take_right(done_w, gap);
    f.button(HIT_CLOSE, done_r, "Done", None, ButtonKind::Filled, true);

    let (share_w, _) = f.button_size("Share", true);
    let (share_r, right_rest) = right_rest.take_right(share_w, gap);
    f.button(
        HIT_SHARE,
        share_r,
        "Share",
        Some(Icon::Path(&ICON_SHARE)),
        ButtonKind::Gray,
        true,
    );

    let icon_gap = f.px(2.0);
    let (pin_r, right_rest) = right_rest.take_right(control, icon_gap);
    style_icon_button(f, HIT_PIN, pin_r, Icon::Pin, "Pin click-through overlay (Tab)", false, true);

    let right_rest = if multi_monitor {
        let (mon_r, r) = right_rest.take_right(control, icon_gap);
        style_icon_button(f, HIT_MONITOR, mon_r, Icon::Desktop, "Move to next display (M)", false, true);
        r
    } else {
        right_rest
    };

    let (clear_r, right_rest) = right_rest.take_right(control, icon_gap);
    style_icon_button(
        f,
        HIT_CLEAR,
        clear_r,
        Icon::Delete,
        "Clear active board",
        false,
        !state.active().items.is_empty(),
    );

    let (redo_r, right_rest) = right_rest.take_right(control, icon_gap);
    f.quiet_icon_button(HIT_REDO, redo_r, Icon::Redo, "Redo (Ctrl+Y)", state.can_redo(), false);
    let (undo_r, right_rest) = right_rest.take_right(control, gap);
    f.quiet_icon_button(HIT_UNDO, undo_r, Icon::Undo, "Undo (Ctrl+Z)", state.can_undo(), false);

    // Backdrop mode pill (`ButtonKind::Gray`, matching `+ Add widget` in edit-pill.png)
    let bg_label = state.active().backdrop.label();
    let (bg_w, _) = f.button_size(bg_label, false);
    let (bg_r, right_rest) = right_rest.take_right(bg_w.max(f.px(92.0)), gap);
    f.button(HIT_BACKDROP, bg_r, bg_label, None, ButtonKind::Gray, true);

    // Convert selected shape button (enabled whenever a convertible shape is selected)
    let selected_shape = state.selected_shape_kind();
    let show_convert_picker = convert_open && selected_shape.is_some();
    let (conv_w, _) = f.button_size("Convert", true);
    let (conv_r, left_rest) = right_rest.take_right(conv_w, gap);
    f.button(
        HIT_CONVERT,
        conv_r,
        "Convert",
        Some(Icon::Path(&ICON_CONVERT)),
        if show_convert_picker {
            ButtonKind::Tinted
        } else {
            ButtonKind::Gray
        },
        selected_shape.is_some(),
    );

    // Left side: Boards segmented well (`theme.color.well` track + active `theme.color.fill` capsule) + `+`
    let show_del = state.data.boards.len() > 1;
    let mut visible: Vec<usize> = (0..state.data.boards.len()).collect();
    if visible.len() > 5 {
        let active = state.data.active_board;
        let start = active.saturating_sub(2).min(visible.len() - 5);
        visible = visible[start..start + 5].to_vec();
    }
    let add_w = control;
    let track_inset = f.px(3.0);
    let tab_h = (control - track_inset * 2.0).max(f.px(22.0));
    let mut tab_widths = Vec::with_capacity(visible.len());
    let mut total_tabs_w = track_inset * 2.0;
    let max_track_w = (left_rest.width() - add_w - f.px(6.0)).max(f.px(96.0));
    let mut drawn_tabs = Vec::new();
    for idx in visible {
        let active = idx == state.data.active_board;
        let del_w = if show_del && active { f.px(20.0) } else { 0.0 };
        let w = f.px(68.0) + del_w;
        if total_tabs_w + w > max_track_w && !drawn_tabs.is_empty() {
            break;
        }
        total_tabs_w += w + if drawn_tabs.is_empty() { 0.0 } else { f.px(2.0) };
        tab_widths.push((idx, w, del_w));
        drawn_tabs.push(idx);
    }

    let track_r = Rect::new(left_rest.left, top_row.top, total_tabs_w, control);
    let track_rad = f.control_radius(track_r.height());
    f.fill(track_r, track_rad, f.theme.color.well);

    let mut tx = track_r.left + track_inset;
    let ty = track_r.top + track_inset;
    let seg_rad = (track_rad - track_inset).max(f.px(4.0));
    for (idx, w, del_w) in tab_widths {
        let board = &state.data.boards[idx];
        let active = idx == state.data.active_board;
        let seg_r = Rect::new(tx, ty, w, tab_h);
        if active {
            f.fill(seg_r, seg_rad, f.theme.color.fill);
        }
        let main_r = Rect::new(seg_r.left, seg_r.top, seg_r.width() - del_w, seg_r.height());
        let tab_id = HIT_BOARD_TAB_BASE + idx as u32;
        f.wash(tab_id, main_r, seg_rad, true);
        f.hit(tab_id, main_r, Role::Tab, &board.name, true, Some(active));
        f.text_in(
            main_r,
            &board.name,
            TextRole::Callout,
            if active {
                f.theme.color.label
            } else {
                f.theme.color.secondary
            },
            Align::Center,
        );
        if del_w > 0.0 {
            let del_r = Rect::new(main_r.right, seg_r.top, del_w, seg_r.height());
            let del_id = HIT_BOARD_DEL_BASE + idx as u32;
            f.wash(del_id, del_r, seg_rad, true);
            f.hit(del_id, del_r, Role::Button, "Remove board", true, None);
            f.icon(del_r, Icon::Close, 11.0, f.theme.color.secondary);
        }
        tx = seg_r.right + f.px(2.0);
    }

    let add_r = Rect::new(track_r.right + f.px(4.0), top_row.top, add_w, control);
    let can_add = state.data.boards.len() < MAX_BOARDS;
    style_icon_button(f, HIT_BOARD_ADD, add_r, Icon::Add, "New board (Ctrl+N)", false, can_add);

    // --- Band 2: Concentric Tools & Style Card (`theme.color.card`, zero outlines) -----------
    let card_rad = f.px(f.theme.radius.card).min(card_area.height() * 0.5);
    f.fill(card_area, card_rad, f.theme.color.card);
    let card_pad = f.px(8.0);
    let tools_inner = Rect::new(
        card_area.left + card_pad,
        card_area.top + f.px(4.0),
        card_area.width() - card_pad * 2.0,
        card_area.height() - f.px(8.0),
    );

    if let Some(current_shape) = selected_shape.filter(|_| show_convert_picker) {
        build_convert_strip(f, tools_inner, current_shape);
    } else {
        build_tools_strip(f, tools_inner, state);
    }

    // --- Band 3: Calm Footnote status line (matching edit-pill.png) ---------------------------
    let (status_text, status_color) = match notice {
        Some((msg, NoticeTone::Notice)) => (msg.to_owned(), f.theme.color.secondary),
        Some((msg, NoticeTone::Problem)) => (msg.to_owned(), f.theme.color.warning),
        None => (hover_hint(hovered, state, false), f.theme.color.tertiary),
    };
    let status_inset = f.px(8.0);
    f.text_in(
        Rect::new(
            status_row.left + status_inset,
            status_row.top,
            status_row.width() - status_inset * 2.0,
            status_row.height(),
        ),
        &status_text,
        TextRole::Footnote,
        status_color,
        Align::Start,
    );
}

fn card_divider(f: &mut Frame<'_>, x: f32, row: Rect, after: f32) -> f32 {
    let inset = f.px(6.0);
    f.separator_v(row.top + inset, row.bottom - inset, x);
    x + after
}

fn build_convert_strip(f: &mut Frame<'_>, tools_inner: Rect, current: ShapeKind) {
    let btn_h = f.px(32.0).min(tools_inner.height());
    let btn_y = tools_inner.center().y - btn_h * 0.5;
    let gap = f.px(8.0);

    let (close_r, rest) = tools_inner.take_right(btn_h, f.px(6.0));
    style_icon_button(
        f,
        HIT_CONVERT,
        Rect::new(close_r.left, btn_y, btn_h, btn_h),
        Icon::Close,
        "Back to drawing tools",
        false,
        true,
    );

    let label_w = f.px(76.0);
    let (label_r, strip) = rest.take_left(label_w, f.px(8.0));
    f.text_in(
        Rect::new(label_r.left + f.px(4.0), btn_y, label_r.width() - f.px(4.0), btn_h),
        "Convert to",
        TextRole::Callout,
        f.theme.color.secondary,
        Align::Start,
    );

    let widths: Vec<f32> = ShapeKind::ALL
        .iter()
        .map(|kind| f.button_size(kind.label(), true).0)
        .collect();
    let total_w: f32 =
        widths.iter().sum::<f32>() + gap * (ShapeKind::ALL.len().saturating_sub(1)) as f32;
    let mut x = strip.left + ((strip.width() - total_w) * 0.5).max(0.0);

    for (i, (&kind, w)) in ShapeKind::ALL.iter().zip(widths).enumerate() {
        let rect = Rect::new(x, btn_y, w, btn_h);
        let active = kind == current;
        f.button(
            HIT_CONVERT_SHAPE_BASE + i as u32,
            rect,
            kind.label(),
            Some(shape_icon(kind)),
            if active {
                ButtonKind::Filled
            } else {
                ButtonKind::Gray
            },
            true,
        );
        x = rect.right + gap;
    }
}

fn build_tools_strip(f: &mut Frame<'_>, tools_inner: Rect, state: &BoardState) {
    let tool_d = f.px(32.0).min(tools_inner.height());
    let tool_y = tools_inner.center().y - tool_d * 0.5;
    let tool_gap = f.px(3.0);
    let sw_hit = f.px(24.0);
    let sw_dot = f.px(15.0);
    let sw_y = tools_inner.center().y - sw_hit * 0.5;
    let w_hit = f.px(24.0);
    let w_y = tools_inner.center().y - w_hit * 0.5;
    let div_pad_l = f.px(6.0);
    let div_pad_r = f.px(10.0);
    let fill_gap = f.px(5.0);

    // Center the full tools + colors + widths + fill strip inside the card so left & right
    // breathing room match cleanly across every Glaze style (One UI, Liquid, Fluent, Solid, Mono).
    let content_w = Tool::ALL.len() as f32 * tool_d
        + (Tool::ALL.len() - 1) as f32 * tool_gap
        + (div_pad_l + div_pad_r)
        + PALETTE.len() as f32 * sw_hit
        + (PALETTE.len() - 1) as f32 * f.px(3.0)
        + (div_pad_l + div_pad_r)
        + WIDTHS.len() as f32 * w_hit
        + (WIDTHS.len() - 1) as f32 * f.px(3.0)
        + fill_gap
        + tool_d;
    let mut x = tools_inner.left + ((tools_inner.width() - content_w) * 0.5).max(0.0);

    for (i, &tool) in Tool::ALL.iter().enumerate() {
        let rect = Rect::new(x, tool_y, tool_d, tool_d);
        let active = state.data.tool == tool;
        tool_badge_button(
            f,
            HIT_TOOL_BASE + i as u32,
            rect,
            tool_icon(tool),
            tool.label(),
            active,
        );
        x = rect.right + if i + 1 < Tool::ALL.len() { tool_gap } else { 0.0 };
    }

    x = card_divider(f, x + div_pad_l, tools_inner, div_pad_r);

    // Color swatches (circular dots, calm selection ring using label ink)
    for (i, swatch) in PALETTE.iter().enumerate() {
        let rect = Rect::new(x, sw_y, sw_hit, sw_hit);
        let id = HIT_COLOR_BASE + i as u32;
        let selected = state.data.color_index == i;
        f.wash(id, rect, sw_hit * 0.5, true);
        f.hit(id, rect, Role::RadioButton, swatch.name, true, Some(selected));
        let cx = rect.center().x;
        let cy = rect.center().y;
        let dot = Rect::new(cx - sw_dot * 0.5, cy - sw_dot * 0.5, sw_dot, sw_dot);
        if selected {
            let ring = dot.inflate(f.px(3.0));
            f.push(Op::Stroke {
                rect: ring,
                radius: ring.width() * 0.5,
                width: (1.75 * f.s).max(1.5),
                color: f.theme.color.label,
            });
        }
        f.push(Op::Fill {
            rect: dot,
            radius: sw_dot * 0.5,
            color: Rgba::rgb8(swatch.rgb, 1.0),
        });
        // Subtle contrast ring only for pure white or near-black swatches so they read on any theme.
        if i >= 6 {
            f.push(Op::Stroke {
                rect: dot,
                radius: sw_dot * 0.5,
                width: (0.75 * f.s).max(0.75),
                color: f.theme.color.separator,
            });
        }
        x = rect.right + if i + 1 < PALETTE.len() { f.px(3.0) } else { 0.0 };
    }

    x = card_divider(f, x + div_pad_l, tools_inner, div_pad_r);

    // Stroke sizes + Fill toggle
    let dot_sizes = [4.0_f32, 7.0, 10.5, 14.0];
    for (i, &visual_d) in dot_sizes.iter().enumerate() {
        let rect = Rect::new(x, w_y, w_hit, w_hit);
        let id = HIT_WIDTH_BASE + i as u32;
        let selected = state.data.width_index == i;
        let rad = f.control_radius(w_hit);
        f.fill(
            rect,
            rad,
            if selected {
                f.theme.color.accent_wash
            } else {
                Rgba::TRANSPARENT
            },
        );
        f.wash(id, rect, rad, true);
        f.hit(
            id,
            rect,
            Role::RadioButton,
            &format!("Stroke width {}", i + 1),
            true,
            Some(selected),
        );
        let d = f.px(visual_d);
        let cx = rect.center().x;
        let cy = rect.center().y;
        f.push(Op::Fill {
            rect: Rect::new(cx - d * 0.5, cy - d * 0.5, d, d),
            radius: d * 0.5,
            color: if selected {
                f.theme.color.accent
            } else {
                f.theme.color.secondary
            },
        });
        x = rect.right + if i + 1 < dot_sizes.len() { f.px(3.0) } else { 0.0 };
    }

    let fill_r = Rect::new(x + fill_gap, tool_y, tool_d, tool_d);
    style_icon_button(
        f,
        HIT_FILL,
        fill_r,
        Icon::Path(&ICON_FILL),
        "Toggle shape fill (F)",
        state.data.filled,
        true,
    );
}

/// Style-aware icon button matching `crates/shell/src/flyouts/kit.rs::header_button`:
/// circular in Liquid/One UI, rounded-rect in Fluent/Solid/Mono, `accent_wash` + `accent` when on.
fn style_icon_button(
    f: &mut Frame<'_>,
    id: HitId,
    rect: Rect,
    icon: Icon,
    label: &str,
    active: bool,
    enabled: bool,
) {
    let d = rect.width().min(rect.height());
    let r = rect.place(d, d, Align::Center, Align::Center);
    let radius = f.control_radius(d);
    let c = f.theme.color;
    f.fill(
        r,
        radius,
        if active && enabled {
            c.accent_wash
        } else {
            Rgba::TRANSPARENT
        },
    );
    f.wash(id, r, radius, enabled);
    let ink = if !enabled {
        c.quaternary
    } else if active {
        c.accent
    } else {
        c.label
    };
    f.icon(r, icon, 16.0, ink);
    f.focus_ring(id, r, radius);
    f.hit(id, r, Role::Button, label, enabled, active.then_some(true));
}

/// Active tool badge matching Control Center's circular/style-aware toggle badges:
/// solid `accent` fill with `on_accent` glyph when selected, quiet wash at rest.
fn tool_badge_button(
    f: &mut Frame<'_>,
    id: HitId,
    rect: Rect,
    icon: Icon,
    label: &str,
    active: bool,
) {
    let radius = f.control_radius(rect.height());
    let c = f.theme.color;
    f.fill(
        rect,
        radius,
        if active { c.accent } else { Rgba::TRANSPARENT },
    );
    f.wash(id, rect, radius, true);
    f.icon(
        rect,
        icon,
        16.0,
        if active { c.on_accent } else { c.label },
    );
    f.focus_ring(id, rect, radius);
    f.hit(id, rect, Role::Button, label, true, active.then_some(true));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SessionData;

    #[test]
    fn toolbar_renders_full_and_pinned_modes_with_valid_hits() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut theme = Theme::new(
            glaze_ui::Style::OneUi,
            glaze_ui::Scheme::Dark,
            Rgba::rgb8([242, 242, 244], 1.0),
        );
        theme.color.accent = Rgba::rgb8([242, 242, 244], 1.0);
        theme.color.on_accent = Rgba::rgb8([17, 17, 19], 1.0);
        theme.color.accent_wash = theme.color.accent.with_alpha(0.16);

        let state = BoardState::new(SessionData::default());
        let interaction = Interaction::default();

        let full = build_toolbar(
            &mut ui.text,
            ToolbarParams {
                theme: &theme,
                state: &state,
                interaction: &interaction,
                scale: 1.0,
                pinned: false,
                multi_monitor: true,
                glass_available: false,
                convert_open: false,
                notice: None,
            },
        );
        assert!(full.size.0 > 700 && full.size.1 >= 100);
        assert!(full.list.hits.iter().any(|h| h.id == HIT_TOOL_BASE));
        assert!(full.list.hits.iter().any(|h| h.id == HIT_PIN));
        assert!(full.list.hits.iter().any(|h| h.id == HIT_MONITOR));
        assert!(full.list.hits.iter().any(|h| h.id == HIT_SHARE));
        assert!(full.list.hits.iter().any(|h| h.id == HIT_CONVERT));
        let img = glaze_ui::render(&mut ui, &full.list, full.size.0, full.size.1).unwrap();
        assert!(img.pixels.iter().any(|&b| b > 0));

        // Verify Convert shape strip renders all 5 target shapes when a shape is selected.
        let mut selected_state = BoardState::new(SessionData::default());
        let rect_id = selected_state
            .add_item(
                PALETTE[0].rgb,
                4.5,
                false,
                crate::model::ItemKind::Rect {
                    from: [20.0, 20.0],
                    to: [120.0, 90.0],
                },
            )
            .unwrap();
        selected_state.selected = Some(rect_id);
        let convert_frame = build_toolbar(
            &mut ui.text,
            ToolbarParams {
                theme: &theme,
                state: &selected_state,
                interaction: &interaction,
                scale: 1.0,
                pinned: false,
                multi_monitor: true,
                glass_available: false,
                convert_open: true,
                notice: None,
            },
        );
        for i in 0..ShapeKind::ALL.len() as u32 {
            assert!(
                convert_frame
                    .list
                    .hits
                    .iter()
                    .any(|h| h.id == HIT_CONVERT_SHAPE_BASE + i)
            );
        }

        let pinned = build_toolbar(
            &mut ui.text,
            ToolbarParams {
                theme: &theme,
                state: &state,
                interaction: &interaction,
                scale: 1.0,
                pinned: true,
                multi_monitor: true,
                glass_available: false,
                convert_open: false,
                notice: None,
            },
        );
        assert!(pinned.size.0 < 400 && pinned.size.1 < 64);
        assert!(pinned.list.hits.iter().any(|h| h.id == HIT_PIN));
        assert!(pinned.list.hits.iter().any(|h| h.id == HIT_SHARE));
        assert!(pinned.list.hits.iter().any(|h| h.id == HIT_CLOSE));

        if let Ok(dir) = std::env::var("GLAZE_BOARD_PREVIEW_DIR") {
            let dir = std::path::PathBuf::from(dir);
            let _ = std::fs::create_dir_all(&dir);
            glaze_ui::golden::write(&img, &dir.join("toolbar-oneui-mono.png")).unwrap();
            let convert_img = glaze_ui::render(
                &mut ui,
                &convert_frame.list,
                convert_frame.size.0,
                convert_frame.size.1,
            )
            .unwrap();
            glaze_ui::golden::write(&convert_img, &dir.join("toolbar-convert-oneui.png")).unwrap();
            let pinned_img =
                glaze_ui::render(&mut ui, &pinned.list, pinned.size.0, pinned.size.1).unwrap();
            glaze_ui::golden::write(&pinned_img, &dir.join("toolbar-pinned-oneui.png")).unwrap();

            // Also render Liquid Dark (blue accent) and Fluent Dark to verify style parity.
            for (name, style) in [
                ("toolbar-liquid-dark.png", glaze_ui::Style::Liquid),
                ("toolbar-fluent-dark.png", glaze_ui::Style::Fluent),
            ] {
                let t = Theme::new(style, glaze_ui::Scheme::Dark, glaze_ui::theme::SYSTEM_BLUE);
                let frame = build_toolbar(
                    &mut ui.text,
                    ToolbarParams {
                        theme: &t,
                        state: &selected_state,
                        interaction: &interaction,
                        scale: 1.0,
                        pinned: false,
                        multi_monitor: true,
                        glass_available: false,
                        convert_open: false,
                        notice: None,
                    },
                );
                let shot =
                    glaze_ui::render(&mut ui, &frame.list, frame.size.0, frame.size.1).unwrap();
                glaze_ui::golden::write(&shot, &dir.join(name)).unwrap();
            }
        }
    }
}
