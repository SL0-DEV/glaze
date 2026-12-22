//! Vector display-list renderer for the Transparency Board full-screen canvas.
//!
//! Performance design:
//! - Committed items cache their generated [`Op`]s keyed by item id, revision and DPI scale so
//!   drawing a new stroke or hovering never recomputes existing geometry or highlighter bitmaps.
//! - Committed items occupy a stable prefix of `DisplayList.ops`, while the live draft stroke
//!   sits at the tail. `stillkit`'s prefix-trimmed damage diffing then redraws ONLY the tiny
//!   dirty bounding box of the newly added segment.
//! - Translucent highlighter strokes are rasterized into sparse half-resolution premultiplied
//!   tile images (`Op::Image`) via segment SDF, producing smooth round caps/joins with uniform
//!   alpha (zero double-blending at bends or self-intersections) and O(stroke length) memory.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use glaze_ui::{
    DisplayList, Image, Op, Point, Rect, Rgba, Text, TextField, TextStyle, Theme, Transform,
};

use crate::model::{
    BackdropMode, Board, HIGHLIGHTER_SCALE, Item, ItemKind, ResizeHandle, arrow_wings,
    estimate_text_box, norm_rect, point_segment_distance,
};

const HIGHLIGHTER_ALPHA: f32 = 0.36;
const SHAPE_FILL_ALPHA: f32 = 0.17;
const ELLIPSE_SEGMENTS: usize = 56;
/// Tile size in half-resolution pixels for sparse highlighter rasterization.
const HL_TILE: i32 = 128;

/// Live preview of an in-progress interaction on the canvas.
pub enum CanvasOverlay<'a> {
    None,
    /// In-progress stroke or shape drag.
    Draft(&'a Item),
    /// Active eraser cursor circle in logical DIPs.
    EraserCursor { at: [f32; 2], radius: f32 },
    /// Hides an existing text item on the canvas while its floating inline editor is open.
    EditingItem(Option<u64>),
}

#[derive(Clone)]
struct CachedOps {
    item: Item,
    scale_bits: u32,
    ops: Vec<Op>,
}

/// Per-item render cache so unchanged committed strokes/shapes cost zero geometry rebuilds.
#[derive(Default)]
pub struct RenderCache {
    items: HashMap<u64, CachedOps>,
}

impl RenderCache {
    pub fn clear(&mut self) {
        self.items.clear();
    }

    fn ops_for(&mut self, text: &mut Text, item: &Item, scale: f32) -> &[Op] {
        let scale_bits = scale.to_bits();
        let needs_build = self
            .items
            .get(&item.id)
            .is_none_or(|c| c.scale_bits != scale_bits || c.item != *item);
        if needs_build {
            let ops = render_item(text, item, scale);
            self.items.insert(
                item.id,
                CachedOps {
                    item: item.clone(),
                    scale_bits,
                    ops,
                },
            );
        }
        &self.items[&item.id].ops
    }

    fn prune(&mut self, board: &Board) {
        if self.items.len() <= board.items.len() + 16 {
            return;
        }
        let live: HashSet<u64> = board.items.iter().map(|it| it.id).collect();
        self.items.retain(|id, _| live.contains(id));
    }
}

/// Parameters for rendering one frame of the full-screen board canvas.
pub struct CanvasParams<'a> {
    pub theme: &'a Theme,
    pub board: &'a Board,
    pub size: (u32, u32),
    pub scale: f32,
    pub pinned: bool,
    pub selected: Option<u64>,
    pub active_handle: Option<ResizeHandle>,
    pub overlay: CanvasOverlay<'a>,
}

/// Builds the full-screen canvas [`DisplayList`] in physical surface pixels.
pub fn build_canvas(
    cache: &mut RenderCache,
    text: &mut Text,
    params: CanvasParams<'_>,
) -> DisplayList {
    let CanvasParams {
        theme,
        board,
        size,
        scale,
        pinned,
        selected,
        active_handle,
        overlay,
    } = params;
    let full = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    let mut ops = Vec::with_capacity(board.items.len() * 4 + 16);

    // 1. Backdrop / hit-capture layer.
    // In normal Draw Mode, even Transparent fills with Rgba::HIT (1/255 alpha) so clicks land
    // on the board and never leak into the app beneath. In Pinned (click-through) mode with
    // Transparent backdrop, omit the fill completely so the overlay is pure unobstructed alpha.
    if let Some(bg) = backdrop_fill(board.backdrop, pinned) {
        ops.push(Op::Fill {
            rect: full,
            radius: 0.0,
            color: bg,
        });
    }

    // 2. Committed board items (cached prefix — unchanged items stay identical across frames).
    let editing_id = match overlay {
        CanvasOverlay::EditingItem(id) => id,
        _ => None,
    };
    for item in &board.items {
        if editing_id == Some(item.id) {
            continue;
        }
        ops.extend_from_slice(cache.ops_for(text, item, scale));
    }
    cache.prune(board);

    // 4. Selection bounding box and interactive resize handles (when an item is selected).
    if !pinned
        && let Some(sel_id) = selected
        && let Some(item) = board.items.iter().find(|it| it.id == sel_id)
    {
        match &item.kind {
            ItemKind::Line { from, to } | ItemKind::Arrow { from, to } => {
                // Soft accent guide along the line/arrow shaft; endpoints carry circular handles.
                ops.push(Op::Line {
                    from: Point::new(from[0] * scale, from[1] * scale),
                    to: Point::new(to[0] * scale, to[1] * scale),
                    width: ((item.width + 6.0) * scale).max(6.0),
                    color: theme.color.accent.with_alpha(0.22),
                });
            }
            _ => {
                let b = item.selection_bounds();
                let r = Rect::new(
                    (b.min_x * scale).round(),
                    (b.min_y * scale).round(),
                    (b.width() * scale).round().max(10.0),
                    (b.height() * scale).round().max(10.0),
                );
                ops.push(Op::Stroke {
                    rect: r,
                    radius: 2.0 * scale,
                    width: (1.5 * scale).max(1.25),
                    color: theme.color.accent.with_alpha(0.88),
                });
            }
        }

        for (handle, pos) in item.resize_handles() {
            let is_hot = active_handle == Some(handle);
            let is_edge = matches!(
                handle,
                ResizeHandle::North | ResizeHandle::South | ResizeHandle::East | ResizeHandle::West
            );
            let base = if is_edge { 8.0 } else { 10.0 };
            let hs = ((if is_hot { base + 2.5 } else { base }) * scale).round().max(7.0);
            let half = hs * 0.5;
            let cx = (pos[0] * scale).round();
            let cy = (pos[1] * scale).round();
            let hr = Rect::new(cx - half, cy - half, hs, hs);
            let fill = if is_hot {
                theme.color.accent
            } else {
                Rgba::rgb8([255, 255, 255], 1.0)
            };
            let stroke = if is_hot {
                theme.color.on_accent
            } else {
                theme.color.accent
            };
            ops.push(Op::Fill {
                rect: hr,
                radius: half,
                color: fill,
            });
            ops.push(Op::Stroke {
                rect: hr,
                radius: half,
                width: (1.75 * scale).max(1.5),
                color: stroke,
            });
        }
    }

    // 5. Tail overlay: active draft stroke/shape or eraser indicator.
    match overlay {
        CanvasOverlay::None | CanvasOverlay::EditingItem(_) => {}
        CanvasOverlay::Draft(item) => {
            ops.extend(render_item(text, item, scale));
        }
        CanvasOverlay::EraserCursor { at, radius } => {
            let center = Point::new(at[0] * scale, at[1] * scale);
            let r = (radius * scale).max(6.0);
            ops.push(Op::Arc {
                center,
                radius: r,
                start: 0.0,
                sweep: std::f32::consts::TAU,
                width: (1.75 * scale).max(1.5),
                color: Rgba::rgb8([255, 90, 90], 0.9),
            });
            ops.push(Op::Arc {
                center,
                radius: (r - 1.5 * scale).max(2.0),
                start: 0.0,
                sweep: std::f32::consts::TAU,
                width: (1.0 * scale).max(1.0),
                color: Rgba::rgb8([255, 255, 255], 0.7),
            });
        }
    }

    DisplayList {
        ops,
        hits: Vec::new(),
        focus: None,
    }
}

/// Logical padding (horizontal, vertical) around the inline text editor field.
pub const TEXT_EDITOR_PAD: (f32, f32) = (12.0, 8.0);

/// Builds the compact floating inline text editor [`DisplayList`] using Glaze's kit surface
/// radius and borderless fill aesthetic.
pub fn build_text_editor(
    theme: &Theme,
    box_size: (f32, f32),
    color: [u8; 3],
    field: &TextField,
    scale: f32,
) -> (DisplayList, (u32, u32), Rect) {
    let pad_x = (TEXT_EDITOR_PAD.0 * scale).round();
    let pad_y = (TEXT_EDITOR_PAD.1 * scale).round();
    let inner_w = (box_size.0 * scale).round().max(120.0);
    let inner_h = (box_size.1 * scale).round().max(24.0);
    let w = (inner_w + pad_x * 2.0).round() as u32;
    let h = (inner_h + pad_y * 2.0).round() as u32;
    let rect = Rect::new(0.0, 0.0, w as f32, h as f32);
    let inner = Rect::new(pad_x, pad_y, inner_w, inner_h);
    let radius = (theme.radius.card * scale).min(h as f32 * 0.5);
    let mut ops = vec![
        Op::Fill {
            rect,
            radius,
            color: text_backing_color(color),
        },
        Op::TextField {
            rect: inner,
            field: field.clone(),
            revision: field.revision(),
        },
    ];
    if let Some(caret) = field.caret() {
        ops.push(Op::Fill {
            rect: caret,
            radius: 0.0,
            color: Rgba::rgb8(color, 1.0),
        });
    }
    (
        DisplayList {
            ops,
            hits: Vec::new(),
            focus: None,
        },
        (w, h),
        inner,
    )
}

fn backdrop_fill(mode: BackdropMode, pinned: bool) -> Option<Rgba> {
    match mode {
        BackdropMode::Transparent => (!pinned).then_some(Rgba::HIT),
        BackdropMode::Dim => Some(Rgba::rgb8([10, 12, 18], 0.36)),
        BackdropMode::Blackboard => Some(Rgba::rgb8([16, 19, 26], 0.92)),
        BackdropMode::Whiteboard => Some(Rgba::rgb8([248, 249, 252], 0.94)),
    }
}

/// Readable pill background contrasting against text ink color `rgb`.
pub fn text_backing_color(rgb: [u8; 3]) -> Rgba {
    let luma = 0.2126 * f32::from(rgb[0]) + 0.7152 * f32::from(rgb[1]) + 0.0722 * f32::from(rgb[2]);
    if luma < 90.0 {
        Rgba::rgb8([255, 255, 255], 0.90)
    } else {
        Rgba::rgb8([14, 17, 24], 0.80)
    }
}

/// Renders one vector item into Direct2D paint operations at `scale` (physical px / DIP).
pub fn render_item(text: &mut Text, item: &Item, scale: f32) -> Vec<Op> {
    let mut ops = Vec::new();
    let color = Rgba::rgb8(item.color, 1.0);
    let width = (item.width * scale).max(1.0);
    let pt = |p: [f32; 2]| Point::new(p[0] * scale, p[1] * scale);

    match &item.kind {
        ItemKind::Freehand { points } => {
            if points.is_empty() {
                return ops;
            }
            let r = width * 0.5;
            if points.len() == 1 {
                let p = pt(points[0]);
                ops.push(circle_fill(p, r, color));
                return ops;
            }
            let cap_joins = width > 2.2;
            if cap_joins {
                ops.push(circle_fill(pt(points[0]), r, color));
            }
            for seg in points.windows(2) {
                let a = pt(seg[0]);
                let b = pt(seg[1]);
                ops.push(Op::Line {
                    from: a,
                    to: b,
                    width,
                    color,
                });
                if cap_joins {
                    ops.push(circle_fill(b, r, color));
                }
            }
        }
        ItemKind::Highlight { points } => {
            let hl_width = (item.width * HIGHLIGHTER_SCALE * scale).max(6.0);
            render_highlighter_tiles(points, scale, hl_width, item.color, &mut ops);
        }
        ItemKind::Line { from, to } => {
            let a = pt(*from);
            let b = pt(*to);
            let r = width * 0.5;
            ops.push(Op::Line {
                from: a,
                to: b,
                width,
                color,
            });
            if width > 2.0 {
                ops.push(circle_fill(a, r, color));
                ops.push(circle_fill(b, r, color));
            }
        }
        ItemKind::Arrow { from, to } => {
            let a = pt(*from);
            let b = pt(*to);
            let r = width * 0.5;
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let len = dx.hypot(dy);
            if len < 1.0 {
                ops.push(circle_fill(a, r, color));
                return ops;
            }
            // Pull shaft slightly back from tip so flat butt cap never pokes past the point.
            let pullback = (width * 0.4).min(len * 0.3);
            let shaft_end = Point::new(b.x - dx / len * pullback, b.y - dy / len * pullback);
            ops.push(Op::Line {
                from: a,
                to: shaft_end,
                width,
                color,
            });
            let (w1, w2) = arrow_wings(*from, *to, item.width);
            let p1 = pt(w1);
            let p2 = pt(w2);
            ops.push(Op::Line {
                from: b,
                to: p1,
                width,
                color,
            });
            ops.push(Op::Line {
                from: b,
                to: p2,
                width,
                color,
            });
            if width > 2.0 {
                ops.push(circle_fill(a, r, color));
                ops.push(circle_fill(b, r, color));
                ops.push(circle_fill(p1, r, color));
                ops.push(circle_fill(p2, r, color));
            }
        }
        ItemKind::Rect { from, to } => {
            let (l, t, r, b) = norm_rect(*from, *to);
            let rect = Rect::new(
                l * scale,
                t * scale,
                ((r - l) * scale).max(1.0),
                ((b - t) * scale).max(1.0),
            );
            let radius = (6.0 * scale).min(rect.width() * 0.25).min(rect.height() * 0.25);
            if item.filled {
                ops.push(Op::Fill {
                    rect,
                    radius,
                    color: color.with_alpha(SHAPE_FILL_ALPHA),
                });
            }
            ops.push(Op::Stroke {
                rect,
                radius,
                width,
                color,
            });
        }
        ItemKind::Ellipse { from, to } => {
            let (l, t, r, b) = norm_rect(*from, *to);
            let rx = ((r - l) * 0.5 * scale).max(1.0);
            let ry = ((b - t) * 0.5 * scale).max(1.0);
            let cx = (l + r) * 0.5 * scale;
            let cy = (t + b) * 0.5 * scale;

            if item.filled {
                // Analytic filled ellipse via a scaled unit circle in an affine transform.
                let unit = 100.0_f32;
                let transform = Transform::new(
                    Point::new(0.0, 0.0),
                    0.0,
                    (rx / unit, ry / unit),
                    (cx, cy),
                );
                ops.push(Op::Transformed {
                    transform,
                    ops: Arc::from([Op::Fill {
                        rect: Rect::new(-unit, -unit, unit * 2.0, unit * 2.0),
                        radius: unit,
                        color: color.with_alpha(SHAPE_FILL_ALPHA),
                    }]),
                });
            }

            if (rx - ry).abs() < 1.0 {
                ops.push(Op::Arc {
                    center: Point::new(cx, cy),
                    radius: (rx + ry) * 0.5,
                    start: 0.0,
                    sweep: std::f32::consts::TAU,
                    width,
                    color,
                });
            } else {
                // Smooth closed polyline keeps stroke thickness uniform at every aspect ratio.
                let mut prev = Point::new(cx + rx, cy);
                let join_r = width * 0.5;
                let cap_joins = width > 2.2;
                for i in 1..=ELLIPSE_SEGMENTS {
                    let angle = (i as f32 / ELLIPSE_SEGMENTS as f32) * std::f32::consts::TAU;
                    let next = Point::new(cx + rx * angle.cos(), cy + ry * angle.sin());
                    ops.push(Op::Line {
                        from: prev,
                        to: next,
                        width,
                        color,
                    });
                    if cap_joins {
                        ops.push(circle_fill(next, join_r, color));
                    }
                    prev = next;
                }
            }
        }
        ItemKind::Diamond { from, to } => {
            let (l, t, r, b) = norm_rect(*from, *to);
            let cx = (l + r) * 0.5 * scale;
            let cy = (t + b) * 0.5 * scale;
            let rx = ((r - l) * 0.5 * scale).max(1.0);
            let ry = ((b - t) * 0.5 * scale).max(1.0);

            if item.filled {
                // Rotate a square 45° then scale (rx, ry) and translate to (cx, cy).
                let unit = 100.0_f32;
                let half = unit * std::f32::consts::FRAC_1_SQRT_2;
                let rot = Transform::new(
                    Point::new(0.0, 0.0),
                    std::f32::consts::FRAC_PI_4,
                    (1.0, 1.0),
                    (0.0, 0.0),
                );
                let scale_move = Transform::new(
                    Point::new(0.0, 0.0),
                    0.0,
                    (rx / unit, ry / unit),
                    (cx, cy),
                );
                ops.push(Op::Transformed {
                    transform: scale_move.compose(rot),
                    ops: Arc::from([Op::Fill {
                        rect: Rect::new(-half, -half, half * 2.0, half * 2.0),
                        radius: 0.0,
                        color: color.with_alpha(SHAPE_FILL_ALPHA),
                    }]),
                });
            }

            let top = Point::new(cx, t * scale);
            let right = Point::new(r * scale, cy);
            let bottom = Point::new(cx, b * scale);
            let left = Point::new(l * scale, cy);
            let verts = [top, right, bottom, left];
            let join_r = width * 0.5;
            for i in 0..4 {
                ops.push(Op::Line {
                    from: verts[i],
                    to: verts[(i + 1) % 4],
                    width,
                    color,
                });
                if width > 2.0 {
                    ops.push(circle_fill(verts[i], join_r, color));
                }
            }
        }
        ItemKind::Text { at, text: content, size } => {
            let font_px = (*size * scale).max(10.0);
            let mut style = TextStyle::new("Segoe UI", font_px);
            style.weight = 600;
            let (mw, mh) = text.measure(content, &style);
            let (fallback_w, fallback_h) = estimate_text_box(content, *size);
            let tw = mw.max(fallback_w * scale * 0.4).ceil();
            let th = mh.max(fallback_h * scale * 0.7).ceil();
            let pad_x = (8.0 * scale).round();
            let pad_y = (5.0 * scale).round();
            let x = (at[0] * scale).round();
            let y = (at[1] * scale).round();
            let pill = Rect::new(x - pad_x, y - pad_y, tw + pad_x * 2.0, th + pad_y * 2.0);
            let bg = text_backing_color(item.color);
            ops.push(Op::Fill {
                rect: pill,
                radius: 7.0 * scale,
                color: bg,
            });
            ops.push(Op::Stroke {
                rect: pill,
                radius: 7.0 * scale,
                width: (1.0 * scale).max(1.0),
                color: color.with_alpha(0.35),
            });
            ops.push(Op::Text {
                rect: Rect::new(x, y, tw, th),
                text: Arc::from(content.as_str()),
                style,
                color,
            });
        }
    }
    ops
}

fn circle_fill(center: Point, radius: f32, color: Rgba) -> Op {
    let d = radius * 2.0;
    Op::Fill {
        rect: Rect::new(center.x - radius, center.y - radius, d, d),
        radius,
        color,
    }
}

/// Rasterizes a translucent highlighter stroke into sparse half-resolution tiles so alpha stays
/// 100% uniform (no double-blending at bends or overlaps) and memory stays O(stroke length).
fn render_highlighter_tiles(
    points: &[[f32; 2]],
    scale: f32,
    width_px: f32,
    rgb: [u8; 3],
    out: &mut Vec<Op>,
) {
    if points.is_empty() {
        return;
    }
    // Work in half-resolution pixels for 4x smaller memory & faster SDF evaluation; linear
    // bitmap upscaling renders soft translucent highlighter edges seamlessly.
    let half_scale = scale * 0.5;
    let radius = (width_px * 0.25).max(2.0);
    let pad = radius + 2.0;

    // Collect which tiles each segment touches (sparse map of tile -> segment indices).
    let mut tile_segs: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    let scaled: Vec<[f32; 2]> = points
        .iter()
        .map(|p| [p[0] * half_scale, p[1] * half_scale])
        .collect();

    if scaled.len() == 1 {
        let p = scaled[0];
        let tx0 = ((p[0] - pad).floor() as i32).div_euclid(HL_TILE);
        let tx1 = ((p[0] + pad).ceil() as i32).div_euclid(HL_TILE);
        let ty0 = ((p[1] - pad).floor() as i32).div_euclid(HL_TILE);
        let ty1 = ((p[1] + pad).ceil() as i32).div_euclid(HL_TILE);
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                tile_segs.entry((tx, ty)).or_default().push(0);
            }
        }
    } else {
        for (idx, seg) in scaled.windows(2).enumerate() {
            let min_x = seg[0][0].min(seg[1][0]) - pad;
            let max_x = seg[0][0].max(seg[1][0]) + pad;
            let min_y = seg[0][1].min(seg[1][1]) - pad;
            let max_y = seg[0][1].max(seg[1][1]) + pad;
            let tx0 = (min_x.floor() as i32).div_euclid(HL_TILE);
            let tx1 = (max_x.ceil() as i32).div_euclid(HL_TILE);
            let ty0 = (min_y.floor() as i32).div_euclid(HL_TILE);
            let ty1 = (max_y.ceil() as i32).div_euclid(HL_TILE);
            for ty in ty0..=ty1 {
                for tx in tx0..=tx1 {
                    tile_segs.entry((tx, ty)).or_default().push(idx);
                }
            }
        }
    }

    // Sort keys so DisplayList op order is deterministic across frames (critical for damage diff!).
    let mut keys: Vec<(i32, i32)> = tile_segs.keys().copied().collect();
    keys.sort_unstable();

    let premul_r = f32::from(rgb[0]);
    let premul_g = f32::from(rgb[1]);
    let premul_b = f32::from(rgb[2]);
    let single = scaled.len() == 1;

    for (tx, ty) in keys {
        let segs = &tile_segs[&(tx, ty)];
        let tile_x0 = tx * HL_TILE;
        let tile_y0 = ty * HL_TILE;
        let tile_x1 = tile_x0 + HL_TILE;
        let tile_y1 = tile_y0 + HL_TILE;

        // Tighten sub-rect inside this tile to the actual segments touching it.
        let mut bx0 = tile_x1;
        let mut by0 = tile_y1;
        let mut bx1 = tile_x0;
        let mut by1 = tile_y0;
        for &idx in segs {
            let (a, b) = if single {
                (scaled[0], scaled[0])
            } else {
                (scaled[idx], scaled[idx + 1])
            };
            bx0 = bx0.min((a[0].min(b[0]) - pad).floor() as i32);
            by0 = by0.min((a[1].min(b[1]) - pad).floor() as i32);
            bx1 = bx1.max((a[0].max(b[0]) + pad).ceil() as i32);
            by1 = by1.max((a[1].max(b[1]) + pad).ceil() as i32);
        }
        let x0 = bx0.max(tile_x0);
        let y0 = by0.max(tile_y0);
        let x1 = bx1.min(tile_x1);
        let y1 = by1.min(tile_y1);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let w = (x1 - x0) as u32;
        let h = (y1 - y0) as u32;
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        let mut any_lit = false;

        for py in 0..h {
            let cy = (y0 + py as i32) as f32 + 0.5;
            let row_off = (py * w * 4) as usize;
            for px in 0..w {
                let cx = (x0 + px as i32) as f32 + 0.5;
                let mut dist = f32::INFINITY;
                for &idx in segs {
                    let d = if single {
                        (cx - scaled[0][0]).hypot(cy - scaled[0][1])
                    } else {
                        point_segment_distance([cx, cy], scaled[idx], scaled[idx + 1])
                    };
                    if d < dist {
                        dist = d;
                    }
                }
                let cov = (radius + 0.75 - dist).clamp(0.0, 1.0);
                if cov > 0.004 {
                    any_lit = true;
                    let a = cov * HIGHLIGHTER_ALPHA;
                    let off = row_off + (px * 4) as usize;
                    // Premultiplied BGRA (stillkit Image format).
                    pixels[off] = (premul_b * a).round() as u8;
                    pixels[off + 1] = (premul_g * a).round() as u8;
                    pixels[off + 2] = (premul_r * a).round() as u8;
                    pixels[off + 3] = (a * 255.0).round() as u8;
                }
            }
        }
        if any_lit {
            out.push(Op::Image {
                rect: Rect::new(
                    (x0 * 2) as f32,
                    (y0 * 2) as f32,
                    (w * 2) as f32,
                    (h * 2) as f32,
                ),
                image: Arc::new(Image {
                    width: w,
                    height: h,
                    pixels,
                }),
                opacity: 1.0,
                source: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Board, PALETTE};

    #[test]
    fn renders_all_primitives_headlessly_without_gpu_driver() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let theme = Theme::new(
            glaze_ui::Style::Liquid,
            glaze_ui::Scheme::Dark,
            glaze_ui::theme::SYSTEM_BLUE,
        );
        let mut board = Board::new(1, "Board 1");
        board.items = vec![
            Item {
                id: 1,
                color: PALETTE[0].rgb,
                width: 4.5,
                filled: false,
                kind: ItemKind::Freehand {
                    points: vec![[20.0, 20.0], [60.0, 40.0], [110.0, 30.0]],
                },
            },
            Item {
                id: 2,
                color: PALETTE[2].rgb,
                width: 5.0,
                filled: false,
                kind: ItemKind::Highlight {
                    points: vec![[30.0, 70.0], [160.0, 70.0], [120.0, 95.0]],
                },
            },
            Item {
                id: 3,
                color: PALETTE[4].rgb,
                width: 4.0,
                filled: true,
                kind: ItemKind::Rect {
                    from: [20.0, 110.0],
                    to: [120.0, 170.0],
                },
            },
            Item {
                id: 4,
                color: PALETTE[3].rgb,
                width: 4.0,
                filled: true,
                kind: ItemKind::Ellipse {
                    from: [140.0, 110.0],
                    to: [240.0, 165.0],
                },
            },
            Item {
                id: 5,
                color: PALETTE[1].rgb,
                width: 4.0,
                filled: true,
                kind: ItemKind::Diamond {
                    from: [260.0, 100.0],
                    to: [340.0, 180.0],
                },
            },
            Item {
                id: 6,
                color: PALETTE[5].rgb,
                width: 4.5,
                filled: false,
                kind: ItemKind::Arrow {
                    from: [120.0, 140.0],
                    to: [260.0, 140.0],
                },
            },
            Item {
                id: 7,
                color: PALETTE[6].rgb,
                width: 4.0,
                filled: false,
                kind: ItemKind::Text {
                    at: [40.0, 200.0],
                    text: "API Gateway".into(),
                    size: 16.0,
                },
            },
        ];

        let mut cache = RenderCache::default();
        let list = build_canvas(
            &mut cache,
            &mut ui.text,
            CanvasParams {
                theme: &theme,
                board: &board,
                size: (400, 260),
                scale: 1.0,
                pinned: false,
                selected: Some(5),
                active_handle: None,
                overlay: CanvasOverlay::None,
            },
        );
        let img = glaze_ui::render(&mut ui, &list, 400, 260).unwrap();
        let non_empty = img
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 20)
            .count();
        assert!(non_empty > 2000, "rendered diagram should paint visible pixels, got {non_empty}");

        // Verify highlighter has uniform alpha (no double-blending spike above HIGHLIGHTER_ALPHA).
        let hl_px = img.pixel(90, 70);
        assert!(hl_px[3] > 40 && hl_px[3] <= 110, "highlighter alpha should stay translucent: {hl_px:?}");

        // Verify no hardware GPU vendor drivers were loaded into this process.
        assert!(
            glaze_ui::modules::gpu_drivers().is_empty(),
            "board rendering must stay software-only"
        );

        if let Ok(dir) = std::env::var("GLAZE_BOARD_PREVIEW_DIR") {
            let dir = std::path::PathBuf::from(dir);
            let _ = std::fs::create_dir_all(&dir);
            glaze_ui::golden::write(&img, &dir.join("canvas.png")).unwrap();
        }
    }

    #[test]
    fn incremental_freehand_drawing_damages_only_the_new_segment_region() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let theme = Theme::new(
            glaze_ui::Style::Liquid,
            glaze_ui::Scheme::Dark,
            glaze_ui::theme::SYSTEM_BLUE,
        );
        let mut board = Board::new(1, "Board 1");
        board.items.push(Item {
            id: 1,
            color: PALETTE[4].rgb,
            width: 4.0,
            filled: true,
            kind: ItemKind::Rect {
                from: [50.0, 50.0],
                to: [300.0, 200.0],
            },
        });
        let mut cache = RenderCache::default();
        let draft1 = Item {
            id: 0,
            color: PALETTE[0].rgb,
            width: 4.5,
            filled: false,
            kind: ItemKind::Freehand {
                points: vec![[800.0, 500.0], [820.0, 510.0]],
            },
        };
        let list1 = build_canvas(
            &mut cache,
            &mut ui.text,
            CanvasParams {
                theme: &theme,
                board: &board,
                size: (1920, 1080),
                scale: 1.0,
                pinned: false,
                selected: None,
                active_handle: None,
                overlay: CanvasOverlay::Draft(&draft1),
            },
        );
        let draft2 = Item {
            id: 0,
            color: PALETTE[0].rgb,
            width: 4.5,
            filled: false,
            kind: ItemKind::Freehand {
                points: vec![[800.0, 500.0], [820.0, 510.0], [840.0, 518.0]],
            },
        };
        let list2 = build_canvas(
            &mut cache,
            &mut ui.text,
            CanvasParams {
                theme: &theme,
                board: &board,
                size: (1920, 1080),
                scale: 1.0,
                pinned: false,
                selected: None,
                active_handle: None,
                overlay: CanvasOverlay::Draft(&draft2),
            },
        );
        let damage = list2.damage(&list1).expect("new segment must produce damage");
        assert!(
            damage.width() < 60.0 && damage.height() < 60.0,
            "incremental freehand segment should only damage a tiny box, got {damage:?}"
        );
        assert!(
            damage.left >= 800.0 && damage.top >= 495.0,
            "existing committed rect at (50,50) must not be damaged: {damage:?}"
        );
    }
}
