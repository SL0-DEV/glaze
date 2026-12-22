//! Core data model for Transparency Board: vector strokes, shapes, text annotations,
//! multi-board session state, hit-testing, simplification, and bounded per-board undo/redo.
//!
//! All coordinates live in board-local logical DIPs (physical monitor pixels divided by DPI
//! scale) so boards stay proportional if moved across monitors with different DPI scaling.

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};

/// Maximum boards kept in one boot session so disk snapshots and toolbar tabs stay compact.
pub const MAX_BOARDS: usize = 12;
/// Maximum vector items per board to bound memory and paint cost.
pub const MAX_ITEMS_PER_BOARD: usize = 4_000;
/// Maximum points kept in a single freehand stroke before downsampling.
pub const MAX_STROKE_POINTS: usize = 4_096;
/// Maximum undo snapshots per board (kept in memory only while the board is open).
pub const MAX_UNDO: usize = 80;
/// Current schema version for serialized session snapshots.
pub const SESSION_VERSION: u32 = 1;

/// High-contrast diagramming color swatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swatch {
    pub name: &'static str,
    pub rgb: [u8; 3],
}

/// Curated palette legible over both dark and light applications.
pub const PALETTE: [Swatch; 8] = [
    Swatch { name: "Coral Red", rgb: [0xFF, 0x45, 0x3A] },
    Swatch { name: "Amber", rgb: [0xFF, 0x9F, 0x0A] },
    Swatch { name: "Sun Yellow", rgb: [0xFF, 0xD6, 0x0A] },
    Swatch { name: "Mint Green", rgb: [0x30, 0xD1, 0x58] },
    Swatch { name: "Sky Cyan", rgb: [0x32, 0xD7, 0xFF] },
    Swatch { name: "Electric Blue", rgb: [0x0A, 0x84, 0xFF] },
    Swatch { name: "Crisp White", rgb: [0xFF, 0xFF, 0xFF] },
    Swatch { name: "Ink Black", rgb: [0x14, 0x17, 0x1F] },
];

/// Stroke width presets in logical DIPs.
pub const WIDTHS: [f32; 4] = [2.5, 4.5, 8.0, 14.0];

/// Highlighter thickness multiplier relative to the active stroke width.
pub const HIGHLIGHTER_SCALE: f32 = 3.2;

/// Active drawing / editing tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tool {
    Select,
    #[default]
    Pen,
    Highlighter,
    Line,
    Arrow,
    Rect,
    Ellipse,
    Diamond,
    Text,
    Eraser,
}

impl Tool {
    pub const ALL: [Self; 10] = [
        Self::Select,
        Self::Pen,
        Self::Highlighter,
        Self::Line,
        Self::Arrow,
        Self::Rect,
        Self::Ellipse,
        Self::Diamond,
        Self::Text,
        Self::Eraser,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Select => "Select (V)",
            Self::Pen => "Pen (P)",
            Self::Highlighter => "Highlighter (H)",
            Self::Line => "Line (L)",
            Self::Arrow => "Arrow (A)",
            Self::Rect => "Rectangle (R)",
            Self::Ellipse => "Ellipse (O)",
            Self::Diamond => "Diamond (D)",
            Self::Text => "Text (T)",
            Self::Eraser => "Eraser (E)",
        }
    }

    pub fn supports_fill(self) -> bool {
        matches!(self, Self::Rect | Self::Ellipse | Self::Diamond)
    }

    pub fn is_shape(self) -> bool {
        matches!(
            self,
            Self::Line | Self::Arrow | Self::Rect | Self::Ellipse | Self::Diamond
        )
    }
}

/// Convertible 2-point geometric shape kinds on a board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    Rect,
    Ellipse,
    Diamond,
    Arrow,
    Line,
}

impl ShapeKind {
    pub const ALL: [Self; 5] = [
        Self::Rect,
        Self::Ellipse,
        Self::Diamond,
        Self::Arrow,
        Self::Line,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rect => "Rectangle",
            Self::Ellipse => "Ellipse",
            Self::Diamond => "Diamond",
            Self::Arrow => "Arrow",
            Self::Line => "Line",
        }
    }

    pub fn supports_fill(self) -> bool {
        matches!(self, Self::Rect | Self::Ellipse | Self::Diamond)
    }
}

/// Interactive resize handle on a selected board item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeHandle {
    /// Start endpoint (`from`) of a Line or Arrow.
    Start,
    /// End endpoint (`to`) of a Line or Arrow.
    End,
    NorthWest,
    North,
    NorthEast,
    East,
    SouthEast,
    South,
    SouthWest,
    West,
}

/// Optional contrast backdrop behind the board's vector drawings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackdropMode {
    /// Fully transparent screen overlay: draw directly over whatever app is open.
    #[default]
    Transparent,
    /// Subtle dark tint to improve legibility over dense screens.
    Dim,
    /// High-contrast dark slate diagram board.
    Blackboard,
    /// High-contrast light paper diagram board.
    Whiteboard,
}

impl BackdropMode {
    pub fn next(self) -> Self {
        match self {
            Self::Transparent => Self::Dim,
            Self::Dim => Self::Blackboard,
            Self::Blackboard => Self::Whiteboard,
            Self::Whiteboard => Self::Transparent,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Transparent => "Transparent",
            Self::Dim => "Dimmed",
            Self::Blackboard => "Dark Board",
            Self::Whiteboard => "Whiteboard",
        }
    }
}

/// One vector primitive on a board.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: u64,
    pub color: [u8; 3],
    pub width: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub filled: bool,
    pub kind: ItemKind,
}

/// Geometry of a board item, in board-local logical DIPs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ItemKind {
    Freehand { points: Vec<[f32; 2]> },
    Highlight { points: Vec<[f32; 2]> },
    Line { from: [f32; 2], to: [f32; 2] },
    Arrow { from: [f32; 2], to: [f32; 2] },
    Rect { from: [f32; 2], to: [f32; 2] },
    Ellipse { from: [f32; 2], to: [f32; 2] },
    Diamond { from: [f32; 2], to: [f32; 2] },
    Text { at: [f32; 2], text: String, size: f32 },
}

/// Axis-aligned bounding box in logical DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
}

impl Bounds {
    pub fn width(self) -> f32 {
        (self.max_x - self.min_x).max(0.0)
    }

    pub fn height(self) -> f32 {
        (self.max_y - self.min_y).max(0.0)
    }

    pub fn inflate(self, by: f32) -> Self {
        Self {
            min_x: self.min_x - by,
            min_y: self.min_y - by,
            max_x: self.max_x + by,
            max_y: self.max_y + by,
        }
    }

    pub fn contains(self, p: [f32; 2]) -> bool {
        p[0] >= self.min_x && p[0] <= self.max_x && p[1] >= self.min_y && p[1] <= self.max_y
    }
}

impl Item {
    /// Approximate logical DIP bounding box for selection, hit culling, and cache sizing.
    pub fn bounds(&self) -> Bounds {
        let pad = (self.width * 0.5).max(2.0);
        match &self.kind {
            ItemKind::Freehand { points } => polyline_bounds(points, pad),
            ItemKind::Highlight { points } => {
                polyline_bounds(points, (self.width * HIGHLIGHTER_SCALE * 0.5).max(6.0))
            }
            ItemKind::Line { from, to } => pair_bounds(*from, *to, pad),
            ItemKind::Arrow { from, to } => {
                let head = arrow_head_length(self.width);
                pair_bounds(*from, *to, pad.max(head))
            }
            ItemKind::Rect { from, to }
            | ItemKind::Ellipse { from, to }
            | ItemKind::Diamond { from, to } => pair_bounds(*from, *to, pad),
            ItemKind::Text { at, text, size } => {
                let (w, h) = estimate_text_box(text, *size);
                Bounds {
                    min_x: at[0] - 8.0,
                    min_y: at[1] - 5.0,
                    max_x: at[0] + w + 8.0,
                    max_y: at[1] + h + 5.0,
                }
            }
        }
    }

    /// Moves the item by `(dx, dy)` logical DIPs.
    pub fn translate(&mut self, dx: f32, dy: f32) {
        match &mut self.kind {
            ItemKind::Freehand { points } | ItemKind::Highlight { points } => {
                for p in points {
                    p[0] += dx;
                    p[1] += dy;
                }
            }
            ItemKind::Line { from, to }
            | ItemKind::Arrow { from, to }
            | ItemKind::Rect { from, to }
            | ItemKind::Ellipse { from, to }
            | ItemKind::Diamond { from, to } => {
                from[0] += dx;
                from[1] += dy;
                to[0] += dx;
                to[1] += dy;
            }
            ItemKind::Text { at, .. } => {
                at[0] += dx;
                at[1] += dy;
            }
        }
    }

    /// Whether logical point `p` touches this item within `tolerance` DIPs.
    pub fn hit_test(&self, p: [f32; 2], tolerance: f32) -> bool {
        let tol = tolerance.max(4.0);
        if !self.bounds().inflate(tol).contains(p) {
            return false;
        }
        match &self.kind {
            ItemKind::Freehand { points } => {
                hit_polyline(points, p, (self.width * 0.5).max(2.0) + tol)
            }
            ItemKind::Highlight { points } => {
                hit_polyline(points, p, (self.width * HIGHLIGHTER_SCALE * 0.5) + tol)
            }
            ItemKind::Line { from, to } => {
                point_segment_distance(p, *from, *to) <= (self.width * 0.5) + tol
            }
            ItemKind::Arrow { from, to } => {
                let threshold = (self.width * 0.5) + tol;
                if point_segment_distance(p, *from, *to) <= threshold {
                    return true;
                }
                let (w1, w2) = arrow_wings(*from, *to, self.width);
                point_segment_distance(p, *to, w1) <= threshold
                    || point_segment_distance(p, *to, w2) <= threshold
            }
            ItemKind::Rect { from, to } => {
                let (l, t, r, b) = norm_rect(*from, *to);
                let inner = Bounds { min_x: l, min_y: t, max_x: r, max_y: b };
                if self.filled && inner.contains(p) {
                    return true;
                }
                let th = (self.width * 0.5) + tol;
                point_segment_distance(p, [l, t], [r, t]) <= th
                    || point_segment_distance(p, [r, t], [r, b]) <= th
                    || point_segment_distance(p, [r, b], [l, b]) <= th
                    || point_segment_distance(p, [l, b], [l, t]) <= th
            }
            ItemKind::Ellipse { from, to } => {
                let (l, t, r, b) = norm_rect(*from, *to);
                let rx = ((r - l) * 0.5).max(1.0);
                let ry = ((b - t) * 0.5).max(1.0);
                let cx = (l + r) * 0.5;
                let cy = (t + b) * 0.5;
                let dx = p[0] - cx;
                let dy = p[1] - cy;
                let norm = ((dx / rx).powi(2) + (dy / ry).powi(2)).sqrt();
                if self.filled && norm <= 1.0 {
                    return true;
                }
                let margin = (self.width * 0.5) + tol;
                let outer = ((dx / (rx + margin)).powi(2) + (dy / (ry + margin)).powi(2)).sqrt();
                let irx = (rx - margin).max(0.0);
                let iry = (ry - margin).max(0.0);
                let inside_hole = irx > 0.0
                    && iry > 0.0
                    && ((dx / irx).powi(2) + (dy / iry).powi(2)) < 1.0;
                outer <= 1.0 && !inside_hole
            }
            ItemKind::Diamond { from, to } => {
                let (l, t, r, b) = norm_rect(*from, *to);
                let cx = (l + r) * 0.5;
                let cy = (t + b) * 0.5;
                let rx = ((r - l) * 0.5).max(1.0);
                let ry = ((b - t) * 0.5).max(1.0);
                if self.filled && ((p[0] - cx).abs() / rx + (p[1] - cy).abs() / ry) <= 1.0 {
                    return true;
                }
                let th = (self.width * 0.5) + tol;
                let pts = [[cx, t], [r, cy], [cx, b], [l, cy]];
                (0..4).any(|i| point_segment_distance(p, pts[i], pts[(i + 1) % 4]) <= th)
            }
            ItemKind::Text { .. } => self.bounds().inflate(tol * 0.5).contains(p),
        }
    }

    /// Returns the shape kind if this item is a convertible geometric shape.
    pub fn shape_kind(&self) -> Option<ShapeKind> {
        match self.kind {
            ItemKind::Rect { .. } => Some(ShapeKind::Rect),
            ItemKind::Ellipse { .. } => Some(ShapeKind::Ellipse),
            ItemKind::Diamond { .. } => Some(ShapeKind::Diamond),
            ItemKind::Arrow { .. } => Some(ShapeKind::Arrow),
            ItemKind::Line { .. } => Some(ShapeKind::Line),
            ItemKind::Freehand { .. } | ItemKind::Highlight { .. } | ItemKind::Text { .. } => None,
        }
    }

    /// Selection frame bounds in logical DIPs (exact corner bounds for box shapes so resize
    /// handles sit directly on the shape's edges and corners).
    pub fn selection_bounds(&self) -> Bounds {
        match &self.kind {
            ItemKind::Rect { from, to }
            | ItemKind::Ellipse { from, to }
            | ItemKind::Diamond { from, to } => {
                let (l, t, r, b) = norm_rect(*from, *to);
                Bounds {
                    min_x: l,
                    min_y: t,
                    max_x: r,
                    max_y: b,
                }
            }
            ItemKind::Freehand { points } => polyline_bounds(points, (self.width * 0.5).max(4.0)),
            ItemKind::Highlight { points } => {
                polyline_bounds(points, (self.width * HIGHLIGHTER_SCALE * 0.5).max(6.0))
            }
            ItemKind::Line { from, to } | ItemKind::Arrow { from, to } => {
                pair_bounds(*from, *to, (self.width * 0.5).max(4.0))
            }
            ItemKind::Text { .. } => self.bounds(),
        }
    }

    /// Interactive resize handles in logical DIPs (ordered with corners/endpoints first so
    /// corner grabs take priority over midpoint handles on small shapes).
    pub fn resize_handles(&self) -> Vec<(ResizeHandle, [f32; 2])> {
        match &self.kind {
            ItemKind::Line { from, to } | ItemKind::Arrow { from, to } => {
                vec![(ResizeHandle::Start, *from), (ResizeHandle::End, *to)]
            }
            ItemKind::Text { .. } => {
                let b = self.selection_bounds();
                vec![
                    (ResizeHandle::NorthWest, [b.min_x, b.min_y]),
                    (ResizeHandle::NorthEast, [b.max_x, b.min_y]),
                    (ResizeHandle::SouthEast, [b.max_x, b.max_y]),
                    (ResizeHandle::SouthWest, [b.min_x, b.max_y]),
                ]
            }
            ItemKind::Rect { .. }
            | ItemKind::Ellipse { .. }
            | ItemKind::Diamond { .. }
            | ItemKind::Freehand { .. }
            | ItemKind::Highlight { .. } => {
                let b = self.selection_bounds();
                let cx = (b.min_x + b.max_x) * 0.5;
                let cy = (b.min_y + b.max_y) * 0.5;
                let mut handles = vec![
                    (ResizeHandle::NorthWest, [b.min_x, b.min_y]),
                    (ResizeHandle::NorthEast, [b.max_x, b.min_y]),
                    (ResizeHandle::SouthEast, [b.max_x, b.max_y]),
                    (ResizeHandle::SouthWest, [b.min_x, b.max_y]),
                ];
                if b.width() >= 30.0 {
                    handles.push((ResizeHandle::North, [cx, b.min_y]));
                    handles.push((ResizeHandle::South, [cx, b.max_y]));
                }
                if b.height() >= 30.0 {
                    handles.push((ResizeHandle::East, [b.max_x, cy]));
                    handles.push((ResizeHandle::West, [b.min_x, cy]));
                }
                handles
            }
        }
    }

    /// Returns the resize handle under logical point `p` within `radius` DIPs, if any.
    pub fn hit_resize_handle(&self, p: [f32; 2], radius: f32) -> Option<ResizeHandle> {
        let mut best: Option<(ResizeHandle, f32)> = None;
        for (handle, pos) in self.resize_handles() {
            let d = (p[0] - pos[0]).hypot(p[1] - pos[1]);
            if d <= radius && best.is_none_or(|(_, prev)| d < prev) {
                best = Some((handle, d));
            }
        }
        best.map(|(h, _)| h)
    }

    /// Produces a resized copy of `original` (captured at drag start with `orig_bounds`) when
    /// `handle` is dragged to `pointer`. Holding Shift (`keep_aspect`) snaps Line/Arrow angles
    /// to 45° and preserves aspect ratio for corners.
    pub fn resized_from(
        original: &Self,
        orig_bounds: Bounds,
        handle: ResizeHandle,
        pointer: [f32; 2],
        keep_aspect: bool,
    ) -> Self {
        let mut next = original.clone();
        match &mut next.kind {
            ItemKind::Line { from, to } | ItemKind::Arrow { from, to } => match handle {
                ResizeHandle::Start => {
                    let target = if keep_aspect {
                        constrain_angle(*to, pointer)
                    } else {
                        pointer
                    };
                    if (target[0] - to[0]).hypot(target[1] - to[1]) >= 4.0 {
                        *from = target;
                    }
                }
                ResizeHandle::End => {
                    let target = if keep_aspect {
                        constrain_angle(*from, pointer)
                    } else {
                        pointer
                    };
                    if (target[0] - from[0]).hypot(target[1] - from[1]) >= 4.0 {
                        *to = target;
                    }
                }
                _ => {}
            },
            ItemKind::Rect { from, to }
            | ItemKind::Ellipse { from, to }
            | ItemKind::Diamond { from, to } => {
                let nb = resize_box(orig_bounds, handle, pointer, keep_aspect, 10.0, true);
                *from = [nb.min_x, nb.min_y];
                *to = [nb.max_x, nb.max_y];
            }
            ItemKind::Freehand { points } | ItemKind::Highlight { points } => {
                let nb = resize_box(orig_bounds, handle, pointer, keep_aspect, 12.0, false);
                let orig_w = orig_bounds.width();
                let orig_h = orig_bounds.height();
                let next_w = nb.width();
                let next_h = nb.height();
                for p in points {
                    let u = if orig_w > 0.5 {
                        (p[0] - orig_bounds.min_x) / orig_w
                    } else {
                        0.5
                    };
                    let v = if orig_h > 0.5 {
                        (p[1] - orig_bounds.min_y) / orig_h
                    } else {
                        0.5
                    };
                    p[0] = nb.min_x + u * next_w;
                    p[1] = nb.min_y + v * next_h;
                }
            }
            ItemKind::Text { at, size, .. } => {
                let orig_size = *size;
                let orig_w = orig_bounds.width().max(1.0);
                let orig_h = orig_bounds.height().max(1.0);
                let anchor = match handle {
                    ResizeHandle::NorthWest => [orig_bounds.max_x, orig_bounds.max_y],
                    ResizeHandle::NorthEast => [orig_bounds.min_x, orig_bounds.max_y],
                    ResizeHandle::SouthWest => [orig_bounds.max_x, orig_bounds.min_y],
                    _ => [orig_bounds.min_x, orig_bounds.min_y],
                };
                let sx = (pointer[0] - anchor[0]).abs() / orig_w;
                let sy = (pointer[1] - anchor[1]).abs() / orig_h;
                let factor = sx.max(sy);
                let new_size = (orig_size * factor).clamp(10.0, 96.0);
                let ratio = new_size / orig_size.max(1.0);
                *size = new_size;
                let new_w = orig_w * ratio;
                let new_h = orig_h * ratio;
                let new_min_x = match handle {
                    ResizeHandle::NorthWest | ResizeHandle::SouthWest => anchor[0] - new_w,
                    _ => anchor[0],
                };
                let new_min_y = match handle {
                    ResizeHandle::NorthWest | ResizeHandle::NorthEast => anchor[1] - new_h,
                    _ => anchor[1],
                };
                *at = [new_min_x + 8.0, new_min_y + 5.0];
            }
        }
        next
    }

    /// Converts this item to `target` if it is a convertible geometric shape and differs from
    /// `target`. Preserves color, stroke width, bounds, and fill (for fillable targets).
    pub fn convert_shape(&mut self, target: ShapeKind) -> bool {
        let Some(current) = self.shape_kind() else {
            return false;
        };
        if current == target {
            return false;
        }
        let (raw_from, raw_to) = match self.kind {
            ItemKind::Line { from, to }
            | ItemKind::Arrow { from, to }
            | ItemKind::Rect { from, to }
            | ItemKind::Ellipse { from, to }
            | ItemKind::Diamond { from, to } => (from, to),
            _ => return false,
        };
        let (from, to) = if target.supports_fill() {
            let (mut l, mut t, mut r, mut b) = norm_rect(raw_from, raw_to);
            // If converting a flat horizontal/vertical line or arrow into a 2D shape, expand the
            // collapsed axis so the new box/ellipse/diamond is immediately visible and resizable.
            const MIN_BOX: f32 = 48.0;
            if (r - l) < MIN_BOX {
                let cx = (l + r) * 0.5;
                l = cx - MIN_BOX * 0.5;
                r = cx + MIN_BOX * 0.5;
            }
            if (b - t) < MIN_BOX {
                let cy = (t + b) * 0.5;
                t = cy - MIN_BOX * 0.5;
                b = cy + MIN_BOX * 0.5;
            }
            ([l, t], [r, b])
        } else {
            (raw_from, raw_to)
        };
        self.kind = match target {
            ShapeKind::Rect => ItemKind::Rect { from, to },
            ShapeKind::Ellipse => ItemKind::Ellipse { from, to },
            ShapeKind::Diamond => ItemKind::Diamond { from, to },
            ShapeKind::Arrow => ItemKind::Arrow { from, to },
            ShapeKind::Line => ItemKind::Line { from, to },
        };
        if !target.supports_fill() {
            self.filled = false;
        }
        true
    }

    /// Drops invalid non-finite coordinates and normalizes width/text sizes.
    fn sanitize(&mut self) -> bool {
        if !self.width.is_finite() {
            self.width = WIDTHS[1];
        }
        self.width = self.width.clamp(1.0, 48.0);
        match &mut self.kind {
            ItemKind::Freehand { points } | ItemKind::Highlight { points } => {
                points.retain(|p| p[0].is_finite() && p[1].is_finite());
                if points.len() > MAX_STROKE_POINTS {
                    points.truncate(MAX_STROKE_POINTS);
                }
                !points.is_empty()
            }
            ItemKind::Line { from, to }
            | ItemKind::Arrow { from, to }
            | ItemKind::Rect { from, to }
            | ItemKind::Ellipse { from, to }
            | ItemKind::Diamond { from, to } => {
                from[0].is_finite() && from[1].is_finite() && to[0].is_finite() && to[1].is_finite()
            }
            ItemKind::Text { at, text, size } => {
                if !at[0].is_finite() || !at[1].is_finite() {
                    return false;
                }
                if !size.is_finite() {
                    *size = 18.0;
                }
                *size = size.clamp(10.0, 72.0);
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return false;
                }
                if text.len() > 2048 {
                    let cut = text
                        .char_indices()
                        .take_while(|(i, _)| *i <= 2048)
                        .last()
                        .map_or(0, |(i, _)| i);
                    text.truncate(cut);
                }
                true
            }
        }
    }
}

/// One named drawing board in the session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Board {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub backdrop: BackdropMode,
    #[serde(default)]
    pub items: Vec<Item>,
}

impl Board {
    pub fn new(id: u64, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            backdrop: BackdropMode::Transparent,
            items: Vec::new(),
        }
    }
}

/// Persistent boot-session snapshot serialized as compact JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionData {
    pub version: u32,
    pub active_board: usize,
    pub next_board_id: u64,
    pub next_item_id: u64,
    pub tool: Tool,
    pub color_index: usize,
    pub width_index: usize,
    pub filled: bool,
    pub boards: Vec<Board>,
}

impl Default for SessionData {
    fn default() -> Self {
        Self {
            version: SESSION_VERSION,
            active_board: 0,
            next_board_id: 2,
            next_item_id: 1,
            tool: Tool::Pen,
            color_index: 0,
            width_index: 1,
            filled: false,
            boards: vec![Board::new(1, "Board 1")],
        }
    }
}

impl SessionData {
    /// True when the user has not drawn anything or created extra boards/backdrops yet.
    pub fn is_pristine(&self) -> bool {
        self.boards.len() == 1
            && self.boards[0].items.is_empty()
            && self.boards[0].backdrop == BackdropMode::Transparent
    }

    /// Validates deserialized data, clamping indices and dropping malformed entries.
    pub fn sanitize(&mut self) {
        self.version = SESSION_VERSION;
        if self.boards.is_empty() {
            self.boards.push(Board::new(1, "Board 1"));
        }
        if self.boards.len() > MAX_BOARDS {
            self.boards.truncate(MAX_BOARDS);
        }
        let mut max_board_id = 0u64;
        let mut max_item_id = 0u64;
        for (idx, board) in self.boards.iter_mut().enumerate() {
            if board.id == 0 {
                board.id = (idx + 1) as u64;
            }
            max_board_id = max_board_id.max(board.id);
            if board.name.trim().is_empty() {
                board.name = format!("Board {}", idx + 1);
            }
            board.items.retain_mut(Item::sanitize);
            if board.items.len() > MAX_ITEMS_PER_BOARD {
                let start = board.items.len() - MAX_ITEMS_PER_BOARD;
                board.items.drain(..start);
            }
            for item in &mut board.items {
                if item.id == 0 {
                    max_item_id += 1;
                    item.id = max_item_id;
                } else {
                    max_item_id = max_item_id.max(item.id);
                }
            }
        }
        self.next_board_id = self.next_board_id.max(max_board_id + 1);
        self.next_item_id = self.next_item_id.max(max_item_id + 1);
        self.active_board = self.active_board.min(self.boards.len() - 1);
        self.color_index = self.color_index.min(PALETTE.len() - 1);
        self.width_index = self.width_index.min(WIDTHS.len() - 1);
    }
}

/// Live in-memory editor state wrapping [`SessionData`] plus per-board bounded undo/redo stacks.
pub struct BoardState {
    pub data: SessionData,
    undo: HashMap<u64, VecDeque<Vec<Item>>>,
    redo: HashMap<u64, Vec<Vec<Item>>>,
    pub selected: Option<u64>,
    pub dirty: bool,
    /// Generation bumped on any visible change to the active board's items/backdrop.
    pub revision: u64,
}

impl BoardState {
    pub fn new(mut data: SessionData) -> Self {
        data.sanitize();
        Self {
            data,
            undo: HashMap::new(),
            redo: HashMap::new(),
            selected: None,
            dirty: false,
            revision: 1,
        }
    }

    pub fn active(&self) -> &Board {
        &self.data.boards[self.data.active_board]
    }

    pub fn active_mut(&mut self) -> &mut Board {
        &mut self.data.boards[self.data.active_board]
    }

    pub fn active_color(&self) -> [u8; 3] {
        PALETTE[self.data.color_index].rgb
    }

    pub fn active_width(&self) -> f32 {
        WIDTHS[self.data.width_index]
    }

    pub fn can_undo(&self) -> bool {
        let id = self.active().id;
        self.undo.get(&id).is_some_and(|s| !s.is_empty())
    }

    pub fn can_redo(&self) -> bool {
        let id = self.active().id;
        self.redo.get(&id).is_some_and(|s| !s.is_empty())
    }

    pub fn push_undo_snapshot(&mut self) {
        let id = self.active().id;
        let snapshot = self.active().items.clone();
        let stack = self.undo.entry(id).or_default();
        if stack.len() >= MAX_UNDO {
            stack.pop_front();
        }
        stack.push_back(snapshot);
        self.redo.entry(id).or_default().clear();
    }

    fn alloc_item_id(&mut self) -> u64 {
        let id = self.data.next_item_id;
        self.data.next_item_id += 1;
        id
    }

    /// Appends a new item to the active board (recording an undo snapshot first).
    pub fn add_item(&mut self, color: [u8; 3], width: f32, filled: bool, kind: ItemKind) -> Option<u64> {
        let mut item = Item {
            id: self.alloc_item_id(),
            color,
            width,
            filled,
            kind,
        };
        if !item.sanitize() {
            return None;
        }
        self.push_undo_snapshot();
        let id = item.id;
        let items = &mut self.active_mut().items;
        if items.len() >= MAX_ITEMS_PER_BOARD {
            items.remove(0);
        }
        items.push(item);
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        Some(id)
    }

    /// Updates the text content of an existing text item (undoable).
    pub fn update_text_item(&mut self, item_id: u64, new_text: String) -> bool {
        let trimmed = new_text.trim().to_owned();
        if trimmed.is_empty() {
            return self.delete_item(item_id);
        }
        let exists = self.active().items.iter().any(|it| {
            it.id == item_id && matches!(&it.kind, ItemKind::Text { text, .. } if text != &trimmed)
        });
        if !exists {
            return false;
        }
        self.push_undo_snapshot();
        if let Some(item) = self.active_mut().items.iter_mut().find(|it| it.id == item_id)
            && let ItemKind::Text { text, .. } = &mut item.kind
        {
            *text = trimmed;
            self.dirty = true;
            self.revision = self.revision.wrapping_add(1);
            return true;
        }
        false
    }

    /// Deletes a specific item by id (undoable).
    pub fn delete_item(&mut self, item_id: u64) -> bool {
        let Some(pos) = self.active().items.iter().position(|it| it.id == item_id) else {
            return false;
        };
        self.push_undo_snapshot();
        self.active_mut().items.remove(pos);
        if self.selected == Some(item_id) {
            self.selected = None;
        }
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        true
    }

    /// Translates `item_id` in place without pushing an undo snapshot (call `push_undo_snapshot`
    /// once when a drag begins).
    pub fn translate_item_live(&mut self, item_id: u64, dx: f32, dy: f32) -> bool {
        if let Some(item) = self.active_mut().items.iter_mut().find(|it| it.id == item_id) {
            item.translate(dx, dy);
            self.dirty = true;
            self.revision = self.revision.wrapping_add(1);
            true
        } else {
            false
        }
    }

    /// Returns the currently selected item on the active board, if any.
    pub fn selected_item(&self) -> Option<&Item> {
        let id = self.selected?;
        self.active().items.iter().find(|it| it.id == id)
    }

    /// Returns the [`ShapeKind`] of the selected item when it can be converted to another shape.
    pub fn selected_shape_kind(&self) -> Option<ShapeKind> {
        self.selected_item().and_then(Item::shape_kind)
    }

    /// Replaces an item in place during an interactive resize drag without pushing an undo
    /// snapshot (caller pushes one snapshot on drag start).
    pub fn replace_item_live(&mut self, updated: Item) -> bool {
        if let Some(slot) = self
            .active_mut()
            .items
            .iter_mut()
            .find(|it| it.id == updated.id)
        {
            *slot = updated;
            self.dirty = true;
            self.revision = self.revision.wrapping_add(1);
            true
        } else {
            false
        }
    }

    /// Converts the currently selected shape to `target` (undoable, keeps selection active).
    pub fn convert_selected_shape(&mut self, target: ShapeKind) -> bool {
        let Some(sel_id) = self.selected else {
            return false;
        };
        let can_convert = self
            .selected_shape_kind()
            .is_some_and(|current| current != target);
        if !can_convert {
            return false;
        }
        self.push_undo_snapshot();
        if let Some(item) = self.active_mut().items.iter_mut().find(|it| it.id == sel_id)
            && item.convert_shape(target)
        {
            self.dirty = true;
            self.revision = self.revision.wrapping_add(1);
            return true;
        }
        false
    }

    /// Updates color or stroke width of the currently selected item (undoable).
    pub fn restyle_selected(&mut self, color: Option<[u8; 3]>, width: Option<f32>, filled: Option<bool>) -> bool {
        let Some(sel_id) = self.selected else {
            return false;
        };
        let Some(item) = self.active().items.iter().find(|it| it.id == sel_id) else {
            return false;
        };
        let changed = color.is_some_and(|c| c != item.color)
            || width.is_some_and(|w| (w - item.width).abs() > 0.01)
            || filled.is_some_and(|f| f != item.filled);
        if !changed {
            return false;
        }
        self.push_undo_snapshot();
        if let Some(item) = self.active_mut().items.iter_mut().find(|it| it.id == sel_id) {
            if let Some(c) = color {
                item.color = c;
            }
            if let Some(w) = width {
                item.width = w;
            }
            if let Some(f) = filled {
                item.filled = f;
            }
            self.dirty = true;
            self.revision = self.revision.wrapping_add(1);
            return true;
        }
        false
    }

    /// Finds the topmost item under logical point `p`.
    pub fn hit_topmost(&self, p: [f32; 2], tolerance: f32) -> Option<u64> {
        self.active()
            .items
            .iter()
            .rev()
            .find(|item| item.hit_test(p, tolerance))
            .map(|item| item.id)
    }

    /// Erases any items touched by `p`; returns how many were erased. Caller controls undo
    /// grouping via `snapshot_taken` so one eraser sweep creates one undo step.
    pub fn erase_at(&mut self, p: [f32; 2], radius: f32, snapshot_taken: &mut bool) -> usize {
        let any = self.active().items.iter().any(|it| it.hit_test(p, radius));
        if !any {
            return 0;
        }
        if !*snapshot_taken {
            self.push_undo_snapshot();
            *snapshot_taken = true;
        }
        let before = self.active().items.len();
        self.active_mut().items.retain(|it| !it.hit_test(p, radius));
        let removed = before - self.active().items.len();
        if removed > 0 {
            if let Some(sel) = self.selected
                && !self.active().items.iter().any(|it| it.id == sel)
            {
                self.selected = None;
            }
            self.dirty = true;
            self.revision = self.revision.wrapping_add(1);
        }
        removed
    }

    /// Clears all items on the active board (undoable).
    pub fn clear_active(&mut self) -> bool {
        if self.active().items.is_empty() {
            return false;
        }
        self.push_undo_snapshot();
        self.active_mut().items.clear();
        self.selected = None;
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn undo(&mut self) -> bool {
        let id = self.active().id;
        let Some(previous) = self.undo.get_mut(&id).and_then(VecDeque::pop_back) else {
            return false;
        };
        let current = std::mem::replace(&mut self.active_mut().items, previous);
        self.redo.entry(id).or_default().push(current);
        self.selected = None;
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn redo(&mut self) -> bool {
        let id = self.active().id;
        let Some(next) = self.redo.get_mut(&id).and_then(Vec::pop) else {
            return false;
        };
        let current = std::mem::replace(&mut self.active_mut().items, next);
        let stack = self.undo.entry(id).or_default();
        if stack.len() >= MAX_UNDO {
            stack.pop_front();
        }
        stack.push_back(current);
        self.selected = None;
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        true
    }

    /// Creates and switches to a new empty board (up to [`MAX_BOARDS`]).
    pub fn new_board(&mut self) -> bool {
        if self.data.boards.len() >= MAX_BOARDS {
            return false;
        }
        let id = self.data.next_board_id;
        self.data.next_board_id += 1;
        let name = format!("Board {id}");
        self.data.boards.push(Board::new(id, name));
        self.data.active_board = self.data.boards.len() - 1;
        self.selected = None;
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        true
    }

    /// Switches to board `index` if valid.
    pub fn switch_board(&mut self, index: usize) -> bool {
        if index >= self.data.boards.len() || index == self.data.active_board {
            return false;
        }
        self.data.active_board = index;
        self.selected = None;
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        true
    }

    /// Deletes board `index`. If it's the only board, clears it instead so one board always exists.
    pub fn delete_board(&mut self, index: usize) -> bool {
        if index >= self.data.boards.len() {
            return false;
        }
        if self.data.boards.len() == 1 {
            return self.clear_active();
        }
        let removed = self.data.boards.remove(index);
        self.undo.remove(&removed.id);
        self.redo.remove(&removed.id);
        if self.data.active_board >= self.data.boards.len() {
            self.data.active_board = self.data.boards.len() - 1;
        }
        self.selected = None;
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn cycle_backdrop(&mut self) {
        let next = self.active().backdrop.next();
        self.active_mut().backdrop = next;
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn set_tool(&mut self, tool: Tool) -> bool {
        if self.data.tool == tool {
            return false;
        }
        self.data.tool = tool;
        if tool != Tool::Select {
            self.selected = None;
        }
        self.dirty = true;
        true
    }

    pub fn set_color(&mut self, index: usize) -> bool {
        let index = index.min(PALETTE.len() - 1);
        let mut changed = false;
        if self.data.color_index != index {
            self.data.color_index = index;
            self.dirty = true;
            changed = true;
        }
        let rgb = PALETTE[index].rgb;
        if self.restyle_selected(Some(rgb), None, None) {
            changed = true;
        }
        changed
    }

    pub fn set_width(&mut self, index: usize) -> bool {
        let index = index.min(WIDTHS.len() - 1);
        let mut changed = false;
        if self.data.width_index != index {
            self.data.width_index = index;
            self.dirty = true;
            changed = true;
        }
        let w = WIDTHS[index];
        if self.restyle_selected(None, Some(w), None) {
            changed = true;
        }
        changed
    }

    pub fn step_width(&mut self, delta: i32) -> bool {
        let next = (self.data.width_index as i32 + delta).clamp(0, (WIDTHS.len() - 1) as i32) as usize;
        self.set_width(next)
    }

    pub fn toggle_fill(&mut self) -> bool {
        self.data.filled = !self.data.filled;
        self.dirty = true;
        let filled = self.data.filled;
        let _ = self.restyle_selected(None, None, Some(filled));
        true
    }
}

// --- Pure geometry helpers --------------------------------------------------------------------

/// Computes resized box bounds when dragging `handle` from `orig` to `pointer`.
fn resize_box(
    orig: Bounds,
    handle: ResizeHandle,
    pointer: [f32; 2],
    keep_aspect: bool,
    min_size: f32,
    allow_flip: bool,
) -> Bounds {
    let clamp_edge = |anchor: f32, moved: f32, default_sign: f32| -> (f32, f32) {
        let delta = moved - anchor;
        let final_delta = if allow_flip {
            let sign = if delta.abs() < 1e-3 {
                default_sign
            } else {
                delta.signum()
            };
            sign * delta.abs().max(min_size)
        } else {
            default_sign * (delta * default_sign).max(min_size)
        };
        let other = anchor + final_delta;
        (anchor.min(other), anchor.max(other))
    };

    match handle {
        ResizeHandle::West => {
            let (min_x, max_x) = clamp_edge(orig.max_x, pointer[0], -1.0);
            Bounds { min_x, max_x, ..orig }
        }
        ResizeHandle::East => {
            let (min_x, max_x) = clamp_edge(orig.min_x, pointer[0], 1.0);
            Bounds { min_x, max_x, ..orig }
        }
        ResizeHandle::North => {
            let (min_y, max_y) = clamp_edge(orig.max_y, pointer[1], -1.0);
            Bounds { min_y, max_y, ..orig }
        }
        ResizeHandle::South => {
            let (min_y, max_y) = clamp_edge(orig.min_y, pointer[1], 1.0);
            Bounds { min_y, max_y, ..orig }
        }
        ResizeHandle::NorthWest
        | ResizeHandle::NorthEast
        | ResizeHandle::SouthEast
        | ResizeHandle::SouthWest => {
            let (ax, ay, sx_def, sy_def) = match handle {
                ResizeHandle::NorthWest => (orig.max_x, orig.max_y, -1.0, -1.0),
                ResizeHandle::NorthEast => (orig.min_x, orig.max_y, 1.0, -1.0),
                ResizeHandle::SouthEast => (orig.min_x, orig.min_y, 1.0, 1.0),
                _ => (orig.max_x, orig.min_y, -1.0, 1.0),
            };
            let raw_dx = pointer[0] - ax;
            let raw_dy = pointer[1] - ay;
            let (dx, dy) = if keep_aspect {
                let ow = orig.width().max(1.0);
                let oh = orig.height().max(1.0);
                let sx = if allow_flip {
                    if raw_dx.abs() < 1e-3 { sx_def } else { raw_dx.signum() }
                } else {
                    sx_def
                };
                let sy = if allow_flip {
                    if raw_dy.abs() < 1e-3 { sy_def } else { raw_dy.signum() }
                } else {
                    sy_def
                };
                let min_scale = (min_size / ow).max(min_size / oh);
                let ax_mag = if allow_flip {
                    raw_dx.abs()
                } else {
                    (raw_dx * sx_def).max(0.0)
                };
                let ay_mag = if allow_flip {
                    raw_dy.abs()
                } else {
                    (raw_dy * sy_def).max(0.0)
                };
                let scale = (ax_mag / ow).max(ay_mag / oh).max(min_scale);
                (sx * ow * scale, sy * oh * scale)
            } else {
                let (min_x, max_x) = clamp_edge(ax, pointer[0], sx_def);
                let (min_y, max_y) = clamp_edge(ay, pointer[1], sy_def);
                return Bounds {
                    min_x,
                    min_y,
                    max_x,
                    max_y,
                };
            };
            Bounds {
                min_x: ax.min(ax + dx),
                max_x: ax.max(ax + dx),
                min_y: ay.min(ay + dy),
                max_y: ay.max(ay + dy),
            }
        }
        ResizeHandle::Start | ResizeHandle::End => orig,
    }
}

/// Snaps vector `from -> to` to the nearest 45° increment (used when holding Shift with Line/Arrow).
pub fn constrain_angle(from: [f32; 2], to: [f32; 2]) -> [f32; 2] {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let len = dx.hypot(dy);
    if len < 1e-4 {
        return to;
    }
    let step = std::f32::consts::FRAC_PI_4;
    let angle = (dy.atan2(dx) / step).round() * step;
    [from[0] + len * angle.cos(), from[1] + len * angle.sin()]
}

/// Constrains `to` relative to `from` into a 1:1 square bounding box (Shift + Rect/Ellipse/Diamond).
pub fn constrain_square(from: [f32; 2], to: [f32; 2]) -> [f32; 2] {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let side = dx.abs().max(dy.abs());
    let sx = if dx < 0.0 { -1.0 } else { 1.0 };
    let sy = if dy < 0.0 { -1.0 } else { 1.0 };
    [from[0] + sx * side, from[1] + sy * side]
}

/// Normalized `(left, top, right, bottom)` for any two opposite corners.
pub fn norm_rect(a: [f32; 2], b: [f32; 2]) -> (f32, f32, f32, f32) {
    (a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1]))
}

/// Arrowhead wing length in DIPs scaled cleanly to stroke width.
pub fn arrow_head_length(width: f32) -> f32 {
    (width * 3.8).clamp(13.0, 38.0)
}

/// Computes the two wing endpoints for an arrowhead pointing from `from` to `to`.
pub fn arrow_wings(from: [f32; 2], to: [f32; 2], width: f32) -> ([f32; 2], [f32; 2]) {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let len = dx.hypot(dy);
    if len < 1e-3 {
        return (to, to);
    }
    let head = arrow_head_length(width).min(len * 0.65);
    let base_angle = dy.atan2(dx);
    let spread = 28.0_f32.to_radians();
    let w1 = [
        to[0] - head * (base_angle - spread).cos(),
        to[1] - head * (base_angle - spread).sin(),
    ];
    let w2 = [
        to[0] - head * (base_angle + spread).cos(),
        to[1] - head * (base_angle + spread).sin(),
    ];
    (w1, w2)
}

/// Ramer-Douglas-Peucker polyline simplification to keep freehand strokes lightweight in RAM and JSON.
pub fn simplify_rdp(points: &[[f32; 2]], epsilon: f32) -> Vec<[f32; 2]> {
    if points.len() <= 2 || epsilon <= 0.0 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut stack = vec![(0usize, points.len() - 1)];
    while let Some((start, end)) = stack.pop() {
        if end <= start + 1 {
            continue;
        }
        let a = points[start];
        let b = points[end];
        let mut best_idx = start;
        let mut best_dist = -1.0_f32;
        for (i, &p) in points.iter().enumerate().take(end).skip(start + 1) {
            let d = point_segment_distance(p, a, b);
            if d > best_dist {
                best_dist = d;
                best_idx = i;
            }
        }
        if best_dist > epsilon {
            keep[best_idx] = true;
            stack.push((start, best_idx));
            stack.push((best_idx, end));
        }
    }
    points
        .iter()
        .enumerate()
        .filter_map(|(i, &p)| keep[i].then_some(p))
        .collect()
}

/// Shortest Euclidean distance from point `p` to line segment `a..b`.
pub fn point_segment_distance(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len_sq = abx * abx + aby * aby;
    if len_sq < 1e-8 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len_sq).clamp(0.0, 1.0);
    let proj_x = a[0] + t * abx;
    let proj_y = a[1] + t * aby;
    (p[0] - proj_x).hypot(p[1] - proj_y)
}

fn hit_polyline(points: &[[f32; 2]], p: [f32; 2], threshold: f32) -> bool {
    match points {
        [] => false,
        [only] => (p[0] - only[0]).hypot(p[1] - only[1]) <= threshold,
        many => many
            .windows(2)
            .any(|seg| point_segment_distance(p, seg[0], seg[1]) <= threshold),
    }
}

fn pair_bounds(a: [f32; 2], b: [f32; 2], pad: f32) -> Bounds {
    let (l, t, r, bot) = norm_rect(a, b);
    Bounds {
        min_x: l - pad,
        min_y: t - pad,
        max_x: r + pad,
        max_y: bot + pad,
    }
}

fn polyline_bounds(points: &[[f32; 2]], pad: f32) -> Bounds {
    let Some(&first) = points.first() else {
        return Bounds {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 0.0,
            max_y: 0.0,
        };
    };
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (first[0], first[1], first[0], first[1]);
    for &p in &points[1..] {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    Bounds {
        min_x: min_x - pad,
        min_y: min_y - pad,
        max_x: max_x + pad,
        max_y: max_y + pad,
    }
}

/// Conservative DIP box estimate for a text item (used for bounds and hit-testing without needing
/// DirectWrite layout on every pointer hit).
pub fn estimate_text_box(text: &str, size: f32) -> (f32, f32) {
    let line_height = size * 1.35;
    let mut max_chars = 1usize;
    let mut lines = 0usize;
    for line in text.lines() {
        lines += 1;
        max_chars = max_chars.max(line.chars().count());
    }
    lines = lines.max(1);
    let width = (max_chars as f32 * size * 0.58).max(size * 2.0);
    let height = lines as f32 * line_height;
    (width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rdp_simplification_preserves_shape_while_cutting_collinear_points() {
        let mut pts = Vec::new();
        for i in 0..=100 {
            pts.push([i as f32 * 2.0, 10.0 + (i as f32 * 0.001)]);
        }
        pts.push([200.0, 110.0]);
        let simplified = simplify_rdp(&pts, 0.75);
        assert!(simplified.len() <= 4, "got {} points", simplified.len());
        assert_eq!(simplified.first(), pts.first());
        assert_eq!(simplified.last(), pts.last());
    }

    #[test]
    fn undo_redo_and_multi_board_isolation_work() {
        let mut state = BoardState::new(SessionData::default());
        let id = state
            .add_item(
                PALETTE[0].rgb,
                4.5,
                false,
                ItemKind::Rect {
                    from: [10.0, 10.0],
                    to: [110.0, 90.0],
                },
            )
            .unwrap();
        assert_eq!(state.active().items.len(), 1);
        assert!(state.can_undo());
        assert!(state.undo());
        assert!(state.active().items.is_empty());
        assert!(state.can_redo());
        assert!(state.redo());
        assert_eq!(state.active().items[0].id, id);

        // Creating a second board keeps Board 1 intact and isolates undo history.
        assert!(state.new_board());
        assert_eq!(state.data.boards.len(), 2);
        assert!(state.active().items.is_empty());
        assert!(!state.can_undo());
        state.add_item(
            PALETTE[3].rgb,
            4.5,
            false,
            ItemKind::Arrow {
                from: [0.0, 0.0],
                to: [100.0, 50.0],
            },
        );
        assert!(state.switch_board(0));
        assert_eq!(state.active().items.len(), 1);
        assert!(state.can_undo());
        assert!(state.delete_board(1));
        assert_eq!(state.data.boards.len(), 1);
    }

    #[test]
    fn eraser_groups_one_sweep_into_a_single_undo_step() {
        let mut state = BoardState::new(SessionData::default());
        state.add_item(
            PALETTE[0].rgb,
            4.0,
            false,
            ItemKind::Line {
                from: [0.0, 0.0],
                to: [100.0, 0.0],
            },
        );
        state.add_item(
            PALETTE[1].rgb,
            4.0,
            false,
            ItemKind::Line {
                from: [0.0, 20.0],
                to: [100.0, 20.0],
            },
        );
        let mut snap = false;
        assert_eq!(state.erase_at([50.0, 0.0], 6.0, &mut snap), 1);
        assert_eq!(state.erase_at([50.0, 20.0], 6.0, &mut snap), 1);
        assert!(state.active().items.is_empty());
        assert!(state.undo());
        assert_eq!(state.active().items.len(), 2, "one undo restores both swept items");
    }

    #[test]
    fn shape_hit_testing_and_shift_constraints() {
        let diamond = Item {
            id: 1,
            color: PALETTE[4].rgb,
            width: 4.0,
            filled: false,
            kind: ItemKind::Diamond {
                from: [0.0, 0.0],
                to: [100.0, 100.0],
            },
        };
        assert!(diamond.hit_test([75.0, 25.0], 6.0), "on diamond edge");
        assert!(!diamond.hit_test([50.0, 50.0], 6.0), "hollow diamond center misses");
        let mut filled = diamond.clone();
        filled.filled = true;
        assert!(filled.hit_test([50.0, 50.0], 6.0), "filled diamond center hits");

        let snapped = constrain_angle([0.0, 0.0], [100.0, 12.0]);
        assert!(snapped[1].abs() < 1e-3, "snaps to horizontal");
        let square = constrain_square([10.0, 20.0], [60.0, 45.0]);
        assert_eq!(square, [60.0, 70.0]);
    }

    #[test]
    fn resizing_shapes_lines_strokes_and_text_preserves_anchors_and_undo() {
        let mut state = BoardState::new(SessionData::default());
        let rect_id = state
            .add_item(
                PALETTE[0].rgb,
                4.0,
                true,
                ItemKind::Rect {
                    from: [100.0, 100.0],
                    to: [200.0, 160.0],
                },
            )
            .unwrap();
        let rect = state.active().items[0].clone();
        let orig_b = rect.selection_bounds();
        assert_eq!(
            rect.hit_resize_handle([200.0, 160.0], 10.0),
            Some(ResizeHandle::SouthEast)
        );
        assert_eq!(
            rect.hit_resize_handle([150.0, 100.0], 10.0),
            Some(ResizeHandle::North)
        );

        // Drag SE corner outward freely.
        let grown = Item::resized_from(&rect, orig_b, ResizeHandle::SouthEast, [260.0, 220.0], false);
        assert_eq!(
            grown.kind,
            ItemKind::Rect {
                from: [100.0, 100.0],
                to: [260.0, 220.0]
            }
        );

        // Drag SE corner with Shift keeps 100:60 aspect ratio.
        let locked = Item::resized_from(&rect, orig_b, ResizeHandle::SouthEast, [300.0, 180.0], true);
        if let ItemKind::Rect { from, to } = locked.kind {
            assert_eq!(from, [100.0, 100.0]);
            assert!((to[0] - 300.0).abs() < 0.1);
            assert!((to[1] - 220.0).abs() < 0.1);
        } else {
            panic!("expected Rect");
        }

        // Dragging East handle past West flips cleanly across the anchor.
        let flipped = Item::resized_from(&rect, orig_b, ResizeHandle::East, [40.0, 130.0], false);
        assert_eq!(
            flipped.kind,
            ItemKind::Rect {
                from: [40.0, 100.0],
                to: [100.0, 160.0]
            }
        );

        // Arrow endpoint resize with Shift 45° snap.
        let arrow = Item {
            id: 2,
            color: PALETTE[5].rgb,
            width: 4.0,
            filled: false,
            kind: ItemKind::Arrow {
                from: [10.0, 10.0],
                to: [110.0, 10.0],
            },
        };
        assert_eq!(
            arrow.hit_resize_handle([110.0, 10.0], 10.0),
            Some(ResizeHandle::End)
        );
        let moved_end = Item::resized_from(
            &arrow,
            arrow.selection_bounds(),
            ResizeHandle::End,
            [110.0, 102.0],
            true,
        );
        if let ItemKind::Arrow { from, to } = moved_end.kind {
            assert_eq!(from, [10.0, 10.0]);
            assert!(((to[0] - from[0]) - (to[1] - from[1])).abs() < 0.5);
        } else {
            panic!("expected Arrow");
        }

        // Convert selected Rect -> Diamond -> Arrow -> Ellipse and undo cleanly.
        state.selected = Some(rect_id);
        assert_eq!(state.selected_shape_kind(), Some(ShapeKind::Rect));
        assert!(state.convert_selected_shape(ShapeKind::Diamond));
        assert_eq!(state.selected_shape_kind(), Some(ShapeKind::Diamond));
        assert!(state.selected_item().unwrap().filled);

        assert!(state.convert_selected_shape(ShapeKind::Line));
        assert_eq!(state.selected_shape_kind(), Some(ShapeKind::Line));
        assert!(!state.selected_item().unwrap().filled);

        // Flat horizontal line converted to Ellipse expands to a visible box (>= 48 DIP).
        let flat_id = state
            .add_item(
                PALETTE[3].rgb,
                4.0,
                false,
                ItemKind::Line {
                    from: [50.0, 200.0],
                    to: [250.0, 200.0],
                },
            )
            .unwrap();
        state.selected = Some(flat_id);
        assert!(state.convert_selected_shape(ShapeKind::Ellipse));
        let b = state.selected_item().unwrap().selection_bounds();
        assert!(b.width() >= 199.0 && b.height() >= 47.0);

        // Undo restores back to Line.
        assert!(state.undo());
        assert!(matches!(state.active().items.last().unwrap().kind, ItemKind::Line { .. }));
    }
}
