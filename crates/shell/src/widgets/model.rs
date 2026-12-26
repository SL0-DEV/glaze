//! Per-instance native state. Persisted values retain the HTML widgets' keys and JSON shapes.
use super::time::{self, Stamp};
use glaze_ui::calendar::Date;
use glaze_ui::{HitId, Image, Point, Rect, Text, TextField, TextStyle};
use glaze_widgets::{layout::Placed, stats::SystemStats, storage::Storage};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The last forecast, which stands in until the first answer after signing in: only for the same
/// place and units, and while its "now" is still about right.
pub fn kept_forecast(kept: Value, settings: &Map<String, Value>, now: i64) -> Value {
    let age = now - kept["at"].as_i64().unwrap_or(0);
    let fits = kept["for"] == super::data::weather_for(settings);
    if fits && (0..3 * 60 * 60 * 1000).contains(&age) { kept } else { Value::Null }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Widget {
    Clock,
    Calendar,
    Media,
    QuickToggles,
    Launcher,
    Weather,
    System,
    Timer,
    Countdown,
    Photo,
    Notes,
    Todo,
    Rss,
    Crypto,
    Heatmap,
    Quote,
    Steam,
    Epic,
    Custom,
    /// A face drawn by an SDK plugin of the same id (docs/plugins.md); `data` holds its view.
    Plugin,
}
impl Widget {
    pub fn of(id: &str) -> Option<Self> {
        Some(match id {
            "clock" => Self::Clock,
            "calendar" => Self::Calendar,
            "now-playing" | "media-pill" => Self::Media,
            "quick-toggles" => Self::QuickToggles,
            "launcher" => Self::Launcher,
            "weather" => Self::Weather,
            "system-monitor" => Self::System,
            "timer" => Self::Timer,
            "countdown" => Self::Countdown,
            "photo" => Self::Photo,
            "notes" => Self::Notes,
            "todo" => Self::Todo,
            "rss" => Self::Rss,
            "crypto" => Self::Crypto,
            "heatmap" => Self::Heatmap,
            "quote" => Self::Quote,
            "steam" => Self::Steam,
            "epic" => Self::Epic,
            custom if custom.starts_with("custom-") => Self::Custom,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub text: String,
    #[serde(default)]
    pub done: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Timer {
    pub mode: String,
    pub total: i64,
    pub remaining: i64,
    pub ends_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub sessions: u32,
}
impl Timer {
    /// Entering any new mode after a long break starts a fresh session cycle.
    pub fn enter(&self, settings: &Map<String, Value>, mode: &str) -> Self {
        Self::idle(
            settings,
            mode,
            if self.mode == "long" {
                0
            } else {
                self.sessions
            },
        )
    }
    pub fn idle(settings: &Map<String, Value>, mode: &str, sessions: u32) -> Self {
        let key = match mode {
            "short" => "shortMinutes",
            "long" => "longMinutes",
            "custom" => "customMinutes",
            _ => "focusMinutes",
        };
        let default = match mode {
            "short" => 5.0,
            "long" => 15.0,
            "custom" => 10.0,
            _ => 25.0,
        };
        let total = (number(settings, key, default).clamp(1.0, 600.0) * 60_000.0) as i64;
        Self {
            mode: mode.into(),
            total,
            remaining: total,
            ends_at: None,
            finished_at: None,
            sessions,
        }
    }
    /// The same session from its start, as long as the settings say now. A custom one keeps the
    /// length somebody typed.
    pub fn again(&self, settings: &Map<String, Value>) -> Self {
        if self.mode == "custom" { self.set(self.total) } else { self.enter(settings, &self.mode) }
    }
    /// A session of a length of its own, in milliseconds.
    pub fn set(&self, length: i64) -> Self {
        Self { mode: "custom".into(), total: length, remaining: length, ends_at: None, finished_at: None, ..self.clone() }
    }
    /// Whether it was neither started nor finished.
    pub fn untouched(&self) -> bool {
        self.ends_at.is_none() && self.remaining == self.total
    }
    pub fn left(&self, now: i64) -> i64 {
        self.ends_at.map_or(self.remaining, |end| end - now).max(0)
    }
    pub fn next_mode(&self, settings: &Map<String, Value>) -> &'static str {
        if self.mode == "focus" {
            if self.sessions > 0
                && self.sessions.is_multiple_of(
                    number(settings, "sessionsBeforeLong", 4.0).clamp(1.0, 12.0) as u32,
                )
            {
                "long"
            } else {
                "short"
            }
        } else {
            "focus"
        }
    }
    fn valid(&self) -> bool {
        matches!(self.mode.as_str(), "focus" | "short" | "long" | "custom")
            && self.total > 0
            && self.total <= 36_000_000
            && self.remaining >= 0
            && self.remaining <= self.total
    }
}
#[derive(Default)]
pub struct Photo {
    pub current: Option<Arc<Image>>,
    pub previous: Option<Arc<Image>>,
    pub index: usize,
    pub fade: Option<Instant>,
    pub change: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventPart {
    Title,
    Date,
    Time,
}
/// An event being written: it stays until it is saved or cancelled, wherever else is clicked.
pub struct EventDraft {
    pub title: String,
    pub date: Date,
    /// Minutes into the day; none lasts all day.
    pub time: Option<u32>,
    pub color: usize,
    /// The part being typed.
    pub part: EventPart,
}
impl EventDraft {
    pub fn new(event: Option<&Value>, day: Date) -> Self {
        let text = |key: &str| event.and_then(|e| e[key].as_str()).unwrap_or_default();
        Self {
            title: text("title").into(),
            date: Date::parse(text("date")).unwrap_or(day),
            time: minutes(text("time")),
            color: event.and_then(|e| e["color"].as_u64()).unwrap_or(0) as usize,
            part: EventPart::Title,
        }
    }
    fn stored_time(&self) -> String {
        self.time.map_or(String::new(), |t| format!("{:02}:{:02}", t / 60, t % 60))
    }
    /// A part as it is read, and as it is first typed over.
    pub fn shown(&self, part: EventPart) -> String {
        match part {
            EventPart::Title => self.title.clone(),
            EventPart::Date => time::day_label(self.date),
            EventPart::Time => time::display_event_time(&self.stored_time()),
        }
    }
    /// Takes what was typed over the part.
    pub fn capture(&mut self, text: &str, today: Date) -> Result<(), String> {
        if text == self.shown(self.part) {
            return Ok(());
        }
        match self.part {
            EventPart::Title => self.title = text.into(),
            EventPart::Date if text.trim().is_empty() => {}
            EventPart::Date => {
                self.date = time::parse_day(text, today, self.date).ok_or("Try a date such as 25 Dec, 25/12 or Friday")?;
            }
            EventPart::Time if matches!(text.trim().to_lowercase().as_str(), "" | "all day") => self.time = None,
            EventPart::Time => {
                let time = time::parse_event_time(text).ok_or("Try a time such as 9:30 or 5 pm, or nothing for all day")?;
                self.time = minutes(&time);
            }
        }
        Ok(())
    }
    /// Half an hour on or back. Before midnight it lasts all day, and from there it starts at nine.
    pub fn step_time(&mut self, later: bool) {
        self.time = match (self.time, later) {
            (None, _) => Some(9 * 60),
            (Some(t), true) => Some((t + 30).min(23 * 60 + 30)),
            (Some(t), false) => t.checked_sub(30),
        };
    }
    pub fn event(&self) -> Result<Value, String> {
        let title = self.title.trim();
        if title.is_empty() {
            return Err("What is it called?".into());
        }
        Ok(
            json!({"id":format!("event-{}",time::epoch_ms()),"title":title.chars().take(80).collect::<String>(),
            "date":self.date.key(),"time":self.stored_time(),"color":self.color.min(5)}),
        )
    }
}
fn minutes(stored: &str) -> Option<u32> {
    let (hour, minute) = stored.split_once(':')?;
    Some(hour.parse::<u32>().ok().filter(|h| *h < 24)? * 60 + minute.parse::<u32>().ok().filter(|m| *m < 60)?)
}

/// A stretch of text as it was drawn, and where it is in what it was drawn from.
pub struct Place {
    /// What a click on it does.
    pub hit: HitId,
    pub rect: Rect,
    /// In bytes.
    pub at: usize,
    pub text: String,
    pub style: TextStyle,
}
/// Where in the source of `hit`'s text `point` is, in bytes: on the nearest line, between the
/// nearest letters.
pub fn place(places: &[Place], hit: HitId, point: Point, text: &mut Text) -> Option<usize> {
    let beyond = |at: f32, from: f32, to: f32| (from - at).max(at - to).max(0.0);
    let place = places.iter().filter(|p| p.hit == hit).min_by(|a, b| {
        let far = |p: &Place| (beyond(point.y, p.rect.top, p.rect.bottom), beyond(point.x, p.rect.left, p.rect.right));
        far(a).partial_cmp(&far(b)).unwrap_or(std::cmp::Ordering::Equal)
    })?;
    let words = place.text.trim_end();
    let width = text.measure(words, &place.style).0;
    let rtl = words.chars().find(|c| c.is_alphabetic()).is_some_and(glaze_writing::foreign);
    let x = if rtl { place.rect.left + width - point.x } else { point.x - place.rect.left };
    let mut last = 0.0;
    for (i, c) in words.char_indices() {
        let next = text.measure(&words[..i + c.len_utf8()], &place.style).0;
        if x < (last + next) / 2.0 {
            return Some(place.at + i);
        }
        last = next;
    }
    Some(place.at + words.len())
}

/// The flat plate a glass widget draws itself while it is carried. The wallpaper engine draws
/// the glass, and always a little after the window has moved: under a moving widget it trails
/// the content, and every step costs a wallpaper frame. So the glass leaves when the widget is
/// picked up, and this plate fades out over the new glass once it has landed.
#[derive(Debug, Clone, Copy)]
pub struct Lift {
    /// What the glass looked like where it was picked up.
    pub color: glaze_ui::Rgba,
    /// When it came to rest. `None` while it moves.
    pub landed: Option<Instant>,
}

impl Lift {
    /// The new glass gets this long to show before the plate starts to go.
    const HOLD: f32 = 0.12;
    const FADE: f32 = 0.28;

    pub fn opacity(&self, now: Instant) -> f32 {
        self.landed.map_or(1.0, |at| {
            let left = 1.0 - (now.saturating_duration_since(at).as_secs_f32() - Self::HOLD) / Self::FADE;
            let left = left.clamp(0.0, 1.0);
            left * left * (3.0 - 2.0 * left)
        })
    }
}

pub struct Model {
    pub integration: crate::integrations::widgets::Model,
    pub scroll: f32,
    pub scroll_max: Cell<f32>,
    pub scroll_page: Cell<f32>,
    /// The scrollbar as last drawn, and how far into its thumb the pointer holds it.
    pub rail: Cell<Option<glaze_ui::Rail>>,
    pub rail_held: Option<f32>,
    /// Where a turned wheel takes the list, and when it last moved on.
    pub glide: Option<(f32, Instant)>,
    pub focus: Option<glaze_ui::HitId>,
    pub hover: Option<glaze_ui::HitId>,
    pub notice: Option<String>,
    /// Short-lived confirmation for quick settings changed outside edit mode.
    pub option_feedback: Option<(&'static str, Instant)>,
    /// Why the host holds this widget (Glaze paused, battery, a game…), shown in place of a
    /// loading message while it has no data yet; None while live.
    pub paused: Option<&'static str>,
    /// Edit mode's selection: this widget shows its handles and controls.
    pub edit_selected: bool,
    pub pressed: Option<glaze_ui::HitId>,
    pub action_at: Option<Instant>,
    pub action_hit: Option<glaze_ui::HitId>,
    pub flip_at: Option<Instant>,
    pub last_clock: Option<Stamp>,
    pub previous_clock: Option<Stamp>,
    pub placed: Placed,
    /// An explicit radius beats variant shapes such as the media pill.
    pub corner_override: Option<f32>,
    pub edge_override: Option<bool>,
    pub kind: Widget,
    pub data: Value,
    pub error: Option<String>,
    /// Failed fetches in a row: the first are tried again soon, the network may just be coming up.
    pub failures: u32,
    pub note: String,
    pub tasks: Vec<Task>,
    pub timer: Timer,
    pub events: Vec<Value>,
    /// The shared list's revision these events or tasks are from (`super::shared`).
    pub agenda: Option<u64>,
    pub event_draft: Option<EventDraft>,
    pub month: Date,
    pub selected: Date,
    pub stats: Option<SystemStats>,
    /// Quick toggles: what Windows reports, the number of the newest request (only its answer
    /// counts), and the tile being switched.
    pub switches: Option<super::switches::Switches>,
    pub switch_ask: u32,
    pub switching: Option<glaze_ui::HitId>,
    pub history: BTreeMap<String, VecDeque<f64>>,
    pub counts: BTreeMap<String, u32>,
    pub photo: Photo,
    pub icons: HashMap<usize, Arc<Image>>,
    pub artwork: Option<Arc<Image>>,
    pub artwork_backdrop: Option<Arc<Image>>,
    pub artwork_tint: Option<glaze_ui::Rgba>,
    pub spectrum: Vec<f32>,
    pub field: Option<TextField>,
    pub field_keyboard: bool,
    /// The note being written in `field`.
    pub writing: Option<super::writing::Writing>,
    /// Where the last click began, and the texts drawn under it, for the caret to go there.
    pub press_at: Option<Point>,
    pub places: RefCell<Vec<Place>>,
    /// The calendar shows only the chosen day, where a month has no room for its events.
    pub day_open: bool,
    /// Whether the last view had room for the chosen day's events.
    pub day_listed: Cell<bool>,
    pub task_edit: Option<usize>,
    pub quote_offset: usize,
    pub local_plate: bool,
    pub lift: Option<Lift>,
    pub visible: bool,
    pub dirty: bool,
    pub next: Option<Instant>,
    pub fetch_at: Option<Instant>,
    pub fetching: bool,
    pub generation: u64,
    pub counted: HashMap<usize, String>,
    pub save_at: Option<Instant>,
}
impl Model {
    /// Session completion credits move with the task when inserting/removing list entries.
    pub fn insert_counted(&mut self, at: usize) {
        self.counted = self
            .counted
            .drain()
            .map(|(index, day)| (index + usize::from(index >= at), day))
            .collect();
    }
    pub fn remove_counted(&mut self, at: usize) {
        self.counted = self
            .counted
            .drain()
            .filter_map(|(index, day)| {
                (index != at).then(|| (index - usize::from(index > at), day))
            })
            .collect();
    }
    pub fn new(placed: Placed, storage: &mut Storage, now: Stamp) -> anyhow::Result<Self> {
        let kind = Widget::of(&placed.widget)
            .or_else(|| plugin_face(&placed).map(|_| Widget::Plugin))
            .ok_or_else(|| anyhow::anyhow!("unknown native widget"))?;
        let id = &placed.instance;
        let note = if kind == Widget::Notes {
            // Before 0.6.15 the lines of an edited note ended as RichEdit ends them.
            storage.get(id, "text")?.as_str().unwrap_or_default().replace("\r\n", "\n").replace('\r', "\n")
        } else {
            String::new()
        };
        let tasks = if kind == Widget::Todo {
            super::shared::own_tasks(id, storage)?
        } else {
            Vec::new()
        };
        let timer = if kind == Widget::Timer {
            serde_json::from_value::<Timer>(storage.get(id, "state")?)
                .ok()
                .filter(Timer::valid)
        } else {
            None
        }
        .unwrap_or_else(|| Timer::idle(&placed.settings, "focus", 0));
        if kind == Widget::Calendar {
            super::shared::take_over(id, storage)?;
        }
        let mut data = if matches!(kind, Widget::Rss | Widget::Crypto) {
            storage.get(id, "cache")?
        } else if kind == Widget::Weather {
            kept_forecast(storage.get(id, "cache")?, &placed.settings, now.ms)
        } else {
            Value::Null
        };
        // Earlier crypto caches keyed quotes by coin id; expose the same stored values before
        // the first native fetch completes, without rewriting the user's cache on load.
        if kind == Widget::Crypto && data["coins"].is_null() && data["data"].is_object() {
            let coins:Vec<_>=placed.settings.get("coins").and_then(Value::as_array).into_iter().flatten().filter_map(|c|c["id"].as_str()).filter_map(|id|Some(json!({"id":id,"name":id,"price":data["data"][id]["price"].as_f64()?,"change":data["data"][id]["change"]}))).collect();
            data["coins"] = json!(coins);
        }
        Ok(Self {
            corner_override: None,
            edge_override: None,
            integration: Default::default(),
            scroll: 0.0,
            scroll_max: Cell::new(0.0),
            glide: None,
            scroll_page: Cell::new(100.0),
            rail: Cell::new(None),
            rail_held: None,
            focus: None,
            hover: None,
            notice: None,
            option_feedback: None,
            paused: None,
            edit_selected: false,
            pressed: None,
            action_at: None,
            action_hit: None,
            flip_at: None,
            last_clock: None,
            previous_clock: None,
            placed,
            kind,
            data,
            error: None,
            failures: 0,
            note,
            tasks,
            timer,
            events: Vec::new(),
            agenda: None,
            event_draft: None,
            month: now.date,
            selected: now.date,
            stats: None,
            switches: None,
            switch_ask: 0,
            switching: None,
            history: BTreeMap::new(),
            counts: BTreeMap::new(),
            photo: Photo::default(),
            icons: HashMap::new(),
            artwork: None,
            artwork_backdrop: None,
            artwork_tint: None,
            spectrum: Vec::new(),
            field: None,
            field_keyboard: false,
            writing: None,
            press_at: None,
            places: RefCell::default(),
            day_open: false,
            day_listed: Cell::new(true),
            task_edit: None,
            quote_offset: 0,
            local_plate: false,
            lift: None,
            visible: false,
            dirty: true,
            next: None,
            fetch_at: None,
            fetching: false,
            generation: 0,
            counted: HashMap::new(),
            save_at: None,
        })
    }
    pub fn str(&self, key: &str, default: &str) -> String {
        string(&self.placed.settings, key, default).into()
    }
    pub fn num(&self, key: &str, default: f64) -> f64 {
        number(&self.placed.settings, key, default)
    }
    pub fn stats_interval(&self) -> Duration {
        let value = self.str("interval", "2000");
        Duration::from_millis(match value.as_str() {
            "1000" => 1000,
            "5000" => 5000,
            _ => 2000,
        })
    }
    pub fn flag(&self, key: &str, default: bool) -> bool {
        flag(&self.placed.settings, key, default)
    }
    pub fn list(&self, key: &str) -> &[Value] {
        self.placed
            .settings
            .get(key)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
    pub fn photo_paths(&self) -> Vec<String> {
        (1..=6)
            .map(|i| self.str(&format!("image{i}"), ""))
            .filter(|s| !s.is_empty())
            .collect()
    }
    pub fn countdown(&self, now: Stamp) -> (i64, i64) {
        let date = Date::parse(&self.str("date", "")).unwrap_or_else(|| {
            let jan = Date {
                year: now.date.year,
                month: 1,
                day: 1,
            };
            if now.date == jan {
                jan
            } else {
                Date {
                    year: now.date.year + 1,
                    ..jan
                }
            }
        });
        let clock = self.str("time", "00:00");
        let (hour, minute) = clock
            .split_once(':')
            .and_then(|(h, m)| Some((h.parse::<u32>().ok()?, m.parse::<u32>().ok()?)))
            .filter(|(h, m)| *h < 24 && *m < 60)
            .unwrap_or((0, 0));
        let target = time::local_epoch(date, hour, minute).unwrap_or(now.ms);
        let start = Date::parse(&self.str("startDate", ""))
            .and_then(|d| time::local_epoch(d, 0, 0))
            .filter(|s| *s < target)
            .unwrap_or(target - 365 * 86_400_000);
        (target, start)
    }
    /// The wheel turned: a notch glides, a touchpad's small steps move at once.
    pub fn wheel(&mut self, delta: i16, now: Instant) {
        let by = glaze_ui::scroll::wheel_step(delta, 1.0, self.scroll_page.get());
        let from = self.glide.map_or(self.scroll, |(to, _)| to);
        let to = (from + by).clamp(0.0, self.scroll_max.get());
        if delta % 120 != 0 || glaze_ui::el::reduced_motion() {
            (self.scroll, self.glide) = (to, None);
        } else if to != self.scroll {
            self.glide = Some((to, self.glide.map_or(now, |(_, at)| at)));
        }
        self.hover = None;
        self.dirty = true;
    }

    /// Offers a pointer event to the scrollbar (`scale`: device px per px of the offset); whether
    /// it was the bar's.
    pub fn bar(&mut self, event: &glaze_ui::Event, scale: f32) -> bool {
        use glaze_ui::{Button, Event};
        let Some(rail) = self.rail.get() else {
            self.rail_held = None;
            return false;
        };
        let at = match (*event, self.rail_held) {
            (Event::Press(p, Button::Left), _) if rail.near(p.at) => {
                self.rail_held = Some(rail.hold(p.at));
                p.at
            }
            (Event::Move(p), Some(_)) => p.at,
            (Event::Release(_, Button::Left), Some(_)) => {
                self.rail_held = None;
                self.dirty = true;
                return true;
            }
            (Event::CaptureLost | Event::Cancelled | Event::Deactivated, Some(_)) => {
                self.rail_held = None;
                self.dirty = true;
                return false;
            }
            _ => return false,
        };
        let held = self.rail_held.unwrap_or_default();
        (self.scroll, self.glide) = (rail.offset(held, at) / scale, None);
        self.dirty = true;
        true
    }

    /// Moves a glide on to this frame: 90 % of the way after about 125 ms.
    pub fn glide_on(&mut self, now: Instant) {
        let Some((to, at)) = self.glide else { return };
        let left = to - self.scroll;
        if left.abs() < 0.5 {
            (self.scroll, self.glide) = (to, None);
        } else {
            self.scroll += left * (1.0 - (-18.0 * (now - at).as_secs_f32()).exp());
            self.glide = Some((to, now));
        }
    }

    /// A plugin's list glides or spins: it wants its next frame at once, and gets it with the
    /// display's refresh.
    pub fn face_moves(&self, now: Instant) -> bool {
        self.kind == Widget::Plugin && self.next.is_some_and(|at| at <= now + Duration::from_millis(25))
    }

    /// When a poll next has something to do for this widget. Only times the poll then clears
    /// count: every widget gets a redraw when Windows corrects its clock, and a covered one
    /// leaves it. Waiting on that passed time would wake the shell without a pause.
    pub fn deadline(&self, held: bool) -> Option<Instant> {
        let live = self.visible && !held;
        [
            self.next.filter(|_| live),
            self.fetch_at.filter(|_| live && !self.fetching),
            self.save_at,
            self.option_feedback.map(|(_, until)| until),
        ]
        .into_iter()
        .flatten()
        .min()
    }
    pub fn schedule(&mut self, now: Stamp, instant: Instant) {
        self.next = if !self.visible {
            None
        } else {
            match self.kind {
                Widget::Custom => self.integration.custom.next,
                Widget::Clock => Some(
                    instant
                        + time::clock_tick(
                            now.ms,
                            if self.flag("showSeconds", false)
                                && !matches!(
                                    self.str("variant", "desk").as_str(),
                                    "world" | "words"
                                )
                            {
                                1000
                            } else {
                                60_000
                            },
                        ),
                ),
                // Interpolate displayed progress; the shared provider remains event-driven.
                Widget::Media => (self.flag("progress", true)
                    && self.data["playing"].as_bool() == Some(true)
                    && self.data["duration"]
                        .as_f64()
                        .is_some_and(|duration| duration > 0.0))
                .then(|| instant + time::clock_tick(now.ms, 1000)),
                Widget::Calendar | Widget::Heatmap => Some(
                    instant + Duration::from_millis((now.midnight_after() - now.ms).max(1) as u64),
                ),
                Widget::Timer => self
                    .timer
                    .ends_at
                    .map(|_| instant + time::remaining_boundary(self.timer.left(now.ms), 1000)),
                Widget::Countdown => {
                    let (target, _) = self.countdown(now);
                    let left = target - now.ms;
                    let quantum = if self.flag("showSeconds", false) {
                        1000
                    } else {
                        60_000
                    };
                    Some(
                        instant
                            + if left > 0 {
                                time::remaining_boundary(left, quantum)
                            } else {
                                Duration::from_millis((now.midnight_after() - now.ms).max(1) as u64)
                            },
                    )
                }
                Widget::Quote => match self.str("mode", "daily").as_str() {
                    "click" => None,
                    "hourly" => Some(instant + time::boundary(now.ms, 3_600_000)),
                    _ => Some(
                        instant
                            + Duration::from_millis((now.midnight_after() - now.ms).max(1) as u64),
                    ),
                },
                Widget::Photo => {
                    if self.photo.fade.is_some() {
                        None
                    } else {
                        self.photo.change
                    }
                }
                Widget::Rss if self.flag("showTime", true) => self.data["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|item| item["published"].as_i64())
                    .filter_map(|published| {
                        let age = (now.ms / 1000 - published).max(0);
                        let quantum = match age {
                            0..3600 => 60_000,
                            3600..86400 => 3_600_000,
                            86400..604800 => 86_400_000,
                            _ => return None,
                        };
                        Some(instant + time::boundary(now.ms - published * 1000, quantum))
                    })
                    .min(),
                // A plugin face's `animated` spring is still moving: one more frame. Its `scroll`
                // panes ask for frames only while gliding or fading.
                Widget::Plugin => {
                    let spring = super::views::plugin::animated::moving()
                        .then(|| instant + glaze_ui::display_frame());
                    let scroll = super::views::plugin::scroll::next(&self.placed.instance, instant);
                    spring.into_iter().chain(scroll).min()
                }
                _ => None,
            }
        };
    }
    pub fn persist(&self, storage: &mut Storage) -> anyhow::Result<()> {
        match self.kind {
            Widget::Notes => storage.set(&self.placed.instance, "text", Some(json!(self.note))),
            Widget::Todo if super::shared::shares(self) => super::shared::keep_tasks(self),
            Widget::Todo => storage.set(
                &self.placed.instance,
                "items",
                Some(serde_json::to_value(&self.tasks)?),
            ),
            Widget::Timer => storage.set(
                &self.placed.instance,
                "state",
                Some(serde_json::to_value(&self.timer)?),
            ),
            _ => Ok(()),
        }
    }
}
pub fn string<'a>(settings: &'a Map<String, Value>, key: &str, default: &'a str) -> &'a str {
    settings.get(key).and_then(Value::as_str).unwrap_or(default)
}
pub fn number(settings: &Map<String, Value>, key: &str, default: f64) -> f64 {
    settings
        .get(key)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}
pub fn flag(settings: &Map<String, Value>, key: &str, default: bool) -> bool {
    settings
        .get(key)
        .and_then(Value::as_bool)
        .unwrap_or(default)
}

/// The SDK plugin face an instance shows: the plugin with the widget's id, and the face its
/// `variant` setting names (else the plugin's first face). Title and icon come from the manifest.
pub struct PluginFace {
    pub plugin: String,
    pub face: String,
    pub title: String,
    pub icon: String,
}

/// A widget id `<plugin>--<face>` (what the "+" picker places for component plugins) names the face
/// directly, so it never collides with a built-in of the plugin's name.
pub fn plugin_face(placed: &Placed) -> Option<PluginFace> {
    let (plugin, named) = match placed.widget.split_once("--") {
        Some((plugin, face)) => (plugin, Some(face)),
        None => (placed.widget.as_str(), None),
    };
    let (manifest, _) = glaze_widgets::registry::find_plugin(plugin)?;
    let face = match named {
        Some(named) => manifest.faces.iter().find(|f| f.id == named)?,
        None => {
            let wanted = placed.settings.get("variant").and_then(Value::as_str);
            wanted
                .and_then(|w| manifest.faces.iter().find(|f| f.id == w))
                .or(manifest.faces.first())?
        }
    };
    Some(PluginFace {
        plugin: manifest.id.clone(),
        face: face.id.clone(),
        title: format!("{} · {}", manifest.name, face.name),
        icon: face.icon.clone().unwrap_or_else(|| "more".into()),
    })
}
