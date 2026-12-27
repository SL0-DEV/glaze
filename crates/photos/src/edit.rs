//! What an edit is: a list of changes that touches no pixels until it is shown or saved. All
//! places are pixels of the upright, turned, uncropped picture at its full size.
use glaze_app::{
    glaze_ui::{Image, Point, Rect},
    marks::{Mark, between, drawn},
    picture,
};
use std::sync::Arc;

/// Every change made to one picture. Undo keeps earlier copies.
#[derive(Debug, Clone, PartialEq)]
pub struct Changes {
    /// Quarter turns clockwise, after the mirror.
    turns: u8,
    mirror: bool,
    pub crop: Rect,
    pub light: Light,
    pub angle: f32,
    pub marks: Vec<Mark>,
    /// The whole picture, turned.
    pub size: (f32, f32),
}

/// Each from -1 to 1; 0 leaves the picture alone.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Light {
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub warmth: f32,
    pub auto: f32,
}

impl Changes {
    pub fn new((w, h): (u32, u32)) -> Self {
        let size = (w as f32, h as f32);
        Self {
            turns: 0,
            mirror: false,
            crop: Rect::new(0.0, 0.0, size.0, size.1),
            light: Light::default(),
            angle: 0.,
            marks: Vec::new(),
            size,
        }
    }
    /// The whole picture.
    pub fn whole(&self) -> Rect {
        Rect::new(0.0, 0.0, self.size.0, self.size.1)
    }
    /// A quarter turn: clockwise, or back.
    pub fn turn(&mut self, clockwise: bool) {
        let (w, h) = self.size;
        self.turns = (self.turns + if clockwise { 1 } else { 3 }) % 4;
        self.size = (h, w);
        self.place(|p| {
            if clockwise {
                Point::new(h - p.y, p.x)
            } else {
                Point::new(p.y, w - p.x)
            }
        });
    }
    /// Mirrors what is seen, left to right.
    pub fn flip(&mut self) {
        // A mirror over a turn is the opposite turn over a mirror.
        self.turns = (4 - self.turns) % 4;
        self.angle = -self.angle;
        self.mirror = !self.mirror;
        let w = self.size.0;
        self.place(|p| Point::new(w - p.x, p.y));
    }
    fn place(&mut self, to: impl Fn(Point) -> Point) {
        let (a, b) = (
            to(Point::new(self.crop.left, self.crop.top)),
            to(Point::new(self.crop.right, self.crop.bottom)),
        );
        self.crop = between(a, b);
        for mark in &mut self.marks {
            mark.shape.place(&to);
        }
    }
    pub fn same_pixels(&self, other: &Self) -> bool {
        self.angle == other.angle
            && self.turns == other.turns
            && self.mirror == other.mirror
            && self.light == other.light
    }
    pub fn description(&self, old: &Self) -> &'static str {
        if self.angle != old.angle {
            "Straighten"
        } else if self.light != old.light {
            "Light"
        } else if self.turns != old.turns || self.mirror != old.mirror {
            "Turn or mirror"
        } else if self.crop != old.crop {
            "Crop"
        } else {
            "Markup"
        }
    }
    /// Whether [`develop`](Self::develop) would give the picture back as it was.
    pub fn leaves_pixels(&self) -> bool {
        self.angle == 0. && self.turns == 0 && !self.mirror && self.light == Light::default()
    }
    /// The picture's pixels with its light and its turn, at whatever size `image` has.
    pub fn develop(&self, image: &Image) -> Image {
        let mut lit = image.clone();
        self.light.apply(&mut lit);
        let image = turned(&lit, self.turns, self.mirror);
        if self.angle == 0. {
            image
        } else {
            straighten(&image, self.angle)
        }
    }
    /// The finished picture, from the full-size original.
    pub fn finish(&self, original: &Image) -> anyhow::Result<Image> {
        let mut image = self.develop(original);
        if !self.marks.is_empty() {
            image = drawn(Arc::new(image), self.size, &self.marks)?;
        }
        let area = self.crop;
        if area == self.whole() {
            return Ok(image);
        }
        let (x, y) = (area.left.round() as u32, area.top.round() as u32);
        let (w, h) = (area.width().round() as u32, area.height().round() as u32);
        Ok(picture::crop(&image, x, y, w, h))
    }
}

impl Light {
    pub fn values(&mut self) -> [(&'static str, &mut f32); 4] {
        [
            ("Exposure", &mut self.exposure),
            ("Contrast", &mut self.contrast),
            ("Color", &mut self.saturation),
            ("Warmth", &mut self.warmth),
        ]
    }
    // Ignore the extreme 1% of shadows and highlights. Limit the grey-world
    // correction so a warm sunset doesn't lose its colour.
    fn levels(self, image: &Image) -> (f32, f32, f32) {
        if self.auto == 0. {
            return (0., 1., 0.);
        }
        let mut bins = [0usize; 256];
        let (mut n, mut tint) = (0, 0.);
        for p in image
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .step_by((image.pixels.len() / 160_000).max(1))
        {
            if p[3] < 250 {
                continue;
            }
            bins[(p[0] as usize * 29 + p[1] as usize * 150 + p[2] as usize * 77) / 256] += 1;
            tint += p[0] as f32 - p[2] as f32;
            n += 1;
        }
        if n == 0 {
            return (0., 1., 0.);
        }
        let quantile = |target| {
            let mut total = 0;
            bins.iter()
                .position(|count| {
                    total += count;
                    total > target
                })
                .unwrap_or(255) as f32
                / 255.
        };
        let low = quantile(n / 100).min(0.12) * self.auto;
        let high = 1. - (1. - quantile(n - 1 - n / 100).max(0.88)) * self.auto;
        (low, high - low, (tint / n as f32 / 255.).clamp(-0.08, 0.08) * self.auto)
    }
    fn apply(self, image: &mut Image) {
        if self == Self::default() {
            return;
        }
        let (floor, span, correction) = self.levels(image);
        let gain = 2f32.powf(self.exposure);
        let table = |tint: f32| -> [f32; 256] {
            std::array::from_fn(|v| {
                let value = (v as f32 / 255.0 - floor) / span * gain * tint;
                (value - 0.5) * (1.0 + self.contrast * 0.8) + 0.5
            })
        };
        let warm = self.warmth * 0.18 + correction;
        let (blue, green, red) = (table(1.0 - warm), table(1.0), table(1.0 + warm));
        let colour = 1.0 + self.saturation;
        for pixel in image.pixels.as_chunks_mut::<4>().0 {
            let alpha = u32::from(pixel[3]);
            if alpha == 0 {
                continue;
            }
            // Pixels are premultiplied; light works on the colour itself.
            let plain = |v: u8| {
                if alpha == 255 {
                    v.into()
                } else {
                    (u32::from(v) * 255 / alpha).min(255) as usize
                }
            };
            let (b, g, r) = (blue[plain(pixel[0])], green[plain(pixel[1])], red[plain(pixel[2])]);
            let grey = 0.114 * b + 0.587 * g + 0.299 * r;
            for (channel, value) in pixel.iter_mut().zip([b, g, r]) {
                let value = (grey + (value - grey) * colour).clamp(0.0, 1.0);
                *channel = (value * alpha as f32 + 0.5) as u8;
            }
        }
    }
}

/// Mirrors, then turns clockwise by quarters.
// Inverse-map the destination, zooming enough to keep all four corners
// inside the source. Interpolate premultiplied channels, including alpha.
fn straighten(src: &Image, degrees: f32) -> Image {
    let (w, h) = (src.width as usize, src.height as usize);
    let (x0, y0) = ((w - 1) as f32 * 0.5, (h - 1) as f32 * 0.5);
    let (sin, cos) = degrees.to_radians().sin_cos();
    let scale = cos + sin.abs() * (w.max(h) as f32 / w.min(h) as f32);
    let (s, c) = (sin / scale, cos / scale);
    let mut out = src.clone();
    let pixels = src.pixels.as_chunks::<4>().0;
    for (i, dest) in out.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (dx, dy) = ((i % w) as f32 - x0, (i / w) as f32 - y0);
        let x = (x0 + dx * c + dy * s).clamp(0., 2. * x0);
        let y = (y0 + dy * c - dx * s).clamp(0., 2. * y0);
        let (a, b) = (x as usize, y as usize);
        let (r, t) = ((a + 1).min(w - 1), (b + 1).min(h - 1));
        let (fx, fy) = (x - a as f32, y - b as f32);
        for (ch, v) in dest.iter_mut().enumerate() {
            let sample = |row: usize| pixels[row * w + a][ch] as f32 * (1. - fx) + pixels[row * w + r][ch] as f32 * fx;
            *v = (sample(b) * (1. - fy) + sample(t) * fy + 0.5) as u8;
        }
    }
    out
}

fn turned(image: &Image, turns: u8, mirror: bool) -> Image {
    if turns == 0 && !mirror {
        return image.clone();
    }
    let (w, h) = (image.width as usize, image.height as usize);
    let (width, height) = if turns % 2 == 1 { (h, w) } else { (w, h) };
    let from = image.pixels.as_chunks::<4>().0;
    let mut pixels = Vec::with_capacity(image.pixels.len());
    for y in 0..height {
        for x in 0..width {
            // Where this pixel was before the turn, then before the mirror.
            let (sx, sy) = match turns {
                0 => (x, y),
                1 => (y, h - 1 - x),
                2 => (w - 1 - x, h - 1 - y),
                _ => (w - 1 - y, x),
            };
            let sx = if mirror { w - 1 - sx } else { sx };
            pixels.extend_from_slice(&from[sy * w + sx]);
        }
    }
    Image {
        width: width as u32,
        height: height as u32,
        pixels,
    }
}

/// The largest area of that shape around the middle of `area`, inside the picture.
pub fn shaped(area: Rect, ratio: f32, (w, h): (f32, f32)) -> Rect {
    let (width, height) = if w / h > ratio { (h * ratio, h) } else { (w, w / ratio) };
    let middle = area.center();
    let x = (middle.x - width / 2.0).clamp(0.0, w - width);
    let y = (middle.y - height / 2.0).clamp(0.0, h - height);
    Rect::new(x, y, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glaze_app::{
        glaze_ui::Rgba,
        marks::{Shape, drag, grip},
    };

    const RED: Rgba = Rgba::new(1.0, 0.0, 0.0, 1.0);

    /// 4 x 2, every pixel its own shade.
    #[test]
    fn straighten_keeps_the_centre_and_auto_handles_transparency() {
        let mut source = Image {
            width: 9,
            height: 5,
            pixels: [120, 90, 80, 255].repeat(45),
        };
        source.pixels[22 * 4] = 200;
        let turned = straighten(&source, 12.);
        assert_eq!(turned.pixels[22 * 4], 200);
        assert!(turned.pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        source.pixels[0..4].fill(0);
        Light {
            auto: 1.,
            ..Light::default()
        }
        .apply(&mut source);
        assert_eq!(&source.pixels[..4], &[0; 4]);
    }

    fn sample() -> Image {
        Image {
            width: 4,
            height: 2,
            pixels: (0..8u8).flat_map(|i| [i * 20, i * 20, i * 20, 255]).collect(),
        }
    }
    fn shade(image: &Image, x: u32, y: u32) -> u8 {
        image.pixel(x, y)[0] / 20
    }

    #[test]
    fn marks_and_crops_stay_on_what_they_were_put_on_through_turns_and_mirrors() {
        let image = sample();
        let mut changes = Changes::new((4, 2));
        // On the shade 6 pixel, at (2, 1).
        changes.marks.push(Mark {
            shape: Shape::Pen(vec![Point::new(2.5, 1.5)]),
            colour: RED,
            width: 1.0,
            filled: false,
        });
        changes.crop = Rect::new(2.0, 1.0, 1.0, 1.0);
        type Step = fn(&mut Changes);
        let steps: [Step; 6] = [
            |c| c.turn(true),
            Changes::flip,
            |c| c.turn(true),
            |c| c.turn(false),
            Changes::flip,
            |c| c.turn(true),
        ];
        for (i, step) in steps.into_iter().enumerate() {
            step(&mut changes);
            let seen = changes.develop(&image);
            assert_eq!((seen.width as f32, seen.height as f32), changes.size, "step {i}");
            let Shape::Pen(points) = &changes.marks[0].shape else {
                unreachable!()
            };
            assert_eq!(shade(&seen, points[0].x as u32, points[0].y as u32), 6, "step {i}");
            assert_eq!(
                shade(&seen, changes.crop.left as u32, changes.crop.top as u32),
                6,
                "step {i}"
            );
        }
    }

    #[test]
    fn a_crop_frame_keeps_its_shape_and_stays_inside_the_picture() {
        let size = (400.0, 300.0);
        let start = Rect::new(100.0, 100.0, 100.0, 100.0);
        assert_eq!(
            drag(start, (1, 1), (50.0, 20.0), None, size),
            Rect::new(100.0, 100.0, 150.0, 120.0)
        );
        assert_eq!(
            drag(start, (0, 0), (900.0, -900.0), None, size),
            Rect::new(300.0, 0.0, 100.0, 100.0)
        );
        for grip in [(1, 1), (-1, -1), (1, 0), (0, 1), (-1, 1), (0, -1)] {
            for by in [(900.0, 900.0), (-900.0, -900.0), (13.0, -40.0)] {
                for ratio in [None, Some(1.5), Some(0.5)] {
                    let area = drag(start, grip, by, ratio, size);
                    assert!(area.left >= -0.01 && area.top >= -0.01, "{grip:?} {by:?} {area:?}");
                    assert!(
                        area.right <= 400.01 && area.bottom <= 300.01,
                        "{grip:?} {by:?} {area:?}"
                    );
                    assert!(area.width() > 0.0 && area.height() > 0.0);
                    if let Some(ratio) = ratio {
                        assert!((area.width() / area.height() - ratio).abs() < 0.01, "{area:?}");
                    }
                }
            }
        }
        assert_eq!(shaped(start, 1.0, size), Rect::new(0.0, 0.0, 300.0, 300.0));
        assert_eq!(grip(start, Point::new(103.0, 97.0), 8.0), Some((-1, -1)));
        assert_eq!(grip(start, Point::new(150.0, 150.0), 8.0), Some((0, 0)));
        assert_eq!(grip(start, Point::new(10.0, 150.0), 8.0), None);
    }

    #[test]
    fn a_saved_edit_has_its_marks_its_light_and_only_the_cropped_part() -> anyhow::Result<()> {
        let grey = Image {
            width: 80,
            height: 40,
            pixels: [120, 120, 120, 255].repeat(80 * 40),
        };
        let mut changes = Changes::new((80, 40));
        changes.light.exposure = 0.5;
        changes.marks.push(Mark {
            shape: Shape::Marker(Point::new(0.0, 20.0), Point::new(80.0, 20.0)),
            colour: RED,
            width: 2.0,
            filled: false,
        });
        changes.crop = Rect::new(10.0, 10.0, 40.0, 20.0);
        let done = changes.finish(&grey)?;
        assert_eq!((done.width, done.height), (40, 20));
        let (plain, marked) = (done.pixel(5, 1), done.pixel(5, 10));
        assert!(plain[0] > 150 && plain[0] == plain[2], "{plain:?}");
        assert!(marked[2] > marked[0] + 40, "{marked:?}");
        Ok(())
    }

    #[test]
    fn a_blur_leaves_nothing_of_fine_detail() -> anyhow::Result<()> {
        // One-pixel stripes, as small text is.
        let stripes = Image {
            width: 120,
            height: 60,
            pixels: (0..120 * 60)
                .flat_map(|i| {
                    let v = if i % 2 == 0 { 0 } else { 255 };
                    [v, v, v, 255]
                })
                .collect(),
        };
        let mut changes = Changes::new((120, 60));
        let area = (Point::new(110.0, 50.0), Point::new(10.0, 10.0));
        changes.marks.push(Mark {
            shape: Shape::Blur(area.0, area.1),
            colour: RED,
            width: 2.0,
            filled: false,
        });
        let done = changes.finish(&stripes)?;
        let inside: Vec<u8> = (20..100).map(|x| done.pixel(x, 30)[1]).collect();
        let spread = inside.iter().max().unwrap() - inside.iter().min().unwrap();
        assert!(spread < 24, "{spread}");
        assert_eq!(done.pixel(0, 30)[1], 0);
        Ok(())
    }
}
