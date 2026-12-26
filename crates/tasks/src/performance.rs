use crate::{
    app::{App, Prompt},
    glaze::Reading,
    hardware,
    kernel::{Fix, Kernel},
    rows::Page,
    sample::{Device, Id, Kind, Sample, Task},
    slow,
};
use glaze_app::{
    files::size,
    glaze_ui::{
        Op, Point, Rect, Rgba, Role, TextRole, Theme,
        el::{self, Align, Axis, El, Paint, TextAlign, col, icon, row, text, token},
        icons::Icon,
    },
    kit::{Button, ButtonKind},
    parts,
};
use glaze_desktop::usage_record::{EVERY, Points, Record};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet, VecDeque},
    rc::Rc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub fn percent(v: Option<f64>) -> String {
    v.map_or_else(|| "—".into(), |n| format!("{n:.1}%"))
}
pub fn percent_int(v: Option<f64>) -> String {
    v.map_or_else(|| "—".into(), |n| format!("{n:.0}%"))
}
pub fn rate(v: Option<f64>) -> String {
    v.map_or_else(
        || "—".into(),
        |n| {
            let b = n.max(0.) as u64;
            if b < 1024 {
                format!("{b} B/s")
            } else {
                format!("{}/s", size(b))
            }
        },
    )
}
pub fn uptime_hms(seconds: u64) -> String {
    let d = seconds / 86_400;
    let h = (seconds / 3_600) % 24;
    let m = (seconds / 60) % 60;
    let s = seconds % 60;
    format!("{d}:{h:02}:{m:02}:{s:02}")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeviceColor {
    Cpu,
    Memory,
    Disk,
    Network,
    Gpu,
}

fn srgb_channel(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}
fn luminance(c: Rgba) -> f32 {
    0.2126 * srgb_channel(c.r) + 0.7152 * srgb_channel(c.g) + 0.0722 * srgb_channel(c.b)
}
fn contrast(a: Rgba, b: Rgba) -> f32 {
    let (l1, l2) = (luminance(a), luminance(b));
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}
fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    Rgba::new(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        1.0,
    )
}
fn readable_over(mut color: Rgba, bg: Rgba, dark: bool) -> Rgba {
    let target = if dark {
        Rgba::new(1.0, 1.0, 1.0, 1.0)
    } else {
        Rgba::new(0.05, 0.05, 0.08, 1.0)
    };
    for _ in 0..12 {
        if contrast(color, bg) >= 3.6 {
            return color;
        }
        color = mix(color, target, 0.14);
    }
    color
}

/// One readable colour per kind of device, derived from the active theme's palette.
pub fn device_color(theme: &Theme, kind: DeviceColor) -> Rgba {
    if theme.color.monochrome {
        return theme.color.label;
    }
    let c = &theme.color;
    let raw = match kind {
        DeviceColor::Cpu => c.accent,
        DeviceColor::Disk => c.success,
        DeviceColor::Network => c.warning,
        DeviceColor::Memory => {
            // Violet/purple derived from the theme's accent and destructive tones.
            Rgba::new(
                (c.accent.r * 0.35 + c.destructive.r * 0.62).clamp(0.0, 1.0),
                (c.accent.g * 0.30 + c.destructive.g * 0.18).clamp(0.0, 1.0),
                (c.accent.b * 0.72 + c.destructive.b * 0.38).clamp(0.0, 1.0),
                1.0,
            )
        }
        DeviceColor::Gpu => {
            // Cool cyan/teal derived from the theme's accent and success tones.
            Rgba::new(
                (c.accent.r * 0.18 + c.success.r * 0.16).clamp(0.0, 1.0),
                (c.accent.g * 0.50 + c.success.g * 0.56).clamp(0.0, 1.0),
                (c.accent.b * 0.66 + c.success.b * 0.44).clamp(0.0, 1.0),
                1.0,
            )
        }
    };
    readable_over(raw, c.surface, theme.dark())
}

#[derive(Clone, Copy)]
enum GraphStyle {
    Mini,
    Large,
    SmallWindow,
}

pub struct Program {
    pub id: Id,
    pub name: String,
    ended: Cell<Option<u64>>,
}
impl Program {
    pub fn status(&self, now: u64) -> String {
        match self.ended.get().map(|at| now.saturating_sub(at)) {
            None => format!("PID {}", self.id.0),
            Some(n) if n < 60 => format!("Ended {n} s ago"),
            Some(n) => format!("Ended {} min ago", n / 60),
        }
    }
}

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
/// The three busiest programs by processor, memory, disk and network, and graphics.
type Top = [[Option<(Rc<Program>, f32)>; 3]; 4];
struct Moment {
    at: u64,
    /// How many samples it averages.
    of: u32,
    /// `None` for what `glaze-core` recorded while Task Manager wasn't open.
    top: Option<Box<Top>>,
}
impl Moment {
    /// Seconds to a neighbor that still belongs to the same line; past them something is missing.
    fn reach(&self) -> u64 {
        3 * u64::from(self.of).max(EVERY)
    }
}
/// What the graphs show: this window's samples, and before and between them what `glaze-core`
/// recorded since sign-in. The last hour is kept point by point, the rest of the day by minute.
#[derive(Default)]
pub struct History {
    lines: HashMap<String, VecDeque<f32>>,
    frames: VecDeque<Moment>,
    live: HashMap<Id, Rc<Program>>,
    pub range: usize,
    pub cursor: Option<u64>,
    pub pinned: bool,
}
const SECONDS: [u64; 4] = [60, 300, 900, HOUR];
const RANGE_LABELS: [&str; 4] = ["60 seconds", "5 minutes", "15 minutes", "1 hour"];
/// The ranges as the header's switch names them; the last one is everything there is.
pub const RANGES: [&str; 5] = ["60 s", "5 m", "15 m", "1 h", "All"];

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl History {
    pub fn push(&mut self, s: &Sample) {
        self.record(s, now());
    }
    pub fn record(&mut self, s: &Sample, at: u64) {
        let local = Reading::from(s, &[]);
        let mem_pct = (s.physical > 0).then_some(100. - 100. * s.free as f64 / s.physical as f64);

        while self.frames.back().is_some_and(|f| f.at >= at) {
            self.frames.pop_back();
            for line in self.lines.values_mut() {
                line.pop_back();
            }
        }
        while self.frames.front().is_some_and(|f| at - f.at >= DAY) {
            self.frames.pop_front();
            for line in self.lines.values_mut() {
                line.pop_front();
            }
        }
        // Past an hour, one point a minute is enough.
        let mut old = self.frames.partition_point(|f| at - f.at >= HOUR);
        while old >= 2 && self.frames[old - 1].at / 60 == self.frames[old - 2].at / 60 {
            old -= 1;
            self.fold(old);
        }
        // A cold sampler has no rate counters yet. Preserve graphs over a minimize or pause.
        for line in self.lines.values_mut() {
            line.push_back(-1.);
        }
        let len = self.frames.len() + 1;
        let mut set = |key: &str, value: Option<f64>| {
            if let Some(line) = self.lines.get_mut(key) {
                *line.back_mut().unwrap() = value.unwrap_or(-1.) as f32;
            } else {
                let mut line = VecDeque::from(vec![-1.; len]);
                *line.back_mut().unwrap() = value.unwrap_or(-1.) as f32;
                self.lines.insert(key.to_string(), line);
            }
        };
        set("CPU", s.cpu);
        set("Memory", mem_pct);
        set("Glaze CPU", Some(local.cpu));
        set("Resident", Some(local.resident as f64));
        for d in &s.devices {
            match d.kind {
                Kind::Disk => {
                    let v = d.active.unwrap_or_else(|| (d.value / 1e6).min(100.));
                    set(&d.name, Some(v));
                }
                Kind::Network => {
                    set(&d.name, Some(d.read));
                    let send_key = format!("send:{}", d.name);
                    set(&send_key, Some(d.write));
                }
                Kind::Gpu => {
                    set(&d.name, Some(d.value));
                }
            }
        }
        for (i, &v) in s.cores.iter().enumerate() {
            let key = format!("core-{i}");
            set(&key, Some(v));
        }

        let ids: HashSet<_> = s.tasks.iter().map(|p| p.id).collect();
        self.live.retain(|id, p| {
            if ids.contains(id) {
                true
            } else {
                p.ended.set(Some(at));
                false
            }
        });
        let mut ranks: [Vec<(&Task, f32)>; 4] = Default::default();
        for p in &s.tasks {
            let u = p.usage;
            for (list, v) in ranks
                .iter_mut()
                .zip([u.cpu, Some(u.memory as f64), u.io, u.gpu])
            {
                let v = v.unwrap_or_default() as f32;
                if v <= 0. {
                    continue;
                }
                let i = list.partition_point(|(_, old)| *old >= v);
                if i < 3 {
                    list.insert(i, (p, v));
                    list.truncate(3);
                }
            }
        }
        let top = ranks.map(|list| {
            let mut items = list.into_iter();
            std::array::from_fn(|_| {
                items.next().map(|(p, v)| {
                    let name = self.live.entry(p.id).or_insert_with(|| {
                        Rc::new(Program {
                            id: p.id,
                            name: p.info.name.chars().take(80).collect(),
                            ended: Cell::new(None),
                        })
                    });
                    (name.clone(), v)
                })
            })
        });
        self.frames.push_back(Moment { at, of: 1, top: Some(Box::new(top)) });
        if self.cursor.is_some_and(|t| at.abs_diff(t) >= self.span()) {
            self.reset();
        }
    }
    /// Averages the frame at `i` into the one before it.
    fn fold(&mut self, i: usize) {
        let gone = self.frames.remove(i).unwrap();
        let kept = &mut self.frames[i - 1];
        let part = gone.of as f32 / (gone.of + kept.of) as f32;
        kept.of += gone.of;
        for line in self.lines.values_mut() {
            let new = line.remove(i).unwrap();
            let old = &mut line[i - 1];
            if *old < 0. {
                *old = new;
            } else if new >= 0. {
                *old += (new - *old) * part;
            }
        }
    }
    /// Puts in what was recorded while this window wasn't sampling. Its own samples stay.
    pub fn fill(&mut self, record: &Record) {
        self.merge(&record.recent);
        self.merge(&record.minutes);
    }
    fn merge(&mut self, points: &Points) {
        // Where each frame of the result comes from: ours, the record's, or a line of each.
        let mut from: Vec<(Option<usize>, Option<usize>)> = vec![];
        let mut ours = 0;
        for (i, &at) in points.at.iter().enumerate() {
            while self.frames.get(ours).is_some_and(|f| f.at < at) {
                from.push((Some(ours), None));
                ours += 1;
            }
            if self.frames.get(ours).is_some_and(|f| f.at == at) {
                from.push((Some(ours), Some(i)));
                ours += 1;
                continue;
            }
            let near = |f: Option<&Moment>| f.is_some_and(|f| 2 * f.at.abs_diff(at) < points.every);
            if !near(self.frames.get(ours)) && !near(ours.checked_sub(1).and_then(|i| self.frames.get(i))) {
                from.push((None, Some(i)));
            }
        }
        from.extend((ours..self.frames.len()).map(|i| (Some(i), None)));
        for (key, _) in &points.lines {
            self.lines.entry(key.clone()).or_insert_with(|| vec![-1.; self.frames.len()].into());
        }
        for (key, line) in &mut self.lines {
            let theirs = points.lines.iter().find(|(k, _)| k == key).map(|(_, v)| v);
            *line = from
                .iter()
                .map(|&(own, other)| {
                    let own = own.map(|i| line[i]).filter(|v| *v >= 0.);
                    own.or_else(|| Some(theirs?[other?])).unwrap_or(-1.)
                })
                .collect();
        }
        let mut frames: Vec<_> = self.frames.drain(..).map(Some).collect();
        self.frames = from
            .into_iter()
            .map(|(own, other)| match own {
                Some(i) => frames[i].take().unwrap(),
                None => Moment { at: points.at[other.unwrap()], of: points.every as u32, top: None },
            })
            .collect();
    }
    pub fn reset(&mut self) {
        self.cursor = None;
        self.pinned = false;
    }
    /// Seconds the graph covers.
    fn span(&self) -> u64 {
        let all = || self.last().saturating_sub(self.frames.front().map_or(0, |f| f.at)) + 1;
        SECONDS.get(self.range).copied().unwrap_or_else(|| all().max(60))
    }
    /// What the graph covers, in words.
    fn covers(&self) -> String {
        if let Some(label) = RANGE_LABELS.get(self.range) {
            return (*label).into();
        }
        let span = self.span();
        if span + 60 >= DAY {
            return "Last 24 hours".into();
        }
        let since = glaze_app::when::local(UNIX_EPOCH + Duration::from_secs(self.last() + 1 - span));
        let ago = match (span / HOUR, span % HOUR / 60) {
            (0, m) => format!("{} min", m.max(1)),
            (h, 0) => format!("{h} h"),
            (h, m) => format!("{h} h {m} min"),
        };
        format!("Since {:02}:{:02} ({ago})", since.wHour, since.wMinute)
    }
    /// The frame closest to `at`, unless nothing was recorded around then.
    fn near(&self, at: u64) -> Option<usize> {
        let next = self.frames.partition_point(|f| f.at < at);
        let i = [next.checked_sub(1), Some(next)]
            .into_iter()
            .flatten()
            .filter(|i| *i < self.frames.len())
            .min_by_key(|i| self.frames[*i].at.abs_diff(at))?;
        (self.frames[i].at.abs_diff(at) <= self.frames[i].reach()).then_some(i)
    }
    pub fn last(&self) -> u64 {
        self.frames.back().map_or(0, |f| f.at)
    }
    fn index(&self) -> Option<usize> {
        self.near(self.cursor.unwrap_or_else(|| self.last()))
    }
    pub fn step(&mut self, right: bool) {
        let Some(i) = self.index() else { return };
        if let Some(f) = self
            .frames
            .get(if right { i + 1 } else { i.saturating_sub(1) })
            && self.last() - f.at < self.span()
        {
            self.cursor = Some(f.at);
            self.pinned = true
        }
    }
    pub fn ceiling(&self, key: &str, secondary: Option<&str>) -> f64 {
        self.ceiling_min(key, secondary, 1024.0)
    }
    pub fn ceiling_min(&self, key: &str, secondary: Option<&str>, floor: f64) -> f64 {
        let from = self.frames.partition_point(|f| self.last() - f.at >= self.span());
        let peak = |k: &str| {
            self.lines.get(k).map_or(0., |l| l.iter().skip(from).copied().fold(0.0_f32, f32::max) as f64)
        };
        let raw = peak(key).max(secondary.map_or(0., peak)) * 1.15;
        if raw <= floor || !raw.is_finite() {
            return floor;
        }
        let exp = raw.log10().floor();
        let base = 10f64.powf(exp);
        for m in [1.0, 2.0, 2.5, 5.0, 10.0] {
            if m * base >= raw {
                return m * base;
            }
        }
        10.0 * base
    }
    /// Time, place across the graph and value of every point in the last `span` seconds, newest
    /// first. A gap has a point below zero in it.
    fn collect_series(&self, key: &str, span: u64) -> Vec<(u64, f32, f32)> {
        let end = self.last();
        let pos = |at: u64| 1. - end.saturating_sub(at) as f32 / (span.saturating_sub(1).max(1)) as f32;
        let mut out = vec![];
        let mut newer: Option<&Moment> = None;
        let Some(line) = self.lines.get(key) else { return out };
        for (f, v) in self.frames.iter().zip(line).rev().take_while(|(f, _)| end - f.at < span) {
            if newer.is_some_and(|n| n.at - f.at > n.reach().max(f.reach())) {
                out.push((f.at, pos(f.at), -1.));
            }
            out.push((f.at, pos(f.at), *v));
            newer = Some(f);
        }
        out
    }
    fn graph(
        &self,
        key: &str,
        secondary: Option<&str>,
        max: f64,
        kind: DeviceColor,
        style: GraphStyle,
    ) -> El<App> {
        let span = match style {
            GraphStyle::Large => self.span(),
            GraphStyle::Mini | GraphStyle::SmallWindow => 60,
        };
        let values = self.collect_series(key, span);
        let secondary_values = secondary.map(|k| self.collect_series(k, span));
        let end = self.last();
        let cursor = match style {
            GraphStyle::Large => self
                .cursor
                .map(|at| 1. - end.saturating_sub(at) as f32 / (span.saturating_sub(1).max(1)) as f32),
            _ => None,
        };
        let max_f = max.max(1e-6) as f32;
        el::paint(move |f, r, _| {
            let values = thin(&values, r.width());
            let secondary_values = secondary_values.as_ref().map(|v| thin(v, r.width()));
            let color = device_color(f.theme, kind);
            let dark = f.theme.dark();
            // Quiet recessed graph canvas (never overrides theme.color.well's own subtle alpha).
            let canvas = if dark {
                Rgba::new(0.0, 0.0, 0.0, 0.22)
            } else {
                Rgba::new(0.0, 0.0, 0.0, 0.025)
            };
            f.push(Op::Fill {
                rect: r,
                radius: 0.0,
                color: canvas,
            });

            // Light gridlines proportional to the theme's own separator opacity.
            let sep = f.theme.color.separator;
            let grid_color = sep.with_alpha((sep.a * if dark { 0.85 } else { 0.75 }).min(0.16));
            match style {
                GraphStyle::Large => {
                    for i in 1..4 {
                        let y = (r.top + i as f32 * r.height() / 4.).round() + 0.5;
                        f.push(Op::Line {
                            from: Point::new(r.left, y),
                            to: Point::new(r.right, y),
                            width: 1.,
                            color: grid_color,
                        });
                    }
                    for i in 1..10 {
                        let x = (r.left + i as f32 * r.width() / 10.).round() + 0.5;
                        f.push(Op::Line {
                            from: Point::new(x, r.top),
                            to: Point::new(x, r.bottom),
                            width: 1.,
                            color: grid_color,
                        });
                    }
                }
                GraphStyle::SmallWindow => {
                    let mid_y = (r.top + r.height() / 2.).round() + 0.5;
                    f.push(Op::Line {
                        from: Point::new(r.left, mid_y),
                        to: Point::new(r.right, mid_y),
                        width: 1.,
                        color: grid_color.with_alpha(grid_color.a * 0.8),
                    });
                    for i in 1..6 {
                        let x = (r.left + i as f32 * r.width() / 6.).round() + 0.5;
                        f.push(Op::Line {
                            from: Point::new(x, r.top),
                            to: Point::new(x, r.bottom),
                            width: 1.,
                            color: grid_color.with_alpha(grid_color.a * 0.8),
                        });
                    }
                }
                GraphStyle::Mini => {}
            }

            let stroke_w = f.px(match style {
                GraphStyle::Large => 1.75,
                GraphStyle::SmallWindow => 1.5,
                GraphStyle::Mini => 1.25,
            });
            let to_point = |x: f32, v: f32| {
                Point::new(
                    r.left + x * r.width(),
                    r.bottom
                        - stroke_w * 0.5
                        - (v / max_f).clamp(0., 1.) * (r.height() - stroke_w).max(1.),
                )
            };

            // Area fill under the primary series snapped to whole device pixels (zero seam overlap).
            let wash = color.with_alpha(if dark { 0.24 } else { 0.16 });
            let step = f.px(match style {
                GraphStyle::Large => 2.0,
                _ => 2.0,
            })
            .round()
            .max(1.0);
            let mut filled_to = r.left.floor();
            for pair in values.windows(2).rev() {
                // Reversed so segments sweep left-to-right monotonically with zero column overlap.
                let (a, b) = (pair[0], pair[1]);
                if a.2 < 0. || b.2 < 0. {
                    continue;
                }
                let p_left = to_point(b.1, b.2);
                let p_right = to_point(a.1, a.2);
                let dx = (p_right.x - p_left.x).max(0.0);
                if dx < 0.25 {
                    continue;
                }
                let x_start = p_left.x.floor().max(filled_to).max(r.left);
                let x_end = p_right.x.ceil().min(r.right);
                let mut x = x_start;
                while x < x_end {
                    let next = (x + step).min(x_end);
                    let w = next - x;
                    let t = ((x + w * 0.5 - p_left.x) / dx).clamp(0.0, 1.0);
                    let y = p_left.y + (p_right.y - p_left.y) * t;
                    let h = (r.bottom - y).max(0.0);
                    if w > 0.0 && h > 0.5 {
                        f.push(Op::Fill {
                            rect: Rect::new(x, y, w, h),
                            radius: 0.0,
                            color: wash,
                        });
                    }
                    x = next;
                }
                filled_to = x_end;
            }

            // Optional secondary series (e.g. Network Send) drawn lighter.
            if let Some(sec) = &secondary_values {
                let sec_color = color.with_alpha(0.65);
                let sec_w = f.px(1.25);
                for pair in sec.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    if a.2 < 0. || b.2 < 0. {
                        continue;
                    }
                    f.push(Op::Line {
                        from: to_point(b.1, b.2),
                        to: to_point(a.1, a.2),
                        width: sec_w,
                        color: sec_color,
                    });
                }
            }

            // Primary series line.
            for pair in values.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                if a.2 < 0. || b.2 < 0. {
                    continue;
                }
                f.push(Op::Line {
                    from: to_point(b.1, b.2),
                    to: to_point(a.1, a.2),
                    width: stroke_w,
                    color,
                });
            }

            if let Some(x) = cursor {
                let x = r.left + x * r.width();
                f.push(Op::Line {
                    from: Point::new(x, r.top),
                    to: Point::new(x, r.bottom),
                    width: 1.,
                    color: f.theme.color.label.with_alpha(0.6),
                });
            }

            // Crisp frame in the device's own colour.
            f.push(Op::Stroke {
                rect: r,
                radius: 0.0,
                width: 1.0,
                color: color.with_alpha(match style {
                    GraphStyle::Large => 0.65,
                    _ => 0.55,
                }),
            });
        })
        .role(Role::Image)
        .label(format!("{key} graph"))
    }
}

/// Averages the points that fall on the same pixel of a graph this wide: an hour has 3,600.
fn thin(points: &[(u64, f32, f32)], width: f32) -> Vec<(u64, f32, f32)> {
    let mut out: Vec<(u64, f32, f32)> = vec![];
    let mut same = 1.;
    for &point in points {
        match out.last_mut() {
            Some(last) if last.2 >= 0. && point.2 >= 0. && (last.1 * width).floor() == (point.1 * width).floor() => {
                same += 1.;
                last.2 += (point.2 - last.2) / same;
            }
            _ => {
                same = 1.;
                out.push(point);
            }
        }
    }
    out
}

struct DeviceEntry<'a> {
    key: String,
    title: String,
    full_name: String,
    line2: String,
    line3: Option<String>,
    color: DeviceColor,
    graph_label: &'static str,
    secondary_key: Option<String>,
    rate_scale: bool,
    rank: usize,
    big_stats: Vec<(&'static str, String)>,
    facts: Vec<(&'static str, String)>,
    device: Option<&'a Device>,
}

fn device_entries(s: &Sample) -> Vec<DeviceEntry<'_>> {
    let mut out = Vec::new();
    let cpu_info = &s.cpu_info;
    let cpu_full = if cpu_info.name.is_empty() {
        format!("{} logical processors", s.cores.len().max(cpu_info.logical as usize))
    } else {
        cpu_info.name.clone()
    };
    let speed_str = if s.speed > 0. {
        format!("{:.2} GHz", s.speed / 1000.)
    } else if cpu_info.base_mhz > 0 {
        format!("{:.2} GHz", cpu_info.base_mhz as f64 / 1000.)
    } else {
        "—".into()
    };
    let cpu_pct = percent_int(s.cpu);
    let threads: u32 = s.tasks.iter().map(|p| p.threads).sum();
    let handles: u64 = s.tasks.iter().map(|p| p.handles as u64).sum();
    let logical = if cpu_info.logical > 0 {
        cpu_info.logical as usize
    } else {
        s.cores.len()
    };
    let mut cpu_facts = vec![];
    if cpu_info.base_mhz > 0 {
        cpu_facts.push((
            "Base speed",
            format!("{:.2} GHz", cpu_info.base_mhz as f64 / 1000.),
        ));
    }
    if cpu_info.sockets > 0 {
        cpu_facts.push(("Sockets", cpu_info.sockets.to_string()));
    }
    if cpu_info.cores > 0 {
        cpu_facts.push(("Cores", cpu_info.cores.to_string()));
    }
    if logical > 0 {
        cpu_facts.push(("Logical processors", logical.to_string()));
    }
    if let Some(virt) = cpu_info.virtualization {
        cpu_facts.push(("Virtualization", if virt { "Enabled" } else { "Disabled" }.into()));
    }
    if cpu_info.l1_bytes > 0 {
        cpu_facts.push(("L1 cache", hardware::cache_size(cpu_info.l1_bytes)));
    }
    if cpu_info.l2_bytes > 0 {
        cpu_facts.push(("L2 cache", hardware::cache_size(cpu_info.l2_bytes)));
    }
    if cpu_info.l3_bytes > 0 {
        cpu_facts.push(("L3 cache", hardware::cache_size(cpu_info.l3_bytes)));
    }
    out.push(DeviceEntry {
        key: "CPU".into(),
        title: "CPU".into(),
        full_name: cpu_full,
        line2: format!("{cpu_pct}  {speed_str}"),
        line3: None,
        color: DeviceColor::Cpu,
        graph_label: "% utilization",
        secondary_key: None,
        rate_scale: false,
        rank: 0,
        big_stats: vec![
            ("Utilization", cpu_pct),
            ("Speed", speed_str),
            ("Processes", parts::count(s.tasks.len())),
            ("Threads", parts::count(threads as usize)),
            ("Handles", parts::count(handles as usize)),
            ("Up time", uptime_hms(s.uptime)),
        ],
        facts: cpu_facts,
        device: None,
    });

    // Memory
    let mem_used = s.physical.saturating_sub(s.free);
    let mem_pct = if s.physical > 0 {
        100. * mem_used as f64 / s.physical as f64
    } else {
        0.
    };
    let mem_info = &s.memory_info;
    let mem_full = match mem_info.kind {
        Some(kind) => format!("{} {kind}", size(s.physical)),
        None => size(s.physical),
    };
    let mut mem_big = vec![
        ("In use", size(mem_used)),
        ("Available", size(s.free)),
        ("Committed", format!("{} / {}", size(s.committed), size(s.limit))),
        ("Cached", size(s.cached)),
    ];
    if let Some(paged) = s.paged_pool {
        mem_big.push(("Paged pool", size(paged)));
    }
    if let Some(nonpaged) = s.nonpaged_pool {
        mem_big.push(("Non-paged pool", size(nonpaged)));
    }
    let mut mem_facts = vec![("Installed", size(mem_info.installed.max(s.physical)))];
    if let Some(speed) = mem_info.speed_mts {
        mem_facts.push(("Speed", format!("{speed} MT/s")));
    }
    if let (Some(used), Some(total)) = (mem_info.slots_used, mem_info.slots_total) {
        mem_facts.push(("Slots used", format!("{used} of {total}")));
    }
    if let Some(form) = mem_info.form_factor {
        mem_facts.push(("Form factor", form.into()));
    }
    let reserved = mem_info.installed.saturating_sub(s.physical);
    if reserved >= 1 << 20 {
        mem_facts.push(("Hardware reserved", size(reserved)));
    }
    out.push(DeviceEntry {
        key: "Memory".into(),
        title: "Memory".into(),
        full_name: mem_full,
        line2: format!("{}/{} ({:.0}%)", size(mem_used), size(s.physical), mem_pct),
        line3: None,
        color: DeviceColor::Memory,
        graph_label: "Memory usage",
        secondary_key: None,
        rate_scale: false,
        rank: 1,
        big_stats: mem_big,
        facts: mem_facts,
        device: None,
    });

    // Disks, Networks, GPUs
    for d in &s.devices {
        match d.kind {
            Kind::Disk => {
                let active = d.active.map_or_else(|| "—".into(), |v| format!("{v:.0}%"));
                let resp = d
                    .response_ms
                    .map_or_else(|| "—".into(), |v| format!("{v:.1} ms"));
                let mut facts = vec![("Type", d.model.clone())];
                if let Some(cap) = d.capacity {
                    facts.push(("Capacity", size(cap)));
                }
                if !d.volumes.is_empty() {
                    let letters = d
                        .volumes
                        .iter()
                        .map(|(r, _, _)| r.trim_end_matches('\\'))
                        .collect::<Vec<_>>()
                        .join(", ");
                    facts.push(("Volumes", letters));
                }
                if let Some(q) = d.queue {
                    facts.push(("Queue length", format!("{q:.1}")));
                }
                out.push(DeviceEntry {
                    key: d.name.clone(),
                    title: d.name.clone(),
                    full_name: d.full_name.clone(),
                    line2: d.model.clone(),
                    line3: Some(active.clone()),
                    color: DeviceColor::Disk,
                    graph_label: "Active time",
                    secondary_key: None,
                    rate_scale: false,
                    rank: 2,
                    big_stats: vec![
                        ("Active time", active),
                        ("Avg. response", resp),
                        ("Read speed", rate(Some(d.read))),
                        ("Write speed", rate(Some(d.write))),
                    ],
                    facts,
                    device: Some(d),
                });
            }
            Kind::Network => {
                let mut facts = vec![("Connection type", d.model.clone())];
                for (k, v) in &d.facts {
                    let label = match k.as_str() {
                        "Link speed" => "Link speed",
                        "IPv4 address" => "IPv4 address",
                        "IPv6 address" => "IPv6 address",
                        _ => continue,
                    };
                    facts.push((label, v.clone()));
                }
                out.push(DeviceEntry {
                    key: d.name.clone(),
                    title: d.name.clone(),
                    full_name: d.full_name.clone(),
                    line2: d.model.clone(),
                    line3: Some(format!("S: {}  R: {}", short_rate(d.write), short_rate(d.read))),
                    color: DeviceColor::Network,
                    graph_label: "Throughput (Receive / Send)",
                    secondary_key: Some(format!("send:{}", d.name)),
                    rate_scale: true,
                    rank: 2,
                    big_stats: vec![
                        ("Send", rate(Some(d.write))),
                        ("Receive", rate(Some(d.read))),
                    ],
                    facts,
                    device: Some(d),
                });
            }
            Kind::Gpu => {
                let util = format!("{:.0}%", d.value);
                let sub = match d.temp_c {
                    Some(t) => format!("{util} ({t:.0} °C)"),
                    None => util.clone(),
                };
                let mut big = vec![("Utilization", util)];
                if let Some(t) = d.temp_c {
                    big.push(("Temperature", format!("{t:.0} °C")));
                }
                if let Some(used) = d.dedicated_used {
                    let v = match d.dedicated_total {
                        Some(tot) => format!("{} / {}", size(used), size(tot)),
                        None => size(used),
                    };
                    big.push(("Dedicated memory", v));
                }
                if let Some(used) = d.shared_used {
                    let v = match d.shared_total {
                        Some(tot) => format!("{} / {}", size(used), size(tot)),
                        None => size(used),
                    };
                    big.push(("Shared memory", v));
                }
                let mut facts = vec![];
                for (k, v) in &d.facts {
                    let label = match k.as_str() {
                        "Clock" => "Clock",
                        "Memory clock" => "Memory clock",
                        "Fan" => "Fan",
                        _ => continue,
                    };
                    facts.push((label, v.clone()));
                }
                if let Some(tot) = d.dedicated_total {
                    facts.push(("Dedicated total", size(tot)));
                }
                if let Some(tot) = d.shared_total {
                    facts.push(("Shared total", size(tot)));
                }
                out.push(DeviceEntry {
                    key: d.name.clone(),
                    title: d.name.clone(),
                    full_name: d.full_name.clone(),
                    line2: d.full_name.clone(),
                    line3: Some(sub),
                    color: DeviceColor::Gpu,
                    graph_label: "Utilization",
                    secondary_key: None,
                    rate_scale: false,
                    rank: 3,
                    big_stats: big,
                    facts,
                    device: Some(d),
                });
            }
        }
    }
    out
}

fn short_rate(bytes_per_sec: f64) -> String {
    let n = bytes_per_sec.max(0.);
    if n >= 1e9 {
        format!("{:.1} GB/s", n / 1e9)
    } else if n >= 1e6 {
        format!("{:.1} MB/s", n / 1e6)
    } else if n >= 1e3 {
        format!("{:.0} KB/s", n / 1e3)
    } else {
        format!("{:.0} B/s", n)
    }
}

fn big_metric(label: &str, value: String) -> El<App> {
    col()
        .gap(2.)
        .min_w(0.)
        .child(
            text(label.to_string())
                .font(TextRole::Caption)
                .color(token::SECONDARY),
        )
        .child(
            text(value.clone())
                .tooltip(value)
                .font(TextRole::Title3)
                .color(token::LABEL),
        )
}

fn fact_row(label: &str, value: String) -> El<App> {
    row()
        .h(20.)
        .gap(12.)
        .align(Align::Center)
        .child(
            text(format!("{label}:"))
                .font(TextRole::Footnote)
                .color(token::SECONDARY)
                .w(124.),
        )
        .child(
            text(value.clone())
                .tooltip(value)
                .font(TextRole::Footnote)
                .color(token::LABEL)
                .grow(1.)
                .min_w(0.),
        )
}

/// The chosen device's whole name, for the page's heading.
pub fn device_name(m: &App) -> std::sync::Arc<str> {
    let entries = device_entries(&m.sample);
    entries.iter().find(|e| e.key == m.device).unwrap_or(&entries[0]).full_name.clone().into()
}

pub fn performance(m: &App) -> El<App> {
    let entries = device_entries(&m.sample);
    let current = entries
        .iter()
        .find(|e| e.key == m.device)
        .unwrap_or(&entries[0]);
    let h = &m.history;
    let win_w = m.window.size().0;
    let compact = win_w < 920.;
    let list_w = if compact { 172. } else { 218. };
    let rail_w = if m.rail_wide && win_w >= 640. { 184. } else { 46. };
    let detail_w = (win_w - rail_w - list_w - 37.).max(260.);

    // Left device list with miniature live graphs
    let mut device_list = col()
        .w(list_w)
        .h_full()
        .gap(3.)
        .scroll(Axis::Vertical);
    for entry in &entries {
        let key = entry.key.clone();
        let active = key == current.key;
        let max = if entry.rate_scale {
            h.ceiling(&entry.key, entry.secondary_key.as_deref())
        } else {
            100.
        };
        let chart = h.graph(
            &entry.key,
            entry.secondary_key.as_deref(),
            max,
            entry.color,
            GraphStyle::Mini,
        );
        let mut labels = col()
            .w(0.)
            .grow(1.)
            .min_w(0.)
            .gap(1.)
            .child(
                text(entry.title.clone())
                    .font(TextRole::Callout)
                    .color(token::LABEL),
            )
            .child(
                text(entry.line2.clone())
                    .font(TextRole::Caption)
                    .color(token::SECONDARY),
            );
        if let Some(l3) = &entry.line3 {
            labels = labels.child(
                text(l3.clone())
                    .font(TextRole::Caption)
                    .color(token::SECONDARY),
            );
        }
        let tile = row()
            .key(format!("device/{key}"))
            .h(if entry.line3.is_some() { 54. } else { 44. })
            .pad_x(8.)
            .gap(9.)
            .radius(7.)
            .align(Align::Center)
            .role(Role::Button)
            .label(format!("{} {}", entry.title, entry.line2))
            .tooltip(entry.full_name.clone())
            .child(chart.w(if compact { 44. } else { 54. }).h(36.))
            .child(labels)
            .on_press(move |m: &mut App| {
                m.device = key.clone();
                m.history.reset();
                m.refresh();
            });
        device_list = device_list.child(if active {
            tile.fill(parts::CHOSEN).selected(true)
        } else {
            tile.hovered(|e| e.fill(parts::HOVER)).selected(false)
        });
    }

    // Right detail panel
    let cpu = current.key == "CPU";
    let ceiling = if current.rate_scale {
        h.ceiling(&current.key, current.secondary_key.as_deref())
    } else {
        100.
    };
    let top_scale = if current.key == "Memory" {
        size(m.sample.physical)
    } else if current.rate_scale {
        rate(Some(ceiling))
    } else {
        "100%".into()
    };

    let extra_band = current.key == "Memory"
        || current
            .device
            .is_some_and(|d| d.kind == Kind::Gpu && !d.engines.is_empty());
    let graph_h = if extra_band {
        (m.window.size().1 - 398.).clamp(110., 320.)
    } else {
        (m.window.size().1 - 343.).clamp(112., 340.)
    };
    let plot = if cpu && m.cores && !m.sample.cores.is_empty() {
        let count = m.sample.cores.len();
        let cols = (count as f32).sqrt().ceil() as usize;
        let rows = count.div_ceil(cols);
        el::grid(cols as u16).gap(6.).children((0..count).map(|i| {
            h.graph(&format!("core-{i}"), None, 100., DeviceColor::Cpu, GraphStyle::Mini)
                .h((graph_h / rows as f32 - 6.).max(40.))
                .tooltip(format!("Logical processor {i} · {:.0}%", m.sample.cores[i]))
        }))
    } else {
        h.graph(
            &current.key,
            current.secondary_key.as_deref(),
            ceiling,
            current.color,
            GraphStyle::Large,
        )
        .key("plot")
        .focusable()
        .on_pointer(|m, e, _| {
            use el::PointerPhase::*;
            let h = &mut m.history;
            if !matches!(e.phase, Hover | Down) || (h.pinned && e.phase == Hover) {
                return false;
            }
            if h.pinned {
                h.reset();
                return true;
            }
            let t = h.last().saturating_sub(
                ((1. - e.local.x / e.size.0) * (h.span() - 1) as f32).round() as u64,
            );
            let next = h.near(t).map(|i| h.frames[i].at);
            let changed = h.cursor != next;
            h.cursor = next;
            h.pinned = e.phase == Down && next.is_some();
            changed || h.pinned
        })
        .w_full()
        .h(graph_h)
    };

    let graph_block = col()
        .gap(3.)
        .child(
            row()
                .align(Align::Center)
                .child(
                    text(if cpu && m.cores {
                        "Logical processors"
                    } else {
                        current.graph_label
                    })
                    .font(TextRole::Caption)
                    .color(token::SECONDARY),
                )
                .child(el::el().grow(1.))
                .child(
                    text(top_scale)
                        .font(TextRole::Caption)
                        .color(token::SECONDARY),
                ),
        )
        .child(plot)
        .child(
            row()
                .align(Align::Center)
                .child(
                    text(h.covers())
                        .font(TextRole::Caption)
                        .color(token::SECONDARY),
                )
                .child(el::el().grow(1.))
                .child(
                    text("0")
                        .font(TextRole::Caption)
                        .color(token::SECONDARY),
                ),
        );

    let mut detail = col()
        .w(0.)
        .grow(1.)
        .h_full()
        .scroll(Axis::Vertical)
        .gap(10.)
        .child(graph_block);

    // Memory composition bar
    if current.key == "Memory" && m.sample.physical > 0 {
        let s = &m.sample;
        let modified = s.modified.unwrap_or(0);
        let standby = s.standby.unwrap_or(0);
        let active = s.physical.saturating_sub(s.free.saturating_add(modified));
        let free = s.free.saturating_sub(standby);
        let segs = [
            ("Active", active, 0.88_f32),
            ("Modified", modified, 0.56),
            ("Standby", standby, 0.28),
            ("Free", free, 0.08),
        ];
        let bar = row()
            .h(18.)
            .gap(1.)
            .radius(4.)
            .fill(Paint::Theme(|t| t.color.well))
            .children(segs.iter().filter(|(_, n, _)| *n > 0).map(|(label, n, alpha)| {
                el::el()
                    .w(0.)
                    .grow(*n as f32)
                    .h_full()
                    .fill(Paint::Theme(|t| device_color(t, DeviceColor::Memory)))
                    .opacity(*alpha)
                    .tooltip(format!("{label}: {}", size(*n)))
            }));
        let legend = row().gap(14.).children(segs.iter().map(|(label, n, alpha)| {
            row()
                .gap(5.)
                .align(Align::Center)
                .child(
                    el::el()
                        .size(8.)
                        .radius(2.)
                        .fill(Paint::Theme(|t| device_color(t, DeviceColor::Memory)))
                        .opacity(alpha.max(0.15)),
                )
                .child(
                    text(format!("{label} {}", size(*n)))
                        .font(TextRole::Caption)
                        .color(token::SECONDARY),
                )
        }));
        detail = detail.child(
            col()
                .gap(4.)
                .child(
                    text("Memory composition")
                        .font(TextRole::Caption)
                        .color(token::SECONDARY),
                )
                .child(bar)
                .child(legend),
        );
    }

    // GPU engine breakdown
    if let Some(d) = current.device
        && d.kind == Kind::Gpu
        && !d.engines.is_empty()
    {
        let cols = if detail_w < 460. { 2 } else { 4 };
        let grid = el::grid(cols).gap(8.).children(d.engines.iter().take(8).map(|(name, pct)| {
            let frac = (*pct as f32 / 100.0).clamp(0.0, 1.0);
            col()
                .gap(4.)
                .pad(6.)
                .radius(6.)
                .fill(parts::SIDE)
                .child(
                    row()
                        .align(Align::Center)
                        .child(
                            text(name.clone())
                                .font(TextRole::Caption)
                                .color(token::SECONDARY)
                                .grow(1.)
                                .min_w(0.),
                        )
                        .child(
                            text(format!("{pct:.0}%"))
                                .font(TextRole::Caption)
                                .color(token::LABEL),
                        ),
                )
                .child(
                    row()
                        .h(5.)
                        .radius(2.5)
                        .fill(Paint::Theme(|t| t.color.well))
                        .child(
                            el::el()
                                .h_full()
                                .w(0.)
                                .grow(frac.max(0.001))
                                .radius(2.5)
                                .fill(Paint::Theme(|t| device_color(t, DeviceColor::Gpu))),
                        )
                        .child(el::el().h_full().w(0.).grow((1.0 - frac).max(0.001))),
                )
        }));
        detail = detail.child(
            col()
                .gap(4.)
                .child(
                    text("Engines")
                        .font(TextRole::Caption)
                        .color(token::SECONDARY),
                )
                .child(grid),
        );
    }

    // Two-column WinRust stats: Large numbers on the left, quiet facts table on the right
    let big_grid = el::grid(2)
        .gap(8.)
        .children(current.big_stats.iter().map(|(k, v)| big_metric(k, v.clone())));
    let facts_col = col()
        .gap(2.)
        .children(current.facts.iter().map(|(k, v)| fact_row(k, v.clone())));

    if !current.facts.is_empty() && detail_w >= 480. {
        detail = detail.child(
            row()
                .gap(24.)
                .align(Align::Start)
                .child(big_grid.w(0.).grow(1.1))
                .child(facts_col.w(0.).grow(0.95)),
        );
    } else {
        detail = detail.child(big_grid);
        if !current.facts.is_empty() {
            detail = detail.child(facts_col);
        }
    }

    // Disk volume storage links
    if let Some(d) = current.device
        && !d.volumes.is_empty()
    {
        let mut vols = row().gap(8.);
        for (root, free, total) in &d.volumes {
            let path = root.clone();
            vols = vols.child(
                Button::new(format!(
                    "{} free of {} on {root} · View storage",
                    size(*free),
                    size(*total)
                ))
                .kind(ButtonKind::Gray)
                .on_press(move |m: &mut App| m.storage(path.clone()))
                .build(),
            );
        }
        detail = detail.child(vols);
    }

    // Compact busiest-processes strip (also shows pinned graph moments)
    let index = h.index();
    let v = index
        .and_then(|i| h.lines.get(&current.key)?.get(i))
        .filter(|v| **v >= 0.)
        .map(|v| *v as f64);
    let at = glaze_app::when::local(
        UNIX_EPOCH + Duration::from_secs(h.cursor.unwrap_or_else(|| h.last())),
    );
    let val_label = if current.rate_scale {
        rate(v)
    } else {
        percent(v)
    };
    let mut top_head = row()
        .h(26.)
        .align(Align::Center)
        .gap(10.)
        .child(
            text(match current.rank {
                2 => "Busiest I/O (all devices)",
                3 => "Busiest on GPU",
                _ => "Busiest processes",
            })
            .font(TextRole::Subheadline)
            .color(token::SECONDARY),
        )
        .child(
            text(format!(
                "{:02}:{:02}:{:02} · {val_label}",
                at.wHour, at.wMinute, at.wSecond
            ))
            .font(TextRole::Caption)
            .color(token::TERTIARY)
            .grow(1.),
        );
    if h.cursor.is_some() {
        top_head = top_head.child(
            Button::new(if h.pinned { "Unpin" } else { "Live" })
                .kind(ButtonKind::Gray)
                .on_press(|m: &mut App| m.history.reset())
                .build(),
        );
    } else if !(cpu && m.cores) {
        top_head = top_head.child(
            text("Click graph to pin")
                .font(TextRole::Caption)
                .color(token::TERTIARY),
        );
    }
    let mut top_list = col().gap(1.).child(top_head);
    if let Some(i) = index {
        let none = Default::default();
        let recorded = h.frames[i].top.as_ref();
        let top = recorded.map_or(&none, |top| &top[current.rank]);
        if top[0].is_none() {
            top_list = top_list.child(
                text(match recorded {
                    Some(_) => "No activity recorded",
                    None => "Task Manager wasn't open then, so programs aren't listed.",
                })
                    .font(TextRole::Footnote)
                    .color(token::SECONDARY),
            );
        }
        for (program, v) in top.iter().flatten() {
            let p = program.clone();
            let name = m.own_name(p.id, &p.name);
            let value = match current.rank {
                1 => size(*v as u64),
                2 => rate(Some(*v as f64)),
                _ => percent(Some(*v as f64)),
            };
            top_list = top_list.child(
                row()
                    .key(format!("top/{}", p.id.0))
                    .role(Role::Button)
                    .label(name.clone())
                    .h(28.)
                    .pad_x(6.)
                    .gap(10.)
                    .align(Align::Center)
                    .radius(5.)
                    .hovered(|e| e.fill(parts::HOVER))
                    .child(text(name).font(TextRole::Callout).grow(1.).min_w(0.))
                    .child(
                        text(p.status(h.last()))
                            .font(TextRole::Caption)
                            .color(token::SECONDARY),
                    )
                    .child(
                        text(value)
                            .font(TextRole::Callout)
                            .w(88.)
                            .text_align(TextAlign::End),
                    )
                    .on_press(move |m: &mut App| m.inspect_history(&p)),
            );
        }
    }
    detail = detail
        .child(el::el().h(1.).w_full().fill(token::SEPARATOR))
        .child(top_list);

    row()
        .w_full()
        .h(0.)
        .grow(1.)
        .gap(8.)
        .child(device_list)
        .child(el::el().w(1.).h_full().fill(token::SEPARATOR))
        .child(detail)
}

/// Small floating window mode: just live resource graphs, no navigation rail or tables.
pub fn small_graphs(m: &App) -> El<App> {
    let entries = device_entries(&m.sample);
    let h = &m.history;
    let mut stack = col()
        .w_full()
        .h_full()
        .pad_x(12.)
        .pad_y(8.)
        .gap(8.)
        .scroll(Axis::Vertical);
    for entry in entries {
        let key = entry.key.clone();
        let max = if entry.rate_scale {
            h.ceiling(&entry.key, entry.secondary_key.as_deref())
        } else {
            100.
        };
        let readout = entry.line3.unwrap_or_else(|| entry.line2.clone());
        let open_key = key.clone();
        let card = col()
            .key(format!("mini/{key}"))
            .gap(4.)
            .child(
                row()
                    .align(Align::Center)
                    .gap(8.)
                    .child(
                        text(entry.title)
                            .font(TextRole::Callout)
                            .color(token::LABEL),
                    )
                    .child(el::el().grow(1.))
                    .child(
                        text(readout)
                            .font(TextRole::Caption)
                            .color(token::SECONDARY),
                    )
                    .child(
                        parts::tool(Icon::External, "Open in full view", move |m: &mut App| {
                            m.open_device_full(open_key.clone());
                        })
                        .key(format!("open/{key}")),
                    ),
            )
            .child(
                h.graph(
                    &key,
                    entry.secondary_key.as_deref(),
                    max,
                    entry.color,
                    GraphStyle::SmallWindow,
                )
                .w_full()
                .h(50.),
            );
        stack = stack.child(card);
    }
    stack
}

pub fn glaze(m: &App) -> El<App> {
    let v = Reading::from(&m.sample, &[]);
    let chart = |key: &str, value: String, kind: DeviceColor, floor: f64| {
        row()
            .w(0.)
            .grow(1.)
            .gap(12.)
            .align(Align::Center)
            .child(big_metric(key, value))
            .child(
                m.history
                    .graph(
                        key,
                        None,
                        m.history.ceiling_min(key, None, floor),
                        kind,
                        GraphStyle::Mini,
                    )
                    .h(36.)
                    .w(0.)
                    .grow(1.),
            )
    };
    let mut panel = col().gap(10.).child(
        row()
            .gap(20.)
            .child(chart("Glaze CPU", format!("{:.2}%", v.cpu), DeviceColor::Cpu, 2.0))
            .child(chart("Memory", size(v.resident), DeviceColor::Memory, 1024.0))
            .child(big_metric("Committed", size(v.private))),
    );
    let label = if let Some(r) = &m.measurement {
        format!("Measuring · {} s", 10usize.saturating_sub(r.readings.len()))
    } else {
        ["Measure 10 s", "Compare 10 s", "New baseline"][m.reports.len()].to_string()
    };
    let mut actions = row()
        .align(Align::Center)
        .gap(8.)
        .child(
            Button::new(label)
                .key("measure")
                .disabled(m.paused || m.busy || m.measurement.is_some())
                .on_press(App::measure)
                .build(),
        )
        .child(
            Button::new("Review efficiency")
                .key("efficiency")
                .kind(ButtonKind::Gray)
                .on_press(|m: &mut App| m.efficiency(false))
                .build(),
        )
        .child(
            Button::new(if m.restore {
                "Restore indexing"
            } else {
                "Reduce indexing"
            })
            .key("index")
            .kind(ButtonKind::Gray)
            .on_press(App::index)
            .build(),
        );
    if m.history_id.is_some() {
        actions = actions.child(
            Button::new("Undo")
                .kind(ButtonKind::Plain)
                .key("undo")
                .on_press(|m: &mut App| m.efficiency(true))
                .build(),
        );
    }
    panel = panel.child(actions);
    for (i, r) in m.reports.iter().enumerate() {
        panel = panel.child(
            text(format!(
                "{}    PC {:.2}%    Glaze {:.2}%    {} memory    {} committed    {} hosts {:.2}%",
                ["First", "Next"][i],
                r.pc,
                r.cpu,
                size(r.resident),
                size(r.private),
                r.hosts,
                r.service
            ))
            .font(TextRole::Callout)
            .wrap(2),
        );
    }
    if let [a, b] = m.reports.as_slice() {
        let sign = if b.private >= a.private { "+" } else { "−" };
        panel = panel.child(
            text(format!(
                "Change    Glaze {:+.2} pp    Committed {sign}{}    Services {:+.2} pp",
                b.cpu - a.cpu,
                size(b.private.abs_diff(a.private)),
                b.service - a.service
            ))
            .font(TextRole::Callout),
        );
    }
    panel.pad_y(4.)
}

/// What Windows and its drivers hold, which no program's row shows, and the leaks behind it.
fn kernel_card(m: &App, kernel: &Kernel) -> El<App> {
    let line = |title: String, detail: String| {
        col()
            .w(0.)
            .grow(1.)
            .gap(2.)
            .child(text(title).font(TextRole::Callout).color(token::LABEL))
            .child(text(detail).font(TextRole::Footnote).color(token::SECONDARY).wrap(5))
    };
    let action = |label: &str, key: &str| Button::new(label.to_owned()).key(key.to_owned()).kind(ButtonKind::Gray);
    let mut card = col().pad(8.).gap(8.).radius(8.).fill(parts::SIDE).child(
        row()
            .align(Align::Center)
            .child(text("Memory of Windows and its drivers").font(TextRole::Headline).color(token::LABEL).grow(1.))
            .child(text(size(kernel.fixed + kernel.paged)).font(TextRole::Callout).color(token::SECONDARY)),
    );
    for (i, leak) in kernel.leaks.iter().enumerate() {
        let mut r = row().gap(10.).align(Align::Center).child(line(leak.title.clone(), leak.detail.clone()));
        let key = format!("kernel-fix/{i}");
        let button = match leak.fix.clone() {
            Some(Fix::TurnOff(adapter)) => {
                Some(action("Turn off…", &key).on_press(move |m: &mut App| m.prompt = Some(Prompt::Adapter(adapter.clone(), false))))
            }
            Some(Fix::Page(url)) => Some(action("Open AMD's page", &key).on_press(move |m: &mut App| m.open_page(url))),
            Some(Fix::Program(pid)) => m.sample.tasks.iter().find(|t| t.id.0 == pid).map(|t| {
                let id = t.id;
                action(&format!("Show {}", t.info.name), &key).on_press(move |m: &mut App| m.inspect_task(id))
            }),
            None => None,
        };
        if let Some(button) = button {
            r = r.child(button.build());
        }
        card = card.child(r);
    }
    for adapter in kernel.adapters.iter().filter(|a| a.off) {
        let on = adapter.clone();
        card = card.child(
            row()
                .gap(10.)
                .align(Align::Center)
                .child(line(format!("{} is turned off", adapter.name), "A screen connected to it stays dark.".into()))
                .child(
                    action("Turn on…", &format!("kernel-on/{}", adapter.device))
                        .on_press(move |m: &mut App| m.prompt = Some(Prompt::Adapter(on.clone(), true)))
                        .build(),
                ),
        );
    }
    let mut parts = col().gap(2.);
    for (name, bytes) in kernel.largest(5) {
        parts = parts.child(
            row()
                .h(20.)
                .gap(12.)
                .align(Align::Center)
                .child(text(name).font(TextRole::Footnote).color(token::SECONDARY).grow(1.).min_w(0.))
                .child(text(size(bytes)).font(TextRole::Footnote).color(token::LABEL)),
        );
    }
    card.child(parts)
}

/// Honest, zero-admin responsiveness diagnostics: hung windows, disk queues, pressure, boot times.
pub fn slow_page(m: &App) -> El<App> {
    let summary = slow::analyze(&m.sample);
    let issues = summary.issue_count() + m.kernel.as_ref().map_or(0, |k| k.leaks.len());

    let mut page = col()
        .w_full()
        .h(0.)
        .grow(1.)
        .scroll(Axis::Vertical)
        .gap(7.);

    // Status banner
    let (banner_title, banner_glyph) = if issues == 0 {
        (
            "Everything looks responsive".to_string(),
            Icon::Check,
        )
    } else {
        (
            if issues == 1 {
                "1 slowdown found".to_string()
            } else {
                format!("{issues} slowdowns found")
            },
            Icon::Warning,
        )
    };
    let tint = if issues == 0 {
        Paint::Theme(|t| t.color.success.with_alpha(if t.dark() { 0.16 } else { 0.12 }))
    } else {
        Paint::Theme(|t| t.color.warning.with_alpha(if t.dark() { 0.18 } else { 0.14 }))
    };
    let glyph_color = if issues == 0 {
        Paint::Theme(|t| t.color.success)
    } else {
        Paint::Theme(|t| t.color.warning)
    };
    page = page.child(
        row()
            .pad(8.)
            .gap(7.)
            .radius(8.)
            .fill(tint)
            .align(Align::Center)
            .child(icon(banner_glyph).size(20.).color(glyph_color))
            .child(text(banner_title).font(TextRole::Headline).color(token::LABEL)),
    );

    // 1. Hung windows
    let mut hung_card = col()
        .pad(8.)
        .gap(8.)
        .radius(8.)
        .fill(parts::SIDE)
        .child(
            text("Unresponsive windows")
                .font(TextRole::Headline)
                .color(token::LABEL),
        );
    if summary.hung.is_empty() {
        hung_card = hung_card.child(
            text("All open windows are responding.")
                .font(TextRole::Footnote)
                .color(token::SECONDARY),
        );
    } else {
        for h in &summary.hung {
            let id = h.id;
            let mut r = row()
                .h(32.)
                .gap(10.)
                .align(Align::Center)
                .child(
                    col()
                        .w(0.)
                        .grow(1.)
                        .min_w(0.)
                        .child(text(h.title.clone()).font(TextRole::Callout).color(token::LABEL))
                        .child(
                            text(format!("{} · PID {}", h.name, h.id.0))
                                .font(TextRole::Caption)
                                .color(token::SECONDARY),
                        ),
                )
                .child(
                    Button::new("Details")
                        .kind(ButtonKind::Gray)
                        .on_press(move |m: &mut App| m.inspect_task(id))
                        .build(),
                );
            if h.can_end {
                r = r.child(
                    Button::new("End task")
                        .key(format!("slow-end/{}", id.0))
                        .kind(ButtonKind::Gray)
                        .on_press(move |m: &mut App| m.end_task_id(id))
                        .build(),
                );
            }
            hung_card = hung_card.child(r);
        }
    }
    page = page.child(hung_card);

    // 2. Live pressure (CPU / Memory) if any
    if !summary.pressure.is_empty() {
        let mut pcard = col()
            .pad(8.)
            .gap(8.)
            .radius(8.)
            .fill(parts::SIDE)
            .child(
                text("Resource pressure")
                    .font(TextRole::Headline)
                    .color(token::LABEL),
            );
        for p in &summary.pressure {
            let mut r = row()
                .gap(10.)
                .align(Align::Center)
                .child(
                    col()
                        .w(0.)
                        .grow(1.)
                        .gap(2.)
                        .child(text(p.title.clone()).font(TextRole::Callout).color(token::LABEL))
                        .child(
                            text(p.detail.clone())
                                .font(TextRole::Footnote)
                                .color(token::SECONDARY)
                                .wrap(2),
                        ),
                );
            if let Some((id, _)) = &p.culprit {
                let id = *id;
                r = r.child(
                    Button::new("Inspect")
                        .kind(ButtonKind::Gray)
                        .on_press(move |m: &mut App| m.inspect_task(id))
                        .build(),
                );
            }
            pcard = pcard.child(r);
        }
        page = page.child(pcard);
    }

    if let Some(kernel) = &m.kernel {
        page = page.child(kernel_card(m, kernel));
    }

    // 3. Disk queues and response times
    let mut disk_card = col()
        .pad(8.)
        .gap(6.)
        .radius(8.)
        .fill(parts::SIDE)
        .child(
            text("Disk queues & response")
                .font(TextRole::Headline)
                .color(token::LABEL),
        );
    if summary.disks.is_empty() {
        disk_card = disk_card.child(
            text("Waiting for disk counters…")
                .font(TextRole::Footnote)
                .color(token::SECONDARY),
        );
    } else {
        for d in &summary.disks {
            let name_key = d.name.clone();
            let active = d.active.map_or_else(|| "—".into(), |v| format!("{v:.0}%"));
            let queue = d.queue.map_or_else(|| "—".into(), |v| format!("{v:.1}"));
            let resp = d
                .response_ms
                .map_or_else(|| "—".into(), |v| format!("{v:.1} ms"));
            let badge_color = if d.busy {
                Paint::Theme(|t| t.color.warning)
            } else {
                Paint::Theme(|t| t.color.secondary)
            };
            disk_card = disk_card.child(
                row()
                    .h(30.)
                    .gap(10.)
                    .align(Align::Center)
                    .radius(6.)
                    .pad_x(6.)
                    .hovered(|e| e.fill(parts::HOVER))
                    .role(Role::Button)
                    .label(d.name.clone())
                    .on_press(move |m: &mut App| m.open_device_full(name_key.clone()))
                    .child(
                        text(format!("{} · {}", d.name, d.model))
                            .font(TextRole::Callout)
                            .color(token::LABEL)
                            .grow(1.)
                            .min_w(0.),
                    )
                    .child(
                        text(format!("Queue {queue}"))
                            .font(TextRole::Footnote)
                            .color(badge_color)
                            .w(78.)
                            .text_align(TextAlign::End),
                    )
                    .child(
                        text(format!("Active {active}"))
                            .font(TextRole::Footnote)
                            .color(token::SECONDARY)
                            .w(78.)
                            .text_align(TextAlign::End),
                    )
                    .child(
                        text(resp)
                            .font(TextRole::Footnote)
                            .color(badge_color)
                            .w(66.)
                            .text_align(TextAlign::End),
                    ),
            );
        }
    }
    page = page.child(disk_card);

    // 4. Boot times
    let mut boot_card = col()
        .pad(8.)
        .gap(8.)
        .radius(8.)
        .fill(parts::SIDE)
        .child(
            row()
                .align(Align::Center)
                .child(
                    text("Start-up & boot times")
                        .font(TextRole::Headline)
                        .color(token::LABEL)
                        .grow(1.),
                )
                .child(
                    Button::new("Startup apps")
                        .key("slow-startup")
                        .kind(ButtonKind::Gray)
                        .on_press(|m: &mut App| m.go(Page::Startup))
                        .build(),
                ),
        );
    if m.boot_loading && m.boot_report.is_none() {
        boot_card = boot_card.child(
            text("Reading Windows start-up records…")
                .font(TextRole::Footnote)
                .color(token::SECONDARY),
        );
    } else if let Some(report) = &m.boot_report {
        if let Some(bios) = report.bios_ms {
            boot_card = boot_card.child(fact_row(
                "Last BIOS time",
                format!("{:.1} s", bios as f64 / 1000.0),
            ));
        }
        if !report.boots.is_empty() {
            let max_s = report
                .boots
                .iter()
                .map(|b| b.seconds)
                .fold(1.0_f64, f64::max);
            for b in &report.boots {
                let frac = (b.seconds / max_s).clamp(0.05, 1.0) as f32;
                boot_card = boot_card.child(
                    row()
                        .h(24.)
                        .gap(10.)
                        .align(Align::Center)
                        .child(
                            text(b.when.clone())
                                .font(TextRole::Footnote)
                                .color(token::SECONDARY)
                                .w(140.),
                        )
                        .child(
                            row()
                                .h(8.)
                                .w(0.)
                                .grow(1.)
                                .radius(4.)
                                .fill(Paint::Theme(|t| t.color.well))
                                .child(
                                    el::el()
                                        .h_full()
                                        .w(0.)
                                        .grow(frac)
                                        .radius(4.)
                                        .fill(token::ACCENT),
                                )
                                .child(el::el().h_full().w(0.).grow((1.0 - frac).max(0.001))),
                        )
                        .child(
                            text(format!("{:.1} s", b.seconds))
                                .font(TextRole::Footnote)
                                .color(token::LABEL)
                                .w(54.)
                                .text_align(TextAlign::End),
                        ),
                );
            }
        }
        if !report.app_delays.is_empty() {
            boot_card = boot_card.child(
                text("Reported startup delays")
                    .font(TextRole::Subheadline)
                    .color(token::SECONDARY),
            );
            for d in &report.app_delays {
                boot_card = boot_card.child(fact_row(&d.name, format!("+{:.2} s", d.seconds)));
            }
        }
        boot_card = boot_card.child(
            text(report.note.clone())
                .font(TextRole::Caption)
                .color(token::TERTIARY)
                .wrap(3),
        );
    }
    page.child(boot_card)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glaze_app::glaze_ui::{Scheme, Style};

    #[test]
    fn historical_leaders_survive_exit_and_time_gaps() {
        let mut h = History::default();
        let mut s = Sample::default();
        s.tasks.push(Task {
            id: Id(12, 1),
            usage: crate::sample::Usage {
                cpu: Some(23.),
                ..Default::default()
            },
            ..Default::default()
        });
        h.record(&s, 1);
        s.tasks[0].id.1 = 2;
        h.record(&s, 2);
        h.step(false);
        let p = &h.frames[h.index().unwrap()].top.as_ref().unwrap()[0][0].as_ref().unwrap().0;
        assert_eq!(p.id, Id(12, 1));
        assert_eq!(p.ended.get(), Some(2));
        h.record(&s, DAY + 1);
        assert_eq!(h.frames.len(), 2);
        assert!(h.cursor.is_none());
        assert!(h.lines.values().all(|l| l.len() == 2));
    }

    fn with_cpu(cpu: f64) -> Sample {
        Sample { cpu: Some(cpu), ..Default::default() }
    }

    #[test]
    fn the_record_fills_what_came_before_and_the_gaps_but_never_our_own_samples() {
        let start = 1_800_000_000;
        let line = |n: usize, v: f32| vec![("CPU".to_string(), vec![v; n]), ("Disk 1 (D:)".into(), vec![7.; n])];
        let record = |to: u64| Record {
            recent: Points {
                every: EVERY,
                at: (start + 3600..to).step_by(5).collect(),
                lines: line((start + 3600..to).step_by(5).count(), 50.),
            },
            minutes: Points { every: 60, at: (0..60).map(|m| start + m * 60 + 30).collect(), lines: line(60, 20.) },
        };
        let mut h = History::default();
        h.record(&with_cpu(90.), start + 4000);
        h.record(&with_cpu(90.), start + 4001);
        h.fill(&record(start + 4000));
        let cpu = |h: &History| h.collect_series("CPU", DAY);
        // Oldest first: an hour of minutes, 400 seconds of points, two samples of our own.
        assert_eq!(cpu(&h).len(), 60 + 80 + 2);
        assert_eq!(cpu(&h).iter().rev().step_by(70).map(|p| p.2).collect::<Vec<_>>(), [20., 50., 90.]);
        assert_eq!((cpu(&h)[0].2, cpu(&h)[1].2), (90., 90.));
        assert!(h.lines.values().all(|l| l.len() == h.frames.len()));
        h.range = 4;
        assert_eq!(h.span(), 4001 - 30 + 1);

        // Paused for a minute: the gap is filled, and filling again changes nothing.
        h.record(&with_cpu(90.), start + 4060);
        h.fill(&record(start + 4060));
        let filled = cpu(&h);
        assert!(filled.iter().all(|p| p.2 >= 0.));
        assert_eq!(filled.iter().filter(|p| p.2 == 90.).count(), 3);
        h.fill(&record(start + 4060));
        assert_eq!(cpu(&h), filled);

        // A moment from the record has values but no programs.
        h.cursor = Some(start + 3702);
        let i = h.index().unwrap();
        assert_eq!((h.frames[i].at, h.frames[i].top.is_none()), (start + 3700, true));
    }

    #[test]
    fn a_long_session_keeps_the_hour_by_second_and_the_day_by_minute() {
        let mut h = History::default();
        let start = 1_800_000_000 / 60 * 60;
        for i in 0..3 * HOUR {
            h.record(&with_cpu((i % 60) as f64), start + i);
        }
        let old = h.frames.partition_point(|f| h.last() - f.at >= HOUR);
        assert_eq!((old, h.frames.len() - old), (120, HOUR as usize));
        assert!(h.lines["CPU"].iter().take(119).all(|v| (*v - 29.5).abs() < 0.01));
        // Drawn 500 pixels wide, every pixel has the mean of its points.
        let drawn = thin(&h.collect_series("CPU", HOUR), 500.);
        assert_eq!(drawn.len(), 501);
        assert!(drawn[1..500].iter().all(|p| (0. ..60.).contains(&p.2)));

        // A pause longer than a few seconds shows as a gap, and hovering it finds nothing.
        let end = h.last();
        h.record(&with_cpu(1.), end + 10);
        assert!(h.collect_series("CPU", 60).iter().all(|p| p.2 >= 0.));
        h.record(&with_cpu(1.), end + 50);
        assert!(h.collect_series("CPU", 60).iter().any(|p| p.2 < 0.));
        assert!(h.near(end + 30).is_none() && h.near(end + 49).is_some());
    }

    #[test]
    fn device_colors_stay_readable_in_dark_and_light() {
        let kinds = [
            DeviceColor::Cpu,
            DeviceColor::Memory,
            DeviceColor::Disk,
            DeviceColor::Network,
            DeviceColor::Gpu,
        ];
        for scheme in [Scheme::Dark, Scheme::Light] {
            let theme = Theme::new(Style::Solid, scheme, glaze_app::glaze_ui::theme::SYSTEM_BLUE);
            let colors: Vec<_> = kinds.iter().map(|&k| device_color(&theme, k)).collect();
            for (k, c) in kinds.iter().zip(&colors) {
                let ratio = contrast(*c, theme.color.surface);
                assert!(
                    ratio >= 3.2,
                    "{scheme:?} {k:?} contrast too low: {ratio:.2}"
                );
            }
            for i in 0..colors.len() {
                for j in (i + 1)..colors.len() {
                    let dist = (colors[i].r - colors[j].r).abs()
                        + (colors[i].g - colors[j].g).abs()
                        + (colors[i].b - colors[j].b).abs();
                    assert!(
                        dist > 0.18,
                        "{scheme:?} {:?} and {:?} too close ({dist:.2})",
                        kinds[i],
                        kinds[j]
                    );
                }
            }
        }
    }
}
