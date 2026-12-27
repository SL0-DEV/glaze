//! Marks on a picture or live screen, as Photos, Capture's Sketch and Transparency Board draw
//! them: strokes, arrows, shapes, words, steps and covers. They are a list that touches no pixels
//! until [`drawn`] / [`drawn_over`]; their places are the canvas's own pixels.
use crate::picture;
use glaze_ui::{Cursor, DisplayList, Image, Op, Point, Rect, Rgba, TextStyle, Transform, Ui, VARIABLE, render};
use std::{collections::HashMap, sync::Arc};

pub const COLOURS: [(&str, Rgba); 7] = [
    ("Red", Rgba::new(0.93, 0.22, 0.21, 1.0)),
    ("Orange", Rgba::new(0.98, 0.55, 0.12, 1.0)),
    ("Yellow", Rgba::new(0.98, 0.80, 0.18, 1.0)),
    ("Green", Rgba::new(0.20, 0.72, 0.38, 1.0)),
    ("Blue", Rgba::new(0.18, 0.50, 0.96, 1.0)),
    ("Black", Rgba::new(0.07, 0.07, 0.08, 1.0)),
    ("White", Rgba::new(1.0, 1.0, 1.0, 1.0)),
];
pub const WIDTHS: [(&str, f32); 3] = [("Thin", 0.6), ("Medium", 1.0), ("Thick", 1.8)];

const HIGHLIGHT_ALPHA: f32 = 0.36;
const HIGHLIGHT_SCALE: f32 = 3.4;
const SHAPE_FILL_ALPHA: f32 = 0.17;
const ELLIPSE_SEGMENTS: usize = 56;
const HL_TILE: i32 = 128;
const MAX_STROKE_POINTS: usize = 4_096;

/// How wide a text mark's words are, in its text size: a mark is placed and picked up where
/// nothing can measure text. A little generous, by the semibold letters of [`VARIABLE`].
fn text_width(text: &str) -> f32 {
    text.chars()
        .map(|c| match c {
            'i' | 'j' | 'l' | 'I' | '!' | ' ' | '.' | ',' | ':' | ';' | '\'' | '|' => 0.28,
            'f' | 't' | 'r' | 'J' | '1' | '(' | ')' | '[' | ']' | '-' | '/' | '\\' | '*' | '_' | '"' => 0.41,
            's' | 'z' | 'c' | 'x' | 'v' | 'L' | '?' => 0.50,
            'm' | 'w' | 'M' | 'W' | '@' | '%' => 0.92,
            // Arabic letters join.
            '\u{600}'..='\u{6ff}' => 0.45,
            'A'..='Z' | '&' | '+' | '=' | '<' | '>' | '#' => 0.70,
            '\u{2e80}'.. => 1.05,
            _ => 0.59,
        })
        .sum()
}

/// A medium line on a picture of this size: it looks the same on a phone photo and on a small
/// screenshot.
pub fn line_width((w, h): (f32, f32)) -> f32 {
    (w.max(h) / 320.0).max(2.5)
}

/// Convertible 2-point geometric shapes shared by Capture Sketch and Transparency Board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    Box,
    Ellipse,
    Diamond,
    Arrow,
    Line,
}

impl ShapeKind {
    pub const ALL: [Self; 5] = [
        Self::Box,
        Self::Ellipse,
        Self::Diamond,
        Self::Arrow,
        Self::Line,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Box => "Box",
            Self::Ellipse => "Ellipse",
            Self::Diamond => "Diamond",
            Self::Arrow => "Arrow",
            Self::Line => "Line",
        }
    }

    pub fn supports_fill(self) -> bool {
        matches!(self, Self::Box | Self::Ellipse | Self::Diamond)
    }
}

/// Interactive resize handle on a selected mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    Start,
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

impl Handle {
    pub fn cursor(self) -> Cursor {
        match self {
            Self::Start | Self::End => Cursor::Crosshair,
            Self::NorthWest | Self::SouthEast => Cursor::Resize,
            Self::NorthEast | Self::SouthWest => Cursor::ResizeRising,
            Self::North | Self::South => Cursor::ResizeVertical,
            Self::East | Self::West => Cursor::ResizeHorizontal,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Pen(Vec<Point>),
    Highlight(Vec<Point>),
    Marker(Point, Point),
    Line(Point, Point),
    Arrow(Point, Point),
    Box(Point, Point),
    Ellipse(Point, Point),
    Diamond(Point, Point),
    Text(Point, Arc<str>),
    Step(Point, usize),
    Cover(Point, Point),
    Blur(Point, Point),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub shape: Shape,
    pub colour: Rgba,
    /// The line's width.
    pub width: f32,
    /// Translucent interior fill for closed shapes (`Box`, `Ellipse`, `Diamond`).
    pub filled: bool,
}

/// The number the next step gets.
pub fn next_step(marks: &[Mark]) -> usize {
    let number = |mark: &Mark| if let Shape::Step(_, n) = mark.shape { n } else { 0 };
    marks.iter().map(number).max().unwrap_or(0) + 1
}

/// The marks in the order they are drawn: solid covers last, so that a blur over one, which is
/// made from the picture itself, can't bring back what it covers.
pub fn ordered(marks: &[Mark]) -> impl Iterator<Item = &Mark> {
    [false, true]
        .into_iter()
        .flat_map(|solid| marks.iter().filter(move |m| matches!(m.shape, Shape::Cover(..)) == solid))
}

/// The picture with the marks in its pixels. `full`: the size the marks count in.
pub fn drawn(picture: Arc<Image>, full: (f32, f32), marks: &[Mark]) -> anyhow::Result<Image> {
    drawn_over(picture, full, None, marks)
}

/// Like [`drawn`], with an optional translucent/opaque backdrop fill between `picture` and `marks`.
pub fn drawn_over(
    picture: Arc<Image>,
    full: (f32, f32),
    backdrop: Option<Rgba>,
    marks: &[Mark],
) -> anyhow::Result<Image> {
    let mut list = DisplayList::default();
    let whole = Rect::new(0.0, 0.0, full.0, full.1);
    list.ops.push(Op::Image {
        rect: whole,
        image: picture.clone(),
        opacity: 1.0,
        source: None,
    });
    if let Some(color) = backdrop {
        list.ops.push(Op::Fill {
            rect: whole,
            radius: 0.0,
            color,
        });
    }
    let paper = Paper {
        picture: &picture,
        full,
        origin: Point::new(0.0, 0.0),
        k: 1.0,
    };
    for mark in ordered(marks) {
        mark.draw(&mut list.ops, &paper);
    }
    render(&mut Ui::new()?, &list, picture.width, picture.height)
}

/// What marks are drawn on: the picture under them, at any size, and where it lies.
pub struct Paper<'a> {
    /// The picture. A blur is made from it.
    pub picture: &'a Image,
    /// The size the marks count in.
    pub full: (f32, f32),
    /// Where the picture's corner goes, and how large its pixels are there.
    pub origin: Point,
    pub k: f32,
}
impl Paper<'_> {
    fn at(&self, p: Point) -> Point {
        Point::new(self.origin.x + p.x * self.k, self.origin.y + p.y * self.k)
    }
    /// Pixelation obscures an area visually. Use a solid cover for private information.
    fn hidden(&self, area: Rect) -> Image {
        const CELL: f32 = 18.0;
        let shrunk = self.picture.width as f32 / self.full.0.max(1.0);
        let px = |v: f32| (v.max(0.0) * shrunk) as u32;
        let part = picture::crop(
            self.picture,
            px(area.left),
            px(area.top),
            px(area.width()).max(1),
            px(area.height()).max(1),
        );
        let cells = |length: f32| ((length / CELL).round() as u32).clamp(2, 400);
        let mut small = picture::cover(&part, cells(area.width()), cells(area.height()));
        let mean = picture::cover(&part, 1, 1).pixels;
        for pixel in small.pixels.as_chunks_mut::<4>().0 {
            for (value, mean) in pixel.iter_mut().zip(&mean) {
                *value = ((u16::from(*value) * 3 + u16::from(*mean) * 2) / 5) as u8;
            }
        }
        small
    }
}

impl Shape {
    fn ends(&mut self) -> Vec<&mut Point> {
        match self {
            Self::Pen(points) | Self::Highlight(points) => points.iter_mut().collect(),
            Self::Step(at, _) | Self::Text(at, _) => vec![at],
            Self::Marker(a, b)
            | Self::Line(a, b)
            | Self::Arrow(a, b)
            | Self::Box(a, b)
            | Self::Ellipse(a, b)
            | Self::Diamond(a, b)
            | Self::Cover(a, b)
            | Self::Blur(a, b) => vec![a, b],
        }
    }

    pub fn place(&mut self, to: impl Fn(Point) -> Point) {
        for point in self.ends() {
            *point = to(*point);
        }
    }

    pub fn shift(&mut self, dx: f32, dy: f32) {
        self.place(|p| Point::new(p.x + dx, p.y + dy));
    }

    /// The pointer moved on while drawing: freehand tools add points, the rest move their far end.
    /// With `even` (Shift), lines/arrows snap to 45° steps and boxes/ellipses/diamonds stay 1:1.
    pub fn extend(&mut self, to: Point, even: bool) {
        let to = match self {
            Self::Marker(from, _) | Self::Line(from, _) | Self::Arrow(from, _) if even => {
                constrain_angle(*from, to)
            }
            Self::Box(from, _)
            | Self::Ellipse(from, _)
            | Self::Diamond(from, _)
            | Self::Cover(from, _)
            | Self::Blur(from, _)
                if even =>
            {
                let (x, y) = (to.x - from.x, to.y - from.y);
                let side = x.abs().max(y.abs());
                Point::new(from.x + side.copysign(x), from.y + side.copysign(y))
            }
            _ => to,
        };
        match self {
            Self::Pen(points) | Self::Highlight(points) => {
                if points.len() < MAX_STROKE_POINTS
                    && points.last().is_none_or(|last| distance(*last, to) >= 1.5)
                {
                    points.push(to);
                }
            }
            Self::Step(..) | Self::Text(..) => {}
            Self::Marker(_, end)
            | Self::Line(_, end)
            | Self::Arrow(_, end)
            | Self::Box(_, end)
            | Self::Ellipse(_, end)
            | Self::Diamond(_, end)
            | Self::Cover(_, end)
            | Self::Blur(_, end) => *end = to,
        }
    }

    /// Simplifies freehand strokes with Ramer-Douglas-Peucker to keep RAM and redraws light.
    pub fn simplify(&mut self, epsilon: f32) {
        if let Self::Pen(points) | Self::Highlight(points) = self
            && points.len() > 3
        {
            *points = simplify_rdp(points, epsilon);
        }
    }
}

impl Mark {
    /// Whether it is too small to have been meant: a click, and the hand that shook with it.
    pub fn is_speck(&self) -> bool {
        match &self.shape {
            Shape::Step(..) | Shape::Pen(_) | Shape::Highlight(_) => false,
            Shape::Text(_, text) => text.trim().is_empty(),
            Shape::Marker(a, b)
            | Shape::Line(a, b)
            | Shape::Arrow(a, b)
            | Shape::Box(a, b)
            | Shape::Ellipse(a, b)
            | Shape::Diamond(a, b)
            | Shape::Cover(a, b)
            | Shape::Blur(a, b) => distance(*a, *b) < self.width * 3.0,
        }
    }

    pub fn text_size(&self) -> f32 {
        self.width * 9.0
    }

    /// Returns the convertible geometric shape kind if this mark can convert to another shape.
    pub fn shape_kind(&self) -> Option<ShapeKind> {
        match self.shape {
            Shape::Box(..) => Some(ShapeKind::Box),
            Shape::Ellipse(..) => Some(ShapeKind::Ellipse),
            Shape::Diamond(..) => Some(ShapeKind::Diamond),
            Shape::Arrow(..) => Some(ShapeKind::Arrow),
            Shape::Line(..) => Some(ShapeKind::Line),
            _ => None,
        }
    }

    /// Converts this mark to `target` if convertible and distinct, preserving style & bounds.
    /// Flat horizontal/vertical lines expand to a visible box when converted into a 2D shape.
    pub fn convert_shape(&mut self, target: ShapeKind) -> bool {
        let Some(current) = self.shape_kind() else {
            return false;
        };
        if current == target {
            return false;
        }
        let (raw_a, raw_b) = match self.shape {
            Shape::Box(a, b)
            | Shape::Ellipse(a, b)
            | Shape::Diamond(a, b)
            | Shape::Arrow(a, b)
            | Shape::Line(a, b) => (a, b),
            _ => return false,
        };
        let (a, b) = if target.supports_fill() {
            let mut r = between(raw_a, raw_b);
            let min_box = (self.width * 12.0).max(48.0);
            if r.width() < min_box {
                let cx = r.center().x;
                r = Rect::new(cx - min_box * 0.5, r.top, min_box, r.height());
            }
            if r.height() < min_box {
                let cy = r.center().y;
                r = Rect::new(r.left, cy - min_box * 0.5, r.width(), min_box);
            }
            (Point::new(r.left, r.top), Point::new(r.right, r.bottom))
        } else {
            (raw_a, raw_b)
        };
        self.shape = match target {
            ShapeKind::Box => Shape::Box(a, b),
            ShapeKind::Ellipse => Shape::Ellipse(a, b),
            ShapeKind::Diamond => Shape::Diamond(a, b),
            ShapeKind::Arrow => Shape::Arrow(a, b),
            ShapeKind::Line => Shape::Line(a, b),
        };
        if !target.supports_fill() {
            self.filled = false;
        }
        true
    }

    /// The box around it, for picking it up again. Text needs its measured width.
    pub fn bounds(&self) -> Rect {
        let around = |a: &Point, b: &Point| between(*a, *b).inflate(self.width);
        match &self.shape {
            Shape::Pen(points) => polyline_bounds(points, self.width),
            Shape::Highlight(points) => polyline_bounds(points, (self.width * HIGHLIGHT_SCALE * 0.5).max(6.0)),
            Shape::Step(at, _) => Rect::new(at.x, at.y, 0., 0.).inflate(self.text_size() * 0.9),
            Shape::Text(at, text) => {
                let size = self.text_size();
                Rect::new(at.x - size * 0.28, at.y, size * (text_width(text) + 0.56), size * 1.55)
            }
            Shape::Marker(a, b)
            | Shape::Line(a, b)
            | Shape::Arrow(a, b)
            | Shape::Box(a, b)
            | Shape::Ellipse(a, b)
            | Shape::Diamond(a, b)
            | Shape::Cover(a, b)
            | Shape::Blur(a, b) => around(a, b),
        }
    }

    /// Tight selection frame bounds (flush on shape corners so resize handles sit directly on edges).
    pub fn selection_bounds(&self) -> Rect {
        match &self.shape {
            Shape::Box(a, b)
            | Shape::Ellipse(a, b)
            | Shape::Diamond(a, b)
            | Shape::Cover(a, b)
            | Shape::Blur(a, b) => between(*a, *b),
            _ => self.bounds(),
        }
    }

    /// Interactive resize handles (corners/endpoints first so corners take priority over edges).
    pub fn handles(&self) -> Vec<(Handle, Point)> {
        match &self.shape {
            Shape::Line(a, b) | Shape::Arrow(a, b) | Shape::Marker(a, b) => {
                vec![(Handle::Start, *a), (Handle::End, *b)]
            }
            Shape::Step(..) => Vec::new(),
            Shape::Text(..) => {
                let b = self.selection_bounds();
                vec![
                    (Handle::NorthWest, Point::new(b.left, b.top)),
                    (Handle::NorthEast, Point::new(b.right, b.top)),
                    (Handle::SouthEast, Point::new(b.right, b.bottom)),
                    (Handle::SouthWest, Point::new(b.left, b.bottom)),
                ]
            }
            Shape::Box(..)
            | Shape::Ellipse(..)
            | Shape::Diamond(..)
            | Shape::Cover(..)
            | Shape::Blur(..)
            | Shape::Pen(..)
            | Shape::Highlight(..) => {
                let b = self.selection_bounds();
                let c = b.center();
                let mut handles = vec![
                    (Handle::NorthWest, Point::new(b.left, b.top)),
                    (Handle::NorthEast, Point::new(b.right, b.top)),
                    (Handle::SouthEast, Point::new(b.right, b.bottom)),
                    (Handle::SouthWest, Point::new(b.left, b.bottom)),
                ];
                if b.width() >= 30.0 {
                    handles.push((Handle::North, Point::new(c.x, b.top)));
                    handles.push((Handle::South, Point::new(c.x, b.bottom)));
                }
                if b.height() >= 30.0 {
                    handles.push((Handle::East, Point::new(b.right, c.y)));
                    handles.push((Handle::West, Point::new(b.left, c.y)));
                }
                handles
            }
        }
    }

    /// Nearest resize handle within `reach` (in the mark's own coordinate space).
    pub fn hit_handle(&self, p: Point, reach: f32) -> Option<Handle> {
        let mut best: Option<(Handle, f32)> = None;
        for (handle, pos) in self.handles() {
            let d = distance(p, pos);
            if d <= reach && best.is_none_or(|(_, prev)| d < prev) {
                best = Some((handle, d));
            }
        }
        best.map(|(h, _)| h)
    }

    /// Whether `p` touches this mark within `tolerance` (in the mark's own coordinate space).
    pub fn hit_test(&self, p: Point, tolerance: f32) -> bool {
        let tol = tolerance.max(4.0);
        if !self.bounds().inflate(tol).contains(p) {
            return false;
        }
        match &self.shape {
            Shape::Pen(points) => hit_polyline(points, p, (self.width * 0.5).max(2.0) + tol),
            Shape::Highlight(points) => {
                hit_polyline(points, p, (self.width * HIGHLIGHT_SCALE * 0.5) + tol)
            }
            Shape::Marker(a, b) => point_segment_distance(p, *a, *b) <= (self.width * 2.0) + tol,
            Shape::Line(a, b) => point_segment_distance(p, *a, *b) <= (self.width * 0.5) + tol,
            Shape::Arrow(a, b) => {
                let th = (self.width * 0.5) + tol;
                if point_segment_distance(p, *a, *b) <= th {
                    return true;
                }
                let angle = (b.y - a.y).atan2(b.x - a.x);
                let head = (self.width * 4.5).min(distance(*a, *b) * 0.6);
                [-0.52_f32, 0.52].into_iter().any(|side| {
                    let back = angle + std::f32::consts::PI + side;
                    let wing = Point::new(b.x + head * back.cos(), b.y + head * back.sin());
                    point_segment_distance(p, *b, wing) <= th
                })
            }
            Shape::Box(a, b) => {
                let r = between(*a, *b);
                if self.filled && r.contains(p) {
                    return true;
                }
                let th = (self.width * 0.5) + tol;
                let pts = [
                    Point::new(r.left, r.top),
                    Point::new(r.right, r.top),
                    Point::new(r.right, r.bottom),
                    Point::new(r.left, r.bottom),
                ];
                (0..4).any(|i| point_segment_distance(p, pts[i], pts[(i + 1) % 4]) <= th)
            }
            Shape::Ellipse(a, b) => {
                let r = between(*a, *b);
                let rx = (r.width() * 0.5).max(1.0);
                let ry = (r.height() * 0.5).max(1.0);
                let c = r.center();
                let dx = p.x - c.x;
                let dy = p.y - c.y;
                if self.filled && ((dx / rx).powi(2) + (dy / ry).powi(2)) <= 1.0 {
                    return true;
                }
                let margin = (self.width * 0.5) + tol;
                let outer = (dx / (rx + margin)).powi(2) + (dy / (ry + margin)).powi(2);
                let irx = (rx - margin).max(0.0);
                let iry = (ry - margin).max(0.0);
                let inside = irx > 0.0 && iry > 0.0 && ((dx / irx).powi(2) + (dy / iry).powi(2)) < 1.0;
                outer <= 1.0 && !inside
            }
            Shape::Diamond(a, b) => {
                let r = between(*a, *b);
                let c = r.center();
                let rx = (r.width() * 0.5).max(1.0);
                let ry = (r.height() * 0.5).max(1.0);
                if self.filled && ((p.x - c.x).abs() / rx + (p.y - c.y).abs() / ry) <= 1.0 {
                    return true;
                }
                let th = (self.width * 0.5) + tol;
                let pts = [
                    Point::new(c.x, r.top),
                    Point::new(r.right, c.y),
                    Point::new(c.x, r.bottom),
                    Point::new(r.left, c.y),
                ];
                (0..4).any(|i| point_segment_distance(p, pts[i], pts[(i + 1) % 4]) <= th)
            }
            Shape::Cover(a, b) | Shape::Blur(a, b) => between(*a, *b).inflate(tol * 0.5).contains(p),
            Shape::Text(..) => self.bounds().inflate(tol * 0.5).contains(p),
            Shape::Step(at, _) => distance(p, *at) <= self.text_size() * 0.9 + tol,
        }
    }

    /// Produces a resized copy of `original` (captured at drag start with `orig_bounds`) when
    /// `handle` is dragged to `pointer`. Holding Shift (`even`) snaps lines/arrows to 45° and
    /// preserves aspect ratio on corners.
    pub fn resized_from(
        original: &Self,
        orig_bounds: Rect,
        handle: Handle,
        pointer: Point,
        even: bool,
    ) -> Self {
        let mut next = original.clone();
        match &mut next.shape {
            Shape::Line(a, b) | Shape::Arrow(a, b) | Shape::Marker(a, b) => match handle {
                Handle::Start => {
                    let target = if even { constrain_angle(*b, pointer) } else { pointer };
                    if distance(target, *b) >= 4.0 {
                        *a = target;
                    }
                }
                Handle::End => {
                    let target = if even { constrain_angle(*a, pointer) } else { pointer };
                    if distance(target, *a) >= 4.0 {
                        *b = target;
                    }
                }
                _ => {}
            },
            Shape::Box(a, b)
            | Shape::Ellipse(a, b)
            | Shape::Diamond(a, b)
            | Shape::Cover(a, b)
            | Shape::Blur(a, b) => {
                let nb = resize_rect(orig_bounds, handle, pointer, even, 10.0, true);
                *a = Point::new(nb.left, nb.top);
                *b = Point::new(nb.right, nb.bottom);
            }
            Shape::Pen(points) | Shape::Highlight(points) => {
                let nb = resize_rect(orig_bounds, handle, pointer, even, 12.0, false);
                let orig_w = orig_bounds.width();
                let orig_h = orig_bounds.height();
                let next_w = nb.width();
                let next_h = nb.height();
                for p in points {
                    let u = if orig_w > 0.5 { (p.x - orig_bounds.left) / orig_w } else { 0.5 };
                    let v = if orig_h > 0.5 { (p.y - orig_bounds.top) / orig_h } else { 0.5 };
                    p.x = nb.left + u * next_w;
                    p.y = nb.top + v * next_h;
                }
            }
            Shape::Text(at, _) => {
                let orig_w = orig_bounds.width().max(1.0);
                let orig_h = orig_bounds.height().max(1.0);
                let anchor = match handle {
                    Handle::NorthWest => Point::new(orig_bounds.right, orig_bounds.bottom),
                    Handle::NorthEast => Point::new(orig_bounds.left, orig_bounds.bottom),
                    Handle::SouthWest => Point::new(orig_bounds.right, orig_bounds.top),
                    _ => Point::new(orig_bounds.left, orig_bounds.top),
                };
                let sx = (pointer.x - anchor.x).abs() / orig_w;
                let sy = (pointer.y - anchor.y).abs() / orig_h;
                let factor = sx.max(sy);
                let new_width = (original.width * factor).clamp(1.2, 16.0);
                let ratio = new_width / original.width.max(0.5);
                next.width = new_width;
                let new_w = orig_w * ratio;
                let new_h = orig_h * ratio;
                let new_left = match handle {
                    Handle::NorthWest | Handle::SouthWest => anchor.x - new_w,
                    _ => anchor.x,
                };
                let new_top = match handle {
                    Handle::NorthWest | Handle::NorthEast => anchor.y - new_h,
                    _ => anchor.y,
                };
                let mut sized = original.clone();
                sized.width = new_width;
                *at = Point::new(new_left + sized.text_size() * 0.28, new_top);
            }
            Shape::Step(..) => {}
        }
        next
    }

    pub fn draw(&self, ops: &mut Vec<Op>, paper: &Paper) {
        let to = |p: Point| paper.at(p);
        let (color, width) = (self.colour, self.width * paper.k);
        let line = |ops: &mut Vec<Op>, a: Point, b: Point| {
            ops.push(Op::Line {
                from: a,
                to: b,
                width,
                color,
            });
            // Lines end square; a dot at each point rounds the ends and joins them.
            for p in [a, b] {
                ops.push(dot(p, width, color));
            }
        };
        match &self.shape {
            Shape::Pen(points) => {
                if let [only] = points[..] {
                    ops.push(dot(to(only), width, color));
                }
                for pair in points.windows(2) {
                    line(ops, to(pair[0]), to(pair[1]));
                }
            }
            Shape::Highlight(points) => {
                let hl_width = (width * HIGHLIGHT_SCALE).max(6.0);
                render_highlight_tiles(points, paper, hl_width, color, ops);
            }
            Shape::Marker(a, b) => ops.push(Op::Line {
                from: to(*a),
                to: to(*b),
                width: width * 4.0,
                color: color.with_alpha(0.38),
            }),
            Shape::Line(a, b) => line(ops, to(*a), to(*b)),
            Shape::Arrow(a, b) => {
                let (a, b) = (to(*a), to(*b));
                let angle = (b.y - a.y).atan2(b.x - a.x);
                let head = (width * 4.5).min(distance(a, b) * 0.6);
                line(ops, a, b);
                for side in [-0.52f32, 0.52] {
                    let back = angle + std::f32::consts::PI + side;
                    line(ops, b, Point::new(b.x + head * back.cos(), b.y + head * back.sin()));
                }
            }
            Shape::Box(a, b) => {
                let rect = between(to(*a), to(*b));
                let radius = (width * 1.5).min(rect.width() * 0.25).min(rect.height() * 0.25);
                if self.filled {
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
            Shape::Ellipse(a, b) => {
                let rect = between(to(*a), to(*b));
                let rx = (rect.width() * 0.5).max(1.0);
                let ry = (rect.height() * 0.5).max(1.0);
                let c = rect.center();
                if self.filled {
                    let unit = 100.0_f32;
                    let transform = Transform::new(
                        Point::new(0.0, 0.0),
                        0.0,
                        (rx / unit, ry / unit),
                        (c.x, c.y),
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
                        center: c,
                        radius: (rx + ry) * 0.5,
                        start: 0.0,
                        sweep: std::f32::consts::TAU,
                        width,
                        color,
                    });
                } else {
                    let mut prev = Point::new(c.x + rx, c.y);
                    for i in 1..=ELLIPSE_SEGMENTS {
                        let angle = (i as f32 / ELLIPSE_SEGMENTS as f32) * std::f32::consts::TAU;
                        let next = Point::new(c.x + rx * angle.cos(), c.y + ry * angle.sin());
                        ops.push(Op::Line {
                            from: prev,
                            to: next,
                            width,
                            color,
                        });
                        if width > 2.2 {
                            ops.push(dot(next, width, color));
                        }
                        prev = next;
                    }
                }
            }
            Shape::Diamond(a, b) => {
                let rect = between(to(*a), to(*b));
                let c = rect.center();
                let rx = (rect.width() * 0.5).max(1.0);
                let ry = (rect.height() * 0.5).max(1.0);
                if self.filled {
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
                        (c.x, c.y),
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
                let verts = [
                    Point::new(c.x, rect.top),
                    Point::new(rect.right, c.y),
                    Point::new(c.x, rect.bottom),
                    Point::new(rect.left, c.y),
                ];
                for i in 0..4 {
                    line(ops, verts[i], verts[(i + 1) % 4]);
                }
            }
            Shape::Text(at, text) => {
                let size = self.text_size() * paper.k;
                let at = to(*at);
                let mut style = TextStyle::new(VARIABLE, size);
                style.weight = 600;
                let wide = size * (text_width(text) + 0.56);
                let edge = if luma(color) > 0.5 { 0.0 } else { 1.0 };
                ops.push(Op::Fill {
                    rect: Rect::new(at.x - size * 0.28, at.y, wide, size * 1.5),
                    color: Rgba::new(edge, edge, edge, 0.93),
                    radius: size * 0.25,
                });
                ops.push(Op::Text {
                    // Never cut, should the font's letters be wider than thought.
                    rect: Rect::new(at.x, at.y, wide * 1.5 + size, size * 1.5),
                    text: text.clone(),
                    style,
                    color,
                });
            }
            Shape::Step(at, n) => {
                let size = self.text_size() * paper.k;
                let at = to(*at);
                ops.push(dot(at, size * 1.8, color));
                let ink = if luma(color) > 0.58 { 0. } else { 1. };
                let mut style = TextStyle::new(VARIABLE, size);
                style.weight = 700;
                let label = n.to_string();
                ops.push(Op::Text {
                    rect: Rect::new(
                        at.x - size * 0.29 * label.len() as f32,
                        at.y - size * 0.75,
                        size * 2.,
                        size * 1.5,
                    ),
                    text: label.into(),
                    style,
                    color: Rgba::new(ink, ink, ink, 1.),
                });
            }
            Shape::Cover(a, b) => ops.push(Op::Fill {
                rect: between(to(*a), to(*b)),
                radius: 0.,
                color: color.with_alpha(1.),
            }),
            Shape::Blur(a, b) => {
                let whole = Rect::new(0.0, 0.0, paper.full.0, paper.full.1);
                let area = between(*a, *b).intersect(whole);
                if !area.is_empty() {
                    ops.push(Op::Image {
                        rect: between(
                            to(Point::new(area.left, area.top)),
                            to(Point::new(area.right, area.bottom)),
                        ),
                        image: Arc::new(paper.hidden(area)),
                        opacity: 1.0,
                        source: None,
                    });
                }
            }
        }
    }

    /// Draws the selection bounding frame / shaft highlight and circular resize handles.
    pub fn draw_selection(
        &self,
        ops: &mut Vec<Op>,
        paper: &Paper,
        scale: f32,
        accent: Rgba,
        on_accent: Rgba,
        active: Option<Handle>,
    ) {
        let to = |p: Point| paper.at(p);
        match &self.shape {
            Shape::Line(a, b) | Shape::Arrow(a, b) | Shape::Marker(a, b) => {
                ops.push(Op::Line {
                    from: to(*a),
                    to: to(*b),
                    width: ((self.width * paper.k) + 6.0 * scale).max(6.0 * scale),
                    color: accent.with_alpha(0.22),
                });
            }
            _ => {
                let b = self.selection_bounds();
                let tl = to(Point::new(b.left, b.top));
                let br = to(Point::new(b.right, b.bottom));
                let r = Rect::new(
                    tl.x.round(),
                    tl.y.round(),
                    (br.x - tl.x).round().max(10.0),
                    (br.y - tl.y).round().max(10.0),
                );
                ops.push(Op::Stroke {
                    rect: r,
                    radius: 2.0 * scale,
                    width: (1.5 * scale).max(1.25),
                    color: accent.with_alpha(0.88),
                });
            }
        }
        for (handle, pos) in self.handles() {
            let is_hot = active == Some(handle);
            let is_edge = matches!(
                handle,
                Handle::North | Handle::South | Handle::East | Handle::West
            );
            let base = if is_edge { 8.0 } else { 10.0 };
            let hs = ((if is_hot { base + 2.5 } else { base }) * scale).round().max(7.0);
            let half = hs * 0.5;
            let c = to(pos);
            let hr = Rect::new(c.x.round() - half, c.y.round() - half, hs, hs);
            let fill = if is_hot {
                accent
            } else {
                Rgba::new(1.0, 1.0, 1.0, 1.0)
            };
            let stroke = if is_hot { on_accent } else { accent };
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
}

/// Rasterizes a freehand highlighter stroke into sparse half-resolution premultiplied BGRA tiles
/// so alpha stays uniform (no double-blending at bends or self-intersections).
fn render_highlight_tiles(
    points: &[Point],
    paper: &Paper,
    width_px: f32,
    color: Rgba,
    out: &mut Vec<Op>,
) {
    if points.is_empty() {
        return;
    }
    let scaled: Vec<Point> = points
        .iter()
        .map(|&p| {
            let sp = paper.at(p);
            Point::new(sp.x * 0.5, sp.y * 0.5)
        })
        .collect();
    let radius = (width_px * 0.25).max(2.0);
    let pad = radius + 2.0;

    let mut tile_segs: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    if scaled.len() == 1 {
        let p = scaled[0];
        let tx0 = ((p.x - pad).floor() as i32).div_euclid(HL_TILE);
        let tx1 = ((p.x + pad).ceil() as i32).div_euclid(HL_TILE);
        let ty0 = ((p.y - pad).floor() as i32).div_euclid(HL_TILE);
        let ty1 = ((p.y + pad).ceil() as i32).div_euclid(HL_TILE);
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                tile_segs.entry((tx, ty)).or_default().push(0);
            }
        }
    } else {
        for (idx, seg) in scaled.windows(2).enumerate() {
            let tx0 = ((seg[0].x.min(seg[1].x) - pad).floor() as i32).div_euclid(HL_TILE);
            let tx1 = ((seg[0].x.max(seg[1].x) + pad).ceil() as i32).div_euclid(HL_TILE);
            let ty0 = ((seg[0].y.min(seg[1].y) - pad).floor() as i32).div_euclid(HL_TILE);
            let ty1 = ((seg[0].y.max(seg[1].y) + pad).ceil() as i32).div_euclid(HL_TILE);
            for ty in ty0..=ty1 {
                for tx in tx0..=tx1 {
                    tile_segs.entry((tx, ty)).or_default().push(idx);
                }
            }
        }
    }

    let mut keys: Vec<(i32, i32)> = tile_segs.keys().copied().collect();
    keys.sort_unstable();

    let r255 = color.r * 255.0;
    let g255 = color.g * 255.0;
    let b255 = color.b * 255.0;
    let single = scaled.len() == 1;

    for (tx, ty) in keys {
        let segs = &tile_segs[&(tx, ty)];
        let tile_x0 = tx * HL_TILE;
        let tile_y0 = ty * HL_TILE;
        let tile_x1 = tile_x0 + HL_TILE;
        let tile_y1 = tile_y0 + HL_TILE;

        let (mut bx0, mut by0, mut bx1, mut by1) = (tile_x1, tile_y1, tile_x0, tile_y0);
        for &idx in segs {
            let (a, b) = if single {
                (scaled[0], scaled[0])
            } else {
                (scaled[idx], scaled[idx + 1])
            };
            bx0 = bx0.min((a.x.min(b.x) - pad).floor() as i32);
            by0 = by0.min((a.y.min(b.y) - pad).floor() as i32);
            bx1 = bx1.max((a.x.max(b.x) + pad).ceil() as i32);
            by1 = by1.max((a.y.max(b.y) + pad).ceil() as i32);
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
                        distance(Point::new(cx, cy), scaled[0])
                    } else {
                        point_segment_distance(Point::new(cx, cy), scaled[idx], scaled[idx + 1])
                    };
                    if d < dist {
                        dist = d;
                    }
                }
                let cov = (radius + 0.75 - dist).clamp(0.0, 1.0);
                if cov > 0.004 {
                    any_lit = true;
                    let a = cov * HIGHLIGHT_ALPHA;
                    let off = row_off + (px * 4) as usize;
                    pixels[off] = (b255 * a).round() as u8;
                    pixels[off + 1] = (g255 * a).round() as u8;
                    pixels[off + 2] = (r255 * a).round() as u8;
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

fn dot(at: Point, width: f32, color: Rgba) -> Op {
    Op::Fill {
        rect: Rect::new(at.x - width / 2.0, at.y - width / 2.0, width, width),
        radius: width / 2.0,
        color,
    }
}

fn luma(c: Rgba) -> f32 {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

pub fn distance(a: Point, b: Point) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}

/// Snaps vector `from -> to` to the nearest 45° increment.
pub fn constrain_angle(from: Point, to: Point) -> Point {
    let long = distance(from, to);
    if long < 1e-4 {
        return to;
    }
    let step = std::f32::consts::FRAC_PI_4;
    let angle = ((to.y - from.y).atan2(to.x - from.x) / step).round() * step;
    Point::new(from.x + long * angle.cos(), from.y + long * angle.sin())
}

/// Shortest Euclidean distance from `p` to segment `a..b`.
pub fn point_segment_distance(p: Point, a: Point, b: Point) -> f32 {
    let abx = b.x - a.x;
    let aby = b.y - a.y;
    let len_sq = abx * abx + aby * aby;
    if len_sq < 1e-8 {
        return distance(p, a);
    }
    let t = (((p.x - a.x) * abx + (p.y - a.y) * aby) / len_sq).clamp(0.0, 1.0);
    distance(p, Point::new(a.x + t * abx, a.y + t * aby))
}

/// Ramer-Douglas-Peucker polyline simplification for freehand strokes.
pub fn simplify_rdp(points: &[Point], epsilon: f32) -> Vec<Point> {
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
        let (a, b) = (points[start], points[end]);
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

fn hit_polyline(points: &[Point], p: Point, threshold: f32) -> bool {
    match points {
        [] => false,
        [only] => distance(p, *only) <= threshold,
        many => many
            .windows(2)
            .any(|seg| point_segment_distance(p, seg[0], seg[1]) <= threshold),
    }
}

fn polyline_bounds(points: &[Point], pad: f32) -> Rect {
    points
        .iter()
        .map(|p| Rect::new(p.x, p.y, 0.0, 0.0))
        .reduce(Rect::union)
        .unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0))
        .inflate(pad)
}

fn resize_rect(
    orig: Rect,
    handle: Handle,
    pointer: Point,
    keep_aspect: bool,
    min_size: f32,
    allow_flip: bool,
) -> Rect {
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
        Handle::West => {
            let (l, r) = clamp_edge(orig.right, pointer.x, -1.0);
            Rect::new(l, orig.top, r - l, orig.height())
        }
        Handle::East => {
            let (l, r) = clamp_edge(orig.left, pointer.x, 1.0);
            Rect::new(l, orig.top, r - l, orig.height())
        }
        Handle::North => {
            let (t, b) = clamp_edge(orig.bottom, pointer.y, -1.0);
            Rect::new(orig.left, t, orig.width(), b - t)
        }
        Handle::South => {
            let (t, b) = clamp_edge(orig.top, pointer.y, 1.0);
            Rect::new(orig.left, t, orig.width(), b - t)
        }
        Handle::NorthWest | Handle::NorthEast | Handle::SouthEast | Handle::SouthWest => {
            let (ax, ay, sx_def, sy_def) = match handle {
                Handle::NorthWest => (orig.right, orig.bottom, -1.0, -1.0),
                Handle::NorthEast => (orig.left, orig.bottom, 1.0, -1.0),
                Handle::SouthEast => (orig.left, orig.top, 1.0, 1.0),
                _ => (orig.right, orig.top, -1.0, 1.0),
            };
            if !keep_aspect {
                let (l, r) = clamp_edge(ax, pointer.x, sx_def);
                let (t, b) = clamp_edge(ay, pointer.y, sy_def);
                return Rect::new(l, t, r - l, b - t);
            }
            let raw_dx = pointer.x - ax;
            let raw_dy = pointer.y - ay;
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
            let ax_mag = if allow_flip { raw_dx.abs() } else { (raw_dx * sx_def).max(0.0) };
            let ay_mag = if allow_flip { raw_dy.abs() } else { (raw_dy * sy_def).max(0.0) };
            let scale = (ax_mag / ow).max(ay_mag / oh).max(min_scale);
            let dx = sx * ow * scale;
            let dy = sy * oh * scale;
            let (l, r) = (ax.min(ax + dx), ax.max(ax + dx));
            let (t, b) = (ay.min(ay + dy), ay.max(ay + dy));
            Rect::new(l, t, r - l, b - t)
        }
        Handle::Start | Handle::End => orig,
    }
}

/// The box two opposite corners make, whichever way round.
pub fn between(a: Point, b: Point) -> Rect {
    Rect::new(a.x.min(b.x), a.y.min(b.y), (a.x - b.x).abs(), (a.y - b.y).abs())
}

/// What a press on the crop frame takes hold of: a direction per axis, both 0 for all of it.
pub type Grip = (i8, i8);

/// The part of the frame `area` within `reach` of `p`. Corners win over sides.
pub fn grip(area: Rect, p: Point, reach: f32) -> Option<Grip> {
    if !area.inflate(reach).contains(p) {
        return None;
    }
    let side = |v: f32, low: f32, high: f32| {
        if (v - low).abs() <= reach && (v - low).abs() <= (v - high).abs() {
            -1
        } else if (v - high).abs() <= reach {
            1
        } else {
            0
        }
    };
    Some((side(p.x, area.left, area.right), side(p.y, area.top, area.bottom)))
}

/// The frame after its grip moved by `dx, dy`: inside the picture, never tiny, and in shape
/// when `ratio` (width over height) asks for one. What is across from the grip stays put.
pub fn drag(start: Rect, (gx, gy): Grip, (dx, dy): (f32, f32), ratio: Option<f32>, (w, h): (f32, f32)) -> Rect {
    const LEAST: f32 = 8.0;
    let mut area = start;
    match (gx, gy) {
        (0, 0) => {
            let dx = dx.clamp(-start.left, (w - start.right).max(-start.left));
            let dy = dy.clamp(-start.top, (h - start.bottom).max(-start.top));
            return start.offset(dx, dy);
        }
        _ => {
            match gx {
                -1 => area.left = (start.left + dx).min(start.right - LEAST).max(0.0),
                1 => area.right = (start.right + dx).max(start.left + LEAST).min(w),
                _ => {}
            }
            match gy {
                -1 => area.top = (start.top + dy).min(start.bottom - LEAST).max(0.0),
                1 => area.bottom = (start.bottom + dy).max(start.top + LEAST).min(h),
                _ => {}
            }
        }
    }
    let Some(ratio) = ratio else { return area };
    let wide = area.width().max(area.height() * ratio);
    let size = match (gx, gy) {
        (_, 0) => (area.width(), area.width() / ratio),
        (0, _) => (area.height() * ratio, area.height()),
        _ => (wide, wide / ratio),
    };
    // How far it can grow with its far side, or its middle, where it is.
    let room = |grip: i8, low: f32, high: f32, limit: f32| match grip {
        -1 => high,
        1 => limit - low,
        _ => ((low + high) / 2.0).min(limit - (low + high) / 2.0) * 2.0,
    };
    let k = (room(gx, start.left, start.right, w) / size.0)
        .min(room(gy, start.top, start.bottom, h) / size.1)
        .min(1.0);
    let (width, height) = (size.0 * k, size.1 * k);
    let from = |grip: i8, low: f32, high: f32, length: f32| match grip {
        -1 => high - length,
        1 => low,
        _ => (low + high - length) / 2.0,
    };
    Rect::new(
        from(gx, start.left, start.right, width),
        from(gy, start.top, start.bottom, height),
        width,
        height,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_mark_is_as_wide_as_its_words() {
        let mut ui = Ui::new().unwrap();
        let mut style = TextStyle::new(VARIABLE, 100.0);
        style.weight = 600;
        for words in ["Hello", "illicit fill", "WWW MMM", "Click here first, then Save", "2026-12-26 (07:48)", "مرحبا بالعالم", "日本語"] {
            let real = ui.text.measure(words, &style).0 / 100.0;
            let thought = text_width(words);
            assert!(thought > real * 0.98 && thought < real * 1.3 + 0.1, "{words}: {thought} for {real}");
        }
    }

    #[test]
    fn shift_keeps_lines_and_boxes_even() {
        let (from, to) = (Point::new(10.0, 10.0), Point::new(110.0, 14.0));
        let mut line = Shape::Arrow(from, from);
        line.extend(to, true);
        assert!(matches!(line, Shape::Arrow(_, end) if (end.y - 10.0).abs() < 0.01 && end.x > 110.0));
        let mut square = Shape::Box(from, from);
        square.extend(Point::new(-20.0, 15.0), true);
        assert_eq!(square, Shape::Box(from, Point::new(-20.0, 40.0)));
    }

    #[test]
    fn resize_handles_flip_aspect_lock_and_shape_conversion_work() {
        let mut box_mark = Mark {
            shape: Shape::Box(Point::new(100.0, 100.0), Point::new(200.0, 160.0)),
            colour: COLOURS[0].1,
            width: 4.0,
            filled: true,
        };
        let orig_b = box_mark.selection_bounds();
        assert_eq!(box_mark.hit_handle(Point::new(200.0, 160.0), 10.0), Some(Handle::SouthEast));
        assert_eq!(box_mark.hit_handle(Point::new(150.0, 100.0), 10.0), Some(Handle::North));

        let locked = Mark::resized_from(&box_mark, orig_b, Handle::SouthEast, Point::new(300.0, 180.0), true);
        assert_eq!(locked.selection_bounds(), Rect::new(100.0, 100.0, 200.0, 120.0));

        let flipped = Mark::resized_from(&box_mark, orig_b, Handle::East, Point::new(40.0, 130.0), false);
        assert_eq!(flipped.selection_bounds(), Rect::new(40.0, 100.0, 60.0, 60.0));

        assert!(box_mark.convert_shape(ShapeKind::Diamond));
        assert_eq!(box_mark.shape_kind(), Some(ShapeKind::Diamond));
        assert!(box_mark.filled);

        assert!(box_mark.convert_shape(ShapeKind::Line));
        assert_eq!(box_mark.shape_kind(), Some(ShapeKind::Line));
        assert!(!box_mark.filled);

        let mut flat = Mark {
            shape: Shape::Line(Point::new(50.0, 200.0), Point::new(250.0, 200.0)),
            colour: COLOURS[4].1,
            width: 4.0,
            filled: false,
        };
        assert!(flat.convert_shape(ShapeKind::Ellipse));
        let b = flat.selection_bounds();
        assert!(b.width() >= 199.0 && b.height() >= 47.0);
    }

    #[test]
    fn rdp_simplification_reduces_collinear_points() {
        let mut pts: Vec<Point> = (0..=80).map(|i| Point::new(i as f32 * 2.0, 10.0)).collect();
        pts.push(Point::new(160.0, 90.0));
        let simplified = simplify_rdp(&pts, 0.75);
        assert!(simplified.len() <= 3);
        assert_eq!(simplified.first(), pts.first());
        assert_eq!(simplified.last(), pts.last());
    }
}
