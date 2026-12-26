//! How things move here: a spring that never swings over, and keeps its speed when it gets another
//! goal on the way.

use std::time::Instant;

use glaze_config::tiling::Rect;

/// The spring's stiffness, for a mass of 1.
const STIFFNESS: f64 = 800.0;

#[derive(Debug, Clone, Copy)]
pub struct Glide {
    from: [f64; 4],
    /// In px a second, when it left.
    speed: [f64; 4],
    to: [f64; 4],
    pub left: Instant,
}

impl Glide {
    /// It rests there.
    pub fn at(rect: Rect, now: Instant) -> Self {
        Self { from: parts(rect), speed: [0.0; 4], to: parts(rect), left: now }
    }

    /// The same one, on its way to another place from `now` on.
    pub fn on_to(self, to: Rect, now: Instant) -> Self {
        let (from, speed) = self.is(now);
        Self { from, speed, to: parts(to), left: now }
    }

    /// Where it is, and how fast.
    fn is(&self, now: Instant) -> ([f64; 4], [f64; 4]) {
        let t = now.saturating_duration_since(self.left).as_secs_f64();
        let pull = STIFFNESS.sqrt();
        let rest = (-pull * t).exp();
        let one = |i: usize| {
            let off = self.from[i] - self.to[i];
            let push = self.speed[i] + pull * off;
            (self.to[i] + (off + push * t) * rest, (push - pull * (off + push * t)) * rest)
        };
        let all = [0, 1, 2, 3].map(one);
        (all.map(|(at, _)| at), all.map(|(_, speed)| speed))
    }

    pub fn rect(&self, now: Instant) -> Rect {
        let [x, y, w, h] = self.is(now).0;
        Rect { x, y, w: w.max(1.0), h: h.max(1.0) }
    }

    pub fn goal(&self) -> Rect {
        let [x, y, w, h] = self.to;
        Rect { x, y, w, h }
    }

    /// Everything it passes. Its size is never over the larger of the two for long.
    pub fn path(&self) -> Rect {
        let [a, b] = [self.from, self.to];
        let (x, y) = (a[0].min(b[0]), a[1].min(b[1]));
        Rect { x, y, w: (a[0] + a[2]).max(b[0] + b[2]) - x, h: (a[1] + a[3]).max(b[1] + b[3]) - y }
    }

    pub fn is_there(&self, now: Instant) -> bool {
        self.is(now).0.iter().zip(self.to).all(|(at, to)| (at - to).abs() < 0.5)
    }
}

fn parts(r: Rect) -> [f64; 4] {
    [r.x, r.y, r.w, r.h]
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const fn at(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn it_glides_to_its_place_and_keeps_its_speed_on_the_way_to_another() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let first = Glide::at(at(0.0, 0.0, 100.0, 100.0), start).on_to(at(1000.0, 0.0, 100.0, 100.0), start);
        let xs: Vec<f64> = (0..50).map(|i| first.rect(after(i * 10)).x).collect();
        assert!(xs.windows(2).all(|x| x[1] >= x[0]) && xs[49] <= 1000.0 && first.is_there(after(490)));
        let (was, speed) = first.is(after(60));
        let second = first.on_to(at(2000.0, 0.0, 100.0, 100.0), after(60));
        let (is, still) = second.is(after(60));
        assert!((was[0] - is[0]).abs() < 1e-6 && (speed[0] - still[0]).abs() < 1e-6 && speed[0] > 1000.0);
        assert!((second.rect(after(700)).x - 2000.0).abs() < 0.5);
    }
}
