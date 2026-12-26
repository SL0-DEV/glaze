//! What the bar's quieter modules show: the graphics card, drives, weather, screen brightness,
//! Bluetooth, the microphone, who is using the camera, lock keys, a timer and the sound's
//! spectrum. Each source exists only while a module on screen shows it, and the slow ones are
//! read on a worker thread.

use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use glaze_bars::actions::Topic;
use glaze_bars::apps::{Item, ItemWindow};
use glaze_bars::audio::{Side, Volume};
use glaze_bars::config::{BarsConfig, Graph, Module, ModuleOptions, ModuleRef, Units};
use glaze_bars::flyouts::notifications::Notification;
use glaze_bars::flyouts::lights;
use glaze_bars::flyouts::quick::{QuickLane, RadioKind};
use glaze_bars::privacy::{InUse, Privacy};
use glaze_bars::wake::Waker;
use glaze_config::agenda::Event;
use glaze_config::limits::{self, Account, Limit};
use glaze_ui::Image;
use glaze_plugin_weather::{client::OpenMeteo, location, service::Service};
use glaze_widgets::audio::{Capture, resample};
use glaze_widgets::stats::GpuCounters;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::WaitForSingleObject;

use super::services::{Endpoint, Latest, aligned, take_due};
use glaze_bars::flyouts::toggles::{Toggle, dnd};

/// Past readings a graph shows: a minute, at one every two seconds.
pub const PAST: usize = 30;
/// Columns of the spectrum.
pub const BANDS: usize = 14;
const LOAD_EVERY: u64 = 2000;
const DRIVES_EVERY: u64 = 60_000;
/// Brightness and Bluetooth can also change outside Glaze, without a word to us.
const SWITCHES_EVERY: u64 = 30_000;
const KEYS_EVERY: u64 = 1000;
const LIMITS_EVERY: u64 = 60_000;
/// From here on a limit is worth a word.
const SHORT: f64 = 90.0;
const WEATHER_EVERY: Duration = Duration::from_secs(15 * 60);
const WEATHER_RETRY: Duration = Duration::from_secs(3 * 60);
/// The spectrum repaints the bar at most this often.
const SPECTRUM_EVERY: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drive {
    pub letter: char,
    pub free: u64,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Weather {
    pub temperature: f64,
    pub feels: f64,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub rain: Option<f64>,
    pub humidity: f64,
    pub wind: String,
    pub sky: String,
    /// The weather plugin's symbol, such as `partly-cloudy-day`.
    pub symbol: String,
    pub place: String,
    /// The plugin's own answers, for the forecast a click opens.
    pub now: serde_json::Value,
    pub forecast: serde_json::Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Keys {
    pub caps: bool,
}

/// A countdown someone started from the bar, the launcher or the Clock app.
#[derive(Debug, Clone, PartialEq)]
pub struct Timer {
    /// May be empty.
    pub name: String,
    pub total: Duration,
    /// The Clock app's number for it, if it is one of its timers. Those ring by themselves.
    pub item: Option<u64>,
    state: Countdown,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Countdown {
    Until(Instant),
    Paused(Duration),
    Over,
}

impl Timer {
    pub fn start(name: &str, total: Duration, now: Instant) -> Self {
        Self { name: name.into(), total, item: None, state: Countdown::Until(now + total) }
    }

    /// The timer in the Clock app's file that ends first; with none running, `shown` if it pauses.
    pub fn of_clock(file: &str, shown: Option<u64>, now: Instant, now_ms: i64) -> Option<Self> {
        let file: serde_json::Value = serde_json::from_str(file).ok()?;
        let timers = file["items"].as_array()?.iter().filter_map(|item| {
            let id = item["id"].as_u64()?;
            let timer = item["kind"].get("Timer")?;
            let ms = |ms: i64| Duration::from_millis(ms.max(0) as u64);
            let state = match item["due"].as_i64() {
                Some(due) if due > now_ms => Countdown::Until(now + ms(due - now_ms)),
                Some(_) => return None,
                None => Countdown::Paused(ms(timer["left"].as_i64().filter(|left| *left > 0 && shown == Some(id))?)),
            };
            let name = item["name"].as_str().filter(|name| *name != "Timer").unwrap_or_default();
            Some(Self { name: name.into(), total: ms(timer["length"].as_i64()?), item: Some(id), state })
        });
        timers.min_by_key(|timer| (timer.paused(), timer.left(now)))
    }

    pub fn left(&self, now: Instant) -> Duration {
        match self.state {
            Countdown::Until(end) => end.saturating_duration_since(now),
            Countdown::Paused(left) => left,
            Countdown::Over => Duration::ZERO,
        }
    }

    pub fn over(&self) -> bool {
        self.state == Countdown::Over
    }

    pub fn paused(&self) -> bool {
        matches!(self.state, Countdown::Paused(_))
    }

    /// Pauses it, or goes on.
    pub fn pause(&mut self, now: Instant) {
        self.state = match self.state {
            Countdown::Until(_) => Countdown::Paused(self.left(now)),
            Countdown::Paused(left) => Countdown::Until(now + left),
            Countdown::Over => Countdown::Over,
        };
    }

    pub fn add(&mut self, more: Duration, now: Instant) {
        let left = self.left(now) + more;
        self.total = self.total.max(left);
        self.state = if self.paused() { Countdown::Paused(left) } else { Countdown::Until(now + left) };
    }

    /// How much of it has passed, in percent.
    pub fn passed(&self, now: Instant) -> f64 {
        100.0 - 100.0 * self.left(now).as_secs_f64() / self.total.as_secs_f64().max(1.0)
    }

    /// When its text changes next.
    pub fn next(&self, now: Instant) -> Option<Instant> {
        let Countdown::Until(end) = self.state else { return None };
        let left = end.saturating_duration_since(now);
        Some(now + Duration::from_nanos(u64::from(left.subsec_nanos())).max(Duration::from_millis(5)))
    }
}

/// The last readings of the loads, oldest first, in percent.
#[derive(Debug, Clone, Default)]
pub struct Past {
    pub cpu: VecDeque<f32>,
    pub memory: VecDeque<f32>,
    pub gpu: VecDeque<f32>,
}

impl Past {
    pub fn push(line: &mut VecDeque<f32>, value: f64) {
        if line.len() == PAST {
            line.pop_front();
        }
        line.push_back(value as f32);
    }
}

#[derive(Default)]
pub struct Readings {
    pub microphone: Option<Volume>,
    pub gpu: Option<f64>,
    pub drives: Vec<Drive>,
    pub weather: Option<Weather>,
    /// Percent; `None` when no display lets us change it.
    pub brightness: Option<u32>,
    pub bluetooth: Option<bool>,
    pub dnd: Option<bool>,
    pub in_use: Vec<InUse>,
    pub keys: Keys,
    pub timer: Option<Timer>,
    /// [`BANDS`] levels from 0 to 1, low sounds first. Empty: nothing has played yet.
    pub spectrum: Vec<f32>,
    pub awake: bool,
    /// Windows' own light or dark, for the bar's switch.
    pub dark: bool,
    pub past: Past,
    /// The open apps, for a bar that lists them.
    pub running: Vec<Item>,
    /// The volume just changed: the live pill shows it until then.
    pub heard: Option<Instant>,
    /// The song's picture, for the live pill.
    pub cover: Option<Arc<Image>>,
    /// What was just said, while the live pill shows it.
    pub message: Option<Message>,
    /// The next plan that is near, and the minutes until it starts.
    pub near: Option<(Event, i64)>,
    /// The AI subscriptions, as their programs last wrote them down.
    pub limits: Vec<Account>,
    /// A limit that just got short: whose, and what of it.
    pub short: Option<(String, String)>,
    /// How many things are on the shelf.
    pub shelf: usize,
}

/// A notification in the live pill.
#[derive(Debug, Clone)]
pub struct Message {
    pub note: Notification,
    pub icon: Option<Arc<Image>>,
    /// The sign-in code in it.
    pub code: Option<String>,
    pub copied: bool,
    pub until: Instant,
}

impl Readings {
    /// Something for every module to say, for previews.
    pub fn sample() -> Self {
        let app = |name: &str, path: &str, hwnd: isize| Item {
            key: path.into(),
            name: name.into(),
            path: path.into(),
            icon: None,
            pinned: false,
            windows: vec![ItemWindow {
                hwnd,
                title: name.into(),
                active: hwnd == 1,
                minimized: false,
                attention: false,
            }],
            aumid: None,
            exe: None,
        };
        let account = |id: &str, name: &str, all: &[(&str, f64)]| Account {
            id: id.into(),
            name: name.into(),
            checked: 0,
            limits: all.iter().map(|(name, used)| Limit { name: (*name).into(), used: *used, resets: None, lasts: None }).collect(),
        };
        let wave = |turn: f32, base: f32, by: f32| -> VecDeque<f32> {
            (0..PAST).map(|i| base + by * (i as f32 * turn).sin()).collect()
        };
        Self {
            microphone: Some(Volume { level: 0.8, muted: false }),
            gpu: Some(24.0),
            drives: ('A'..='Z').map(|letter| Drive { letter, free: 412 << 30, total: 931 << 30 }).collect(),
            weather: Some(Weather {
                temperature: 18.0,
                feels: 17.0,
                high: Some(21.0),
                low: Some(12.0),
                rain: Some(20.0),
                humidity: 62.0,
                wind: "14 km/h".into(),
                sky: "Partly cloudy".into(),
                symbol: "partly-cloudy-day".into(),
                place: "Home".into(),
                ..Default::default()
            }),
            brightness: Some(70),
            bluetooth: Some(true),
            dnd: Some(false),
            spectrum: (0..BANDS).map(|i| 0.2 + 0.7 * (i as f32 * 1.7).sin().abs()).collect(),
            past: Past { cpu: wave(0.45, 40.0, 22.0), memory: wave(0.1, 52.0, 6.0), gpu: wave(0.7, 30.0, 18.0) },
            limits: vec![
                account("claude", "Claude", &[("5 hours", 38.0), ("Week", 25.0)]),
                account("codex", "Codex", &[("Week", 84.0)]),
            ],
            shelf: 3,
            running: vec![app("File Explorer", r"C:\Windows\explorer.exe", 1), app("Notepad", r"C:\Windows\notepad.exe", 2)],
            ..Default::default()
        }
    }
}

/// What the worker is asked to do.
enum Ask {
    Gpu,
    Drives(Vec<char>),
    Switches,
    /// All screens to this level ([`lights::linked`]).
    Brightness(u32),
    /// The other way.
    Bluetooth,
    Dnd,
    Limits,
}

enum Answer {
    Gpu(Option<f64>),
    Drives(Vec<Drive>),
    Switches { brightness: Option<u32>, bluetooth: Option<bool>, dnd: Option<bool> },
    /// One [`Ask::Brightness`] is done.
    Brightness(Option<u32>),
    Weather(Option<Weather>),
    Spectrum(Vec<f32>),
    Limits(Vec<Account>),
}

/// Where the weather is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    city: Option<String>,
    units: Units,
}

pub struct Sources {
    waker: Waker,
    answers: Receiver<Answer>,
    tell: Sender<Answer>,
    worker: Option<Sender<Ask>>,
    pub(super) microphone: Option<Endpoint>,
    privacy: Option<(Privacy, Latest<Vec<InUse>>)>,
    capture: Option<Capture>,
    topics: BTreeSet<Topic>,
    letters: Vec<char>,
    place: Option<Place>,
    /// A line or columns of the past are on screen, so every reading counts.
    pub graphs: bool,
    gpu_due: Option<Instant>,
    drives_due: Option<Instant>,
    switches_due: Option<Instant>,
    keys_due: Option<Instant>,
    weather_due: Option<Instant>,
    timer_due: Option<Instant>,
    /// The notches the screens haven't followed yet.
    brightening: usize,
    limits_due: Option<Instant>,
}

impl Sources {
    pub fn new(waker: Waker) -> Self {
        let (tell, answers) = mpsc::channel();
        Self {
            waker,
            answers,
            tell,
            worker: None,
            microphone: None,
            privacy: None,
            capture: None,
            topics: BTreeSet::new(),
            letters: Vec::new(),
            place: None,
            graphs: false,
            gpu_due: None,
            drives_due: None,
            switches_due: None,
            keys_due: None,
            weather_due: None,
            timer_due: None,
            brightening: 0,
            limits_due: None,
        }
    }

    /// Starts and stops the sources for what the visible bars show.
    pub fn subscribe(&mut self, topics: &BTreeSet<Topic>, configs: &[&BarsConfig], now: Instant, model: &mut Readings) {
        let on = |t| topics.contains(&t);
        let options = |module| {
            configs.iter().filter_map(move |c| c.modules.get(&ModuleRef::Builtin(module)))
        };
        self.graphs = configs
            .iter()
            .flat_map(|c| c.modules.values())
            .any(|o| matches!(o.graph, Some(Graph::Line | Graph::Bars)));
        let mut letters: Vec<char> = options(Module::Disk).filter_map(|o| o.drive).map(|d| d.to_ascii_uppercase()).collect();
        if letters.is_empty() {
            letters.push(system_drive());
        }
        letters.sort_unstable();
        letters.dedup();
        if letters != self.letters {
            self.letters = letters;
            self.drives_due = on(Topic::Disk).then_some(now);
        }
        let place = on(Topic::Weather).then(|| Place::of(options(Module::Weather).next()));
        if place != self.place {
            self.weather_due = place.is_some().then_some(now);
            self.place = place;
        }
        if *topics == self.topics {
            return;
        }
        if on(Topic::Microphone) != self.microphone.is_some() {
            self.microphone = on(Topic::Microphone).then(|| Endpoint::new(Side::Microphone, self.waker.clone()));
            model.microphone = None;
        }
        if on(Topic::Privacy) != self.privacy.is_some() {
            self.privacy = on(Topic::Privacy).then(Privacy::watch).flatten().map(|watch| {
                let source = Latest::new(self.waker.clone(), || {
                    let reader = Privacy::watch();
                    move || reader.as_ref().map(Privacy::read).unwrap_or_default()
                });
                source.refresh();
                (watch, source)
            });
            model.in_use.clear();
        }
        if on(Topic::Spectrum) != self.capture.is_some() {
            self.capture = on(Topic::Spectrum).then(|| self.listen()).flatten();
            model.spectrum.clear();
        }
        let fresh = |topic, due: &mut Option<Instant>| {
            if !topics.contains(&topic) {
                *due = None;
            } else if due.is_none() {
                *due = Some(now);
            }
        };
        fresh(Topic::Gpu, &mut self.gpu_due);
        fresh(Topic::Disk, &mut self.drives_due);
        fresh(Topic::Quick, &mut self.switches_due);
        fresh(Topic::Keys, &mut self.keys_due);
        fresh(Topic::Limits, &mut self.limits_due);
        if !(on(Topic::Gpu) || on(Topic::Disk) || on(Topic::Quick) || on(Topic::Limits)) {
            self.worker = None;
        }
        // A line that jumps over the time it wasn't measured would lie.
        if !on(Topic::Gpu) {
            model.past.gpu.clear();
        }
        if !on(Topic::Stats) {
            model.past.cpu.clear();
            model.past.memory.clear();
        }
        self.topics.clone_from(topics);
    }

    pub fn handle(&self) -> Option<HANDLE> {
        self.privacy.as_ref().map(|(watch, _)| watch.event())
    }

    pub fn deadline(&self) -> Option<Instant> {
        [self.gpu_due, self.drives_due, self.switches_due, self.keys_due, self.weather_due, self.timer_due, self.limits_due]
            .into_iter()
            .flatten()
            .min()
    }

    /// Takes in what arrived and asks for what is due. The topics to repaint.
    pub fn tick(&mut self, now: Instant, model: &mut Readings) -> BTreeSet<Topic> {
        let mut changed = BTreeSet::new();
        while let Ok(answer) = self.answers.try_recv() {
            match answer {
                Answer::Gpu(gpu) => {
                    if let Some(load) = gpu {
                        Past::push(&mut model.past.gpu, load);
                    }
                    let shown = |v: Option<f64>| v.map(f64::round);
                    if self.graphs || shown(gpu) != shown(model.gpu) {
                        changed.insert(Topic::Gpu);
                    }
                    model.gpu = gpu;
                }
                Answer::Drives(drives) => {
                    if model.drives != drives {
                        changed.insert(Topic::Disk);
                    }
                    model.drives = drives;
                }
                Answer::Brightness(brightness) => {
                    self.brightening = self.brightening.saturating_sub(1);
                    // The level already shown is that of the last notch.
                    if self.brightening == 0 && model.brightness != brightness {
                        model.brightness = brightness;
                        changed.insert(Topic::Quick);
                    }
                }
                Answer::Switches { brightness, bluetooth, dnd } => {
                    let brightness = if self.brightening == 0 { brightness } else { model.brightness };
                    if (model.brightness, model.bluetooth, model.dnd) != (brightness, bluetooth, dnd) {
                        changed.insert(Topic::Quick);
                    }
                    (model.brightness, model.bluetooth, model.dnd) = (brightness, bluetooth, dnd);
                }
                Answer::Weather(weather) => {
                    self.weather_due = self
                        .place
                        .is_some()
                        .then_some(now + if weather.is_some() { WEATHER_EVERY } else { WEATHER_RETRY });
                    if weather.is_some() && weather != model.weather {
                        model.weather = weather;
                        changed.insert(Topic::Weather);
                    }
                }
                Answer::Limits(limits) => {
                    if limits != model.limits {
                        model.short = newly_short(&model.limits, &limits).or(model.short.take());
                        model.limits = limits;
                        changed.insert(Topic::Limits);
                    }
                }
                // One that was still on its way when the module went.
                Answer::Spectrum(_) if self.capture.is_none() => {}
                Answer::Spectrum(bands) => {
                    model.spectrum = bands;
                    changed.insert(Topic::Spectrum);
                }
            }
        }
        if let Some((privacy, source)) = &self.privacy {
            // SAFETY: the subscription keeps the event alive.
            if unsafe { WaitForSingleObject(privacy.event(), 0) } == WAIT_OBJECT_0 {
                privacy.rearm();
                source.refresh();
            }
            if let Some(in_use) = source.take() && in_use != model.in_use {
                model.in_use = in_use;
                changed.insert(Topic::Privacy);
            }
        }
        if self.topics.contains(&Topic::Awake) && model.awake != crate::awake::on() {
            model.awake = !model.awake;
            changed.insert(Topic::Awake);
        }
        if take_due(&mut self.gpu_due, now) {
            self.ask(Ask::Gpu);
            self.gpu_due = Some(now + aligned(LOAD_EVERY));
        }
        if take_due(&mut self.drives_due, now) {
            self.ask(Ask::Drives(self.letters.clone()));
            self.drives_due = Some(now + aligned(DRIVES_EVERY));
        }
        if take_due(&mut self.switches_due, now) {
            self.ask(Ask::Switches);
            self.switches_due = Some(now + aligned(SWITCHES_EVERY));
        }
        if take_due(&mut self.limits_due, now) {
            self.ask(Ask::Limits);
            self.limits_due = Some(now + aligned(LIMITS_EVERY));
        }
        if take_due(&mut self.keys_due, now) {
            let keys = keys();
            if keys != model.keys {
                model.keys = keys;
                changed.insert(Topic::Keys);
            }
            self.keys_due = Some(now + aligned(KEYS_EVERY));
        }
        if take_due(&mut self.weather_due, now)
            && let Some(place) = self.place.clone()
        {
            // Until its answer comes there is nothing else to ask.
            let (tell, waker) = (self.tell.clone(), self.waker.clone());
            let asked = std::thread::Builder::new().name("bar weather".into()).spawn(move || {
                let weather = place.fetch().inspect_err(|e| log::info!("the bar's weather: {e}")).ok();
                let _ = tell.send(Answer::Weather(weather));
                waker.wake();
            });
            if asked.is_err() {
                self.weather_due = Some(now + WEATHER_RETRY);
            }
        }
        if take_due(&mut self.timer_due, now) {
            self.count(now, model);
            changed.insert(Topic::Timer);
        }
        changed
    }

    /// Follows the timer after it was started, paused or stopped, or once its next second is up.
    pub fn count(&mut self, now: Instant, model: &mut Readings) {
        if let Some(timer) = &mut model.timer
            && matches!(timer.state, Countdown::Until(end) if end <= now)
        {
            if timer.item.is_some() {
                model.timer = None;
            } else {
                timer.state = Countdown::Over;
                ring();
            }
        }
        self.timer_due = model.timer.as_ref().and_then(|t| t.next(now));
    }

    pub fn brighten(&mut self, by: i32, model: &mut Readings) {
        // Shown at once: a display can take a tenth of a second to answer.
        let Some(level) = model.brightness else { return };
        let level = (level as i32 + by).clamp(0, 100) as u32;
        model.brightness = Some(level);
        self.brightening += 1;
        self.ask(Ask::Brightness(level));
    }

    pub fn toggle_bluetooth(&mut self, model: &mut Readings) {
        model.bluetooth = model.bluetooth.map(|on| !on);
        self.ask(Ask::Bluetooth);
    }

    pub fn toggle_dnd(&mut self, model: &mut Readings) {
        model.dnd = model.dnd.map(|on| !on);
        self.ask(Ask::Dnd);
    }

    pub fn change_microphone(&self, delta: Option<f32>, toggle_mute: bool) {
        let temporary;
        let mic = match &self.microphone {
            Some(mic) => mic,
            None => {
                temporary = Endpoint::new(Side::Microphone, self.waker.clone());
                &temporary
            }
        };
        mic.change(delta, toggle_mute);
    }

    fn ask(&mut self, ask: Ask) {
        let worker = self.worker.get_or_insert_with(|| worker(self.tell.clone(), self.waker.clone()));
        let _ = worker.send(ask);
    }

    fn listen(&self) -> Option<Capture> {
        let (tell, waker) = (self.tell.clone(), self.waker.clone());
        let mut last: Option<Instant> = None;
        Capture::spawn(move |frame| {
            let silent = frame.iter().all(|level| *level == 0.0);
            if silent || last.is_none_or(|at| at.elapsed() >= SPECTRUM_EVERY) {
                last = Some(Instant::now());
                let _ = tell.send(Answer::Spectrum(resample(&frame, BANDS)));
                waker.wake();
            }
        })
        .inspect_err(|e| log::warn!("the sound bars: {e}"))
        .ok()
    }
}

/// The limit that reached [`SHORT`] between two readings: whose, and what of it.
fn newly_short(before: &[Account], after: &[Account]) -> Option<(String, String)> {
    after.iter().find_map(|account| {
        let known = before.iter().find(|a| a.name == account.name)?;
        let was = |name: &str| known.limits.iter().find(|l| l.name == name).is_some_and(|l| l.used < SHORT);
        let limit = account.limits.iter().find(|l| l.used >= SHORT && was(&l.name))?;
        Some((account.name.clone(), crate::flyouts::limits::short(limit, limits::now())))
    })
}

/// Reads what may take a while. It ends when its sender goes.
fn worker(tell: Sender<Answer>, waker: Waker) -> Sender<Ask> {
    let (ask, asked) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("bar readings".into()).spawn(move || {
        let (mut gpu, mut quick) = (None, None);
        for ask in asked {
            let answer = match ask {
                Ask::Gpu => {
                    let counters: &mut Option<GpuCounters> = gpu.get_or_insert_with(GpuCounters::open);
                    Answer::Gpu(counters.as_mut().and_then(GpuCounters::read))
                }
                Ask::Drives(letters) => Answer::Drives(letters.into_iter().filter_map(drive).collect()),
                Ask::Limits => Answer::Limits(limits::read()),
                Ask::Brightness(level) => {
                    let lane: &mut QuickLane = quick.get_or_insert_with(QuickLane::new);
                    if let Err(error) = lane.set_brightness(level) {
                        log::warn!("brightness from the bar: {error}");
                    }
                    Answer::Brightness(lights::level(&lane.lights.known()))
                }
                Ask::Switches | Ask::Bluetooth | Ask::Dnd => {
                    let lane: &mut QuickLane = quick.get_or_insert_with(QuickLane::new);
                    let before = lane.read();
                    let bluetooth = before.radios.iter().find(|r| r.kind == RadioKind::Bluetooth).map(|r| r.on);
                    let brightness = lights::level(&before.lights);
                    let mut now = (bluetooth, dnd::read());
                    let result = match ask {
                        Ask::Bluetooth => bluetooth.map_or(Ok(()), |on| {
                            now.0 = Some(!on);
                            lane.set_radio(RadioKind::Bluetooth, !on)
                        }),
                        Ask::Dnd => now.1.map_or(Ok(()), |on| {
                            now.1 = Some(!on);
                            Toggle::Dnd.set(!on)
                        }),
                        _ => Ok(()),
                    };
                    if let Err(error) = result {
                        log::warn!("a switch on the bar: {error}");
                        now = (bluetooth, dnd::read());
                    }
                    Answer::Switches { brightness, bluetooth: now.0, dnd: now.1 }
                }
            };
            if tell.send(answer).is_err() {
                return;
            }
            waker.wake();
        }
    });
    if let Err(e) = spawned {
        log::warn!("no thread for the bar's readings: {e}");
    }
    ask
}

impl Place {
    fn of(options: Option<&ModuleOptions>) -> Self {
        Self {
            city: options
                .and_then(|o| o.place.as_deref())
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_owned),
            units: options.and_then(|o| o.units).unwrap_or_else(region_units),
        }
    }

    fn fetch(&self) -> Result<Weather, String> {
        let _apartment = location::native::Apartment::new().ok();
        let service = Service::new(OpenMeteo::new(), Duration::from_secs(600));
        if let Ok(dir) = glaze_widgets::files::user("plugin-data/weather") {
            let _ = service.initialize(&serde_json::json!({ "dataDir": dir }));
        }
        let units = match self.units {
            Units::Metric => "metric",
            Units::Imperial => "imperial",
        };
        let mut params = serde_json::json!({ "units": units, "days": 6 });
        if let Some(city) = &self.city {
            params["city"] = city.as_str().into();
        }
        let current = service.call("current", &params).map_err(|e| e.message)?;
        let forecast = service.call("forecast", &params).map_err(|e| e.message)?;
        Ok(weather(&current, &forecast))
    }
}

fn weather(current: &serde_json::Value, forecast: &serde_json::Value) -> Weather {
    let number = |v: &serde_json::Value| v.as_f64();
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_owned();
    let today = &forecast["days"][0];
    Weather {
        temperature: number(&current["temperature"]).unwrap_or_default(),
        feels: number(&current["apparent"]).unwrap_or_default(),
        high: number(&today["max"]),
        low: number(&today["min"]),
        rain: number(&today["precipitation_probability"]),
        humidity: number(&current["humidity"]).unwrap_or_default(),
        wind: format!("{:.0} {}", number(&current["wind"]).unwrap_or_default(), text(&current["units"]["speed"])),
        sky: text(&current["condition"]),
        symbol: text(&current["icon"]),
        place: text(&current["location"]["name"]),
        now: current.clone(),
        forecast: forecast.clone(),
    }
}

/// Fahrenheit and miles where Windows' region measures so.
fn region_units() -> Units {
    use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_IMEASURE};
    let mut measure = [0u16; 4];
    // SAFETY: a buffer that outlives the call; no name means the user's locale.
    let len = unsafe { GetLocaleInfoEx(windows::core::PCWSTR::null(), LOCALE_IMEASURE, Some(&mut measure)) };
    if len > 0 && measure[0] == u16::from(b'1') { Units::Imperial } else { Units::Metric }
}

pub fn system_drive() -> char {
    std::env::var("SystemDrive")
        .ok()
        .and_then(|d| d.chars().next())
        .filter(char::is_ascii_alphabetic)
        .map_or('C', |d| d.to_ascii_uppercase())
}

fn drive(letter: char) -> Option<Drive> {
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let (mut free, mut total) = (0, 0);
    // SAFETY: the out-pointers outlive the call.
    unsafe {
        GetDiskFreeSpaceExW(&windows::core::HSTRING::from(format!("{letter}:\\")), Some(&mut free), Some(&mut total), None)
    }
    .ok()?;
    Some(Drive { letter, free, total })
}

fn keys() -> Keys {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL};
    // SAFETY: a read-only query of this thread's view of the keyboard.
    Keys { caps: unsafe { GetKeyState(i32::from(VK_CAPITAL.0)) } & 1 != 0 }
}

/// The sound of a finished timer: Windows' own, as loud as the user set it.
pub fn ring() {
    use windows::Win32::System::Diagnostics::Debug::MessageBeep;
    use windows::Win32::UI::WindowsAndMessaging::MB_ICONEXCLAMATION;
    // SAFETY: plays a system sound without waiting for it.
    let _ = unsafe { MessageBeep(MB_ICONEXCLAMATION) };
}

/// Such as `3 d 4 h`, or `12 min` in the first hour.
pub fn uptime() -> String {
    // SAFETY: no preconditions.
    let minutes = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() } / 60_000;
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (days, hours) {
        (0, 0) => format!("{minutes} min"),
        (0, _) => format!("{hours} h {minutes} min"),
        _ => format!("{days} d {hours} h"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timer_counts_down_pauses_and_takes_more_time() {
        let start = Instant::now();
        let minute = Duration::from_secs(60);
        let mut timer = Timer::start("", 5 * minute, start);
        assert_eq!(timer.left(start + minute), 4 * minute);
        assert_eq!(timer.passed(start + minute).round(), 20.0);
        timer.pause(start + minute);
        assert!(timer.paused());
        assert_eq!(timer.left(start + 3 * minute), 4 * minute, "time stands still");
        timer.pause(start + 3 * minute);
        assert_eq!(timer.left(start + 4 * minute), 3 * minute);
        timer.add(5 * minute, start + 4 * minute);
        assert_eq!((timer.left(start + 4 * minute), timer.total), (8 * minute, 8 * minute));
        let next = timer.next(start + 4 * minute + Duration::from_millis(300)).unwrap();
        assert_eq!(next - start - 4 * minute, Duration::from_secs(1), "wakes when the second changes");
    }

    #[test]
    fn the_clock_app_s_next_timer_shows() {
        let now = Instant::now();
        let file = r#"{"items": [
            {"id": 1, "name": "Alarm", "due": 2000, "kind": {"Alarm": {"minute": 450, "days": 0}}},
            {"id": 2, "name": "Tea", "due": 61000, "kind": {"Timer": {"length": 240000, "left": 240000, "focus": null}}},
            {"id": 3, "name": "Timer", "due": 31000, "kind": {"Timer": {"length": 60000, "left": 60000, "focus": null}}},
            {"id": 4, "name": "Done", "due": null, "kind": {"Timer": {"length": 60000, "left": 0, "focus": null}}},
            {"id": 5, "name": "Pasta", "due": null, "kind": {"Timer": {"length": 60000, "left": 5000, "focus": null}}}
        ]}"#;
        let next = |shown, ms| {
            Timer::of_clock(file, shown, now, ms).map(|t| (t.item.unwrap(), t.name.clone(), t.left(now).as_secs(), t.paused()))
        };
        assert_eq!(next(None, 1000), Some((3, String::new(), 30, false)));
        assert_eq!(next(Some(3), 31000), Some((2, "Tea".into(), 30, false)));
        assert_eq!(next(None, 70000), None, "one that pauses doesn't come by itself");
        assert_eq!(next(Some(5), 70000), Some((5, "Pasta".into(), 5, true)), "one paused here stays");
        assert_eq!(Timer::of_clock("{", None, now, 0), None);
    }

    #[test]
    fn a_line_keeps_a_minute() {
        let mut line = VecDeque::new();
        for i in 0..PAST + 5 {
            Past::push(&mut line, i as f64);
        }
        assert_eq!((line.len(), line[0]), (PAST, 5.0));
    }

    #[test]
    fn a_limit_is_said_to_be_short_once() {
        let at = |used: f64| vec![Account {
            id: "codex".into(),
            name: "Codex".into(),
            checked: 0,
            limits: vec![Limit { name: "Week".into(), used, resets: None, lasts: None }],
        }];
        assert_eq!(newly_short(&[], &at(95.0)), None, "not when Glaze starts");
        assert_eq!(newly_short(&at(70.0), &at(89.0)), None);
        assert_eq!(newly_short(&at(89.0), &at(91.0)), Some(("Codex".into(), "91% of the week is used".into())));
        assert_eq!(newly_short(&at(91.0), &at(93.0)), None);
    }

    #[test]
    fn weather_reads_what_the_plugin_answers() {
        let current = serde_json::json!({
            "location": { "name": "Leeds" }, "units": { "speed": "km/h" }, "temperature": 11.6,
            "apparent": 9.8, "humidity": 71.0, "wind": 14.2, "condition": "Light rain", "icon": "rain"
        });
        let forecast = serde_json::json!({ "days": [{ "min": 6.4, "max": 12.9, "precipitation_probability": 80.0 }] });
        let w = weather(&current, &forecast);
        assert_eq!((w.place.as_str(), w.sky.as_str(), w.symbol.as_str(), w.wind.as_str()), ("Leeds", "Light rain", "rain", "14 km/h"));
        assert_eq!((w.high, w.low, w.rain), (Some(12.9), Some(6.4), Some(80.0)));
    }
}
