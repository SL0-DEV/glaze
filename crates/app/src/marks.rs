//! Marks on a picture, as the photo editor and Capture draw them: arrows, boxes, words, covers.
//! They are a list that touches no pixels until [`drawn`]; their places are the picture's own
//! pixels.
use crate::picture;
use glaze_ui::{DisplayList, Image, Op, Point, Rect, Rgba, TextStyle, Ui, VARIABLE, render};
use std::sync::Arc;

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

#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Pen(Vec<Point>),
    Marker(Point, Point),
    Arrow(Point, Point),
    Box(Point, Point),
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
    let mut list = DisplayList::default();
    list.ops.push(Op::Image {
        rect: Rect::new(0.0, 0.0, full.0, full.1),
        image: picture.clone(),
        opacity: 1.0,
        source: None,
    });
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
        let shrunk = self.picture.width as f32 / self.full.0;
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
            Self::Pen(points) => points.iter_mut().collect(),
            Self::Step(at, _) | Self::Text(at, _) => vec![at],
            Self::Marker(a, b) | Self::Arrow(a, b) | Self::Box(a, b) | Self::Cover(a, b) | Self::Blur(a, b) => {
                vec![a, b]
            }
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
    /// The pointer moved on while drawing: a pen adds a point, the rest move their far end. With
    /// `even` (Shift), lines go in steps of 45° and boxes are square.
    pub fn extend(&mut self, to: Point, even: bool) {
        let to = match self {
            Self::Marker(from, _) | Self::Arrow(from, _) if even => {
                let step = std::f32::consts::FRAC_PI_4;
                let angle = ((to.y - from.y).atan2(to.x - from.x) / step).round() * step;
                let long = distance(*from, to);
                Point::new(from.x + long * angle.cos(), from.y + long * angle.sin())
            }
            Self::Box(from, _) | Self::Cover(from, _) | Self::Blur(from, _) if even => {
                let (x, y) = (to.x - from.x, to.y - from.y);
                let side = x.abs().max(y.abs());
                Point::new(from.x + side.copysign(x), from.y + side.copysign(y))
            }
            _ => to,
        };
        match self {
            Self::Pen(points) => {
                if points.last().is_none_or(|last| distance(*last, to) >= 1.0) {
                    points.push(to);
                }
            }
            Self::Step(..) | Self::Text(..) => {}
            Self::Marker(_, end)
            | Self::Arrow(_, end)
            | Self::Box(_, end)
            | Self::Cover(_, end)
            | Self::Blur(_, end) => *end = to,
        }
    }
}

impl Mark {
    /// Whether it is too small to have been meant: a click, and the hand that shook with it.
    pub fn is_speck(&self) -> bool {
        match &self.shape {
            Shape::Step(..) | Shape::Pen(_) => false,
            Shape::Text(_, text) => text.trim().is_empty(),
            Shape::Marker(a, b) | Shape::Arrow(a, b) | Shape::Box(a, b) | Shape::Cover(a, b) | Shape::Blur(a, b) => {
                distance(*a, *b) < self.width * 3.0
            }
        }
    }
    pub fn text_size(&self) -> f32 {
        self.width * 9.0
    }
    /// The box around it, for picking it up again. Text needs its measured width.
    pub fn bounds(&self) -> Rect {
        let around = |a: &Point, b: &Point| between(*a, *b).inflate(self.width);
        match &self.shape {
            Shape::Pen(points) => points
                .iter()
                .map(|p| Rect::new(p.x, p.y, 0.0, 0.0))
                .reduce(Rect::union)
                .unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0))
                .inflate(self.width),
            Shape::Step(at, _) => Rect::new(at.x, at.y, 0., 0.).inflate(self.text_size() * 0.9),
            Shape::Text(at, text) => {
                let size = self.text_size();
                Rect::new(
                    at.x,
                    at.y,
                    size * (text_width(text) + 0.56),
                    size * 1.6,
                )
            }
            Shape::Marker(a, b) | Shape::Arrow(a, b) | Shape::Box(a, b) | Shape::Cover(a, b) | Shape::Blur(a, b) => {
                around(a, b)
            }
        }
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
            Shape::Marker(a, b) => ops.push(Op::Line {
                from: to(*a),
                to: to(*b),
                width: width * 4.0,
                color: color.with_alpha(0.38),
            }),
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
            Shape::Box(a, b) => ops.push(Op::Stroke {
                rect: between(to(*a), to(*b)),
                radius: width * 1.5,
                width,
                color,
            }),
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
