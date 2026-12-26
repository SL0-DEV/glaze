//! Finds the lines of text in a picture: a model says how likely each spot is text, and what
//! hangs together is a line (Differentiable Binarization, as PP-OCR uses it).
use crate::Picture;

/// A line of text on the picture, in its pixels: a box, turned by `angle` about its middle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub angle: f32,
}

impl Line {
    /// The upright box round a part of it, `from..to` along it.
    pub fn part(&self, from: f32, to: f32) -> [f32; 4] {
        let (sin, cos) = self.angle.sin_cos();
        let (mut l, mut t, mut r, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (u, v) in [(from, 0.0), (to, 0.0), (from, self.h), (to, self.h)] {
            let (u, v) = (u - self.w / 2.0, v - self.h / 2.0);
            let (x, y) = (self.x + u * cos - v * sin, self.y + u * sin + v * cos);
            (l, t, r, b) = (l.min(x), t.min(y), r.max(x), b.max(y));
        }
        [l, t, r, b]
    }
}

/// A spot this likely is part of a line.
const LIKELY: f32 = 0.2;
/// A line has to be this likely as a whole.
const SURE: f32 = 0.45;
/// The model marks the middle of a line; the line reaches this much further.
const REACH: f32 = 1.4;

/// What one line is made of so far: sums over its spots.
#[derive(Clone, Copy, Default)]
struct Sums {
    n: f64,
    likely: f64,
    x: f64,
    y: f64,
    xx: f64,
    yy: f64,
    xy: f64,
}

struct Run {
    y: usize,
    from: usize,
    to: usize,
    part: usize,
}

/// The lines in `map`, how likely each spot of a `w` × `h` grid is text, `scale` pixels of the
/// picture a spot.
pub fn lines(map: &[f32], w: usize, h: usize, scale: (f32, f32)) -> Vec<Line> {
    let mut runs: Vec<Run> = Vec::new();
    // Each run's group, by its first run.
    let mut group: Vec<usize> = Vec::new();
    fn root(group: &mut [usize], mut n: usize) -> usize {
        while group[n] != n {
            group[n] = group[group[n]];
            n = group[n];
        }
        n
    }
    let mut above = 0..0;
    for y in 0..h {
        let row = &map[y * w..][..w];
        let first = runs.len();
        let mut x = 0;
        while x < w {
            if row[x] <= LIKELY {
                x += 1;
                continue;
            }
            let from = x;
            while x < w && row[x] > LIKELY {
                x += 1;
            }
            let part = runs.len();
            group.push(part);
            for n in above.clone() {
                if runs[n].from < x && from < runs[n].to {
                    let (a, b) = (root(&mut group, n), root(&mut group, part));
                    let (a, b) = (a.min(b), a.max(b));
                    group[b] = a;
                }
            }
            runs.push(Run { y, from, to: x, part });
        }
        above = first..runs.len();
    }
    let mut sums = vec![Sums::default(); runs.len()];
    for run in &mut runs {
        run.part = root(&mut group, run.part);
        let s = &mut sums[run.part];
        let y = run.y as f64;
        for x in run.from..run.to {
            let likely = f64::from(map[run.y * w + x]);
            let x = x as f64;
            s.n += 1.0;
            s.likely += likely;
            s.x += x;
            s.y += y;
            s.xx += x * x;
            s.yy += y * y;
            s.xy += x * y;
        }
    }
    // How far each reaches along its own direction and across it.
    let turned: Vec<Option<(f64, f64, f32)>> = sums.iter().map(turned).collect();
    let mut reach = vec![[f64::MAX, f64::MAX, f64::MIN, f64::MIN]; runs.len()];
    for run in &runs {
        let Some((cx, cy, angle)) = turned[run.part] else { continue };
        let (sin, cos) = f64::from(angle).sin_cos();
        let r = &mut reach[run.part];
        for (x, y) in [(run.from, run.y), (run.to, run.y), (run.from, run.y + 1), (run.to, run.y + 1)] {
            let (dx, dy) = (x as f64 - cx, y as f64 - cy);
            let (u, v) = (dx * cos + dy * sin, dy * cos - dx * sin);
            *r = [r[0].min(u), r[1].min(v), r[2].max(u), r[3].max(v)];
        }
    }
    turned
        .into_iter()
        .zip(reach)
        .filter_map(|(turned, [l, t, r, b])| {
            let (cx, cy, angle) = turned?;
            let (lw, lh) = (r - l, b - t);
            if lw.min(lh) < 3.0 {
                return None;
            }
            let grow = lw * lh * f64::from(REACH) / (2.0 * (lw + lh));
            let (sin, cos) = f64::from(angle).sin_cos();
            let (u, v) = ((l + r) / 2.0, (t + b) / 2.0);
            let (kx, ky) = scale;
            Some(Line {
                x: (cx + u * cos - v * sin) as f32 * kx,
                y: (cy + u * sin + v * cos) as f32 * ky,
                w: (lw + 2.0 * grow) as f32 * kx,
                h: (lh + 2.0 * grow) as f32 * ky,
                angle,
            })
        })
        .collect()
}

/// The middle and the turn of what these are the sums of; `None` when it is no line.
fn turned(s: &Sums) -> Option<(f64, f64, f32)> {
    if s.n < 12.0 || s.likely / s.n < f64::from(SURE) {
        return None;
    }
    let (x, y) = (s.x / s.n, s.y / s.n);
    let (xx, yy, xy) = (s.xx / s.n - x * x, s.yy / s.n - y * y, s.xy / s.n - x * y);
    let angle = 0.5 * (2.0 * xy).atan2(xx - yy);
    // Text on a screen is level, and a short word has no direction to tell.
    let long = xx.max(yy) > 9.0 * xx.min(yy);
    let level = angle.abs() < 0.006 || angle.abs() > 0.7;
    Some((x, y, if long && !level { angle as f32 } else { 0.0 }))
}

/// The picture for the model that finds lines: `w` × `h`, blue first, brought round zero.
pub fn input(picture: &Picture, w: usize, h: usize) -> Vec<f32> {
    const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
    const SPREAD: [f32; 3] = [0.229, 0.224, 0.225];
    let mut out = vec![0.0; 3 * w * h];
    let (kx, ky) = (picture.width as f32 / w as f32, picture.height as f32 / h as f32);
    // Each thread fills a band of rows, of all three colours.
    let band = h.div_ceil(std::thread::available_parallelism().map_or(1, |n| n.get().min(8)));
    let (blue, rest) = out.split_at_mut(w * h);
    let (green, red) = rest.split_at_mut(w * h);
    let bands = blue.chunks_mut(w * band).zip(green.chunks_mut(w * band)).zip(red.chunks_mut(w * band));
    std::thread::scope(|scope| {
        for (n, ((blue, green), red)) in bands.enumerate() {
            scope.spawn(move || {
                for at in 0..blue.len() {
                    let (x, y) = (at % w, n * band + at / w);
                    let pixel = picture.around((x as f32 + 0.5) * kx, (y as f32 + 0.5) * ky, kx.max(ky));
                    let v = |c: usize| (pixel[c] / 255.0 - MEAN[c]) / SPREAD[c];
                    (blue[at], green[at], red[at]) = (v(0), v(1), v(2));
                }
            });
        }
    });
    out
}

/// A line cut out and laid level, `h` high, for the model that reads it.
pub fn cut(picture: &Picture, line: &Line, w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0.0; 3 * w * h];
    let (kx, ky) = (line.w / w as f32, line.h / h as f32);
    let (sin, cos) = line.angle.sin_cos();
    for y in 0..h {
        for x in 0..w {
            let (u, v) = ((x as f32 + 0.5) * kx - line.w / 2.0, (y as f32 + 0.5) * ky - line.h / 2.0);
            let pixel = picture.around(line.x + u * cos - v * sin, line.y + u * sin + v * cos, kx.max(ky));
            for (c, v) in pixel.into_iter().enumerate() {
                out[(c * h + y) * w + x] = v / 127.5 - 1.0;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A map with a bar in it, `turn` radians off level.
    fn map(w: usize, h: usize, bar: (f32, f32, f32, f32), turn: f32) -> Vec<f32> {
        let (cx, cy, bw, bh) = bar;
        let (sin, cos) = turn.sin_cos();
        (0..w * h)
            .map(|i| {
                let (dx, dy) = ((i % w) as f32 + 0.5 - cx, (i / w) as f32 + 0.5 - cy);
                let inside = (dx * cos + dy * sin).abs() < bw / 2.0 && (dy * cos - dx * sin).abs() < bh / 2.0;
                f32::from(u8::from(inside))
            })
            .collect()
    }

    #[test]
    fn a_line_is_found_where_it_is_with_some_room_around_and_as_it_is_turned() {
        let [line] = lines(&map(200, 60, (100.0, 30.0, 120.0, 10.0), 0.0), 200, 60, (2.0, 2.0))[..] else { panic!() };
        assert_eq!((line.x.round(), line.y.round(), line.angle), (200.0, 60.0, 0.0));
        assert!((line.h - 2.0 * (10.0 + 12.9)).abs() < 1.0 && line.w > 240.0, "{line:?}");
        let [line] = lines(&map(200, 80, (100.0, 40.0, 150.0, 10.0), 0.1), 200, 80, (1.0, 1.0))[..] else { panic!() };
        assert!((line.angle - 0.1).abs() < 0.01 && (line.x - 100.0).abs() < 1.0, "{line:?}");
        // Its first half, as an upright box: to the left, and higher than its end.
        let [l, t, r, b] = line.part(0.0, line.w / 2.0);
        assert!(l < 30.0 && r < 105.0 && t < 30.0 && b < 55.0, "{:?}", [l, t, r, b]);
    }

    #[test]
    fn specks_and_unsure_spots_are_no_lines() {
        assert!(lines(&map(60, 60, (30.0, 30.0, 3.0, 2.0), 0.0), 60, 60, (1.0, 1.0)).is_empty());
        let faint: Vec<f32> = map(60, 60, (30.0, 30.0, 40.0, 8.0), 0.0).iter().map(|v| v * 0.3).collect();
        assert!(lines(&faint, 60, 60, (1.0, 1.0)).is_empty());
    }
}
