//! The screens. Anything that could leave a person without a picture is tried first and goes
//! back by itself unless they say to keep it.
mod arrange;

use crate::{
    app::App,
    pages::Page,
    reg::{self, Hive},
    setting::{Group, Kind, Setting},
    ui,
};
use anyhow::{Context, Error, Result, ensure};
use glaze_app::{
    glaze_ui::icons::Icon,
    kit::Dialog,
};
use glaze_bars::flyouts::{lights::Light, quick::QuickLane, toggles::night_light};
use std::{
    cell::RefCell,
    sync::mpsc::{self, Sender},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Devices::Display::*,
        Foundation::POINTL,
        Graphics::Gdi::{DEVMODEW, ENUM_DISPLAY_SETTINGS_MODE, EnumDisplaySettingsExW},
    },
    core::HSTRING,
};

const GAMES: &str = r"Software\Microsoft\DirectX\UserGpuPreferences";
/// How long a try lasts without an answer.
const TRY: Duration = Duration::from_secs(15);
/// In the place of a signal: Windows picks it (`DISPLAYCONFIG_PATH_MODE_IDX_INVALID`).
const NO_MODE: u32 = u32::MAX;
/// Every size Windows offers for text and apps, in percent.
const SCALES: [u32; 12] = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];
const TURNS: [&str; 4] = ["Not turned", "To the left", "Upside down", "To the right"];
const TOGETHER: [(&str, SET_DISPLAY_CONFIG_FLAGS); 4] = [
    ("Extend across them", SDC_TOPOLOGY_EXTEND),
    ("The same on each", SDC_TOPOLOGY_CLONE),
    ("Only the first", SDC_TOPOLOGY_INTERNAL),
    ("Only the second", SDC_TOPOLOGY_EXTERNAL),
];

/// One of the switches Windows keeps together in one text: `VRROptimizeEnable=1;Swap…=1;`.
fn game(name: &str) -> bool {
    let all = reg::text(Hive::User, GAMES, "DirectXUserGlobalSettings").unwrap_or_default();
    all.split(';').any(|part| part.split_once('=') == Some((name, "1")))
}
fn set_game(name: &str, on: bool) -> Result<()> {
    let all = reg::text(Hive::User, GAMES, "DirectXUserGlobalSettings").unwrap_or_default();
    reg::set_text(Hive::User, GAMES, "DirectXUserGlobalSettings", &with_game(&all, name, on))
}
fn with_game(all: &str, name: &str, on: bool) -> String {
    let others = all.split(';').filter(|part| !part.is_empty() && part.split('=').next() != Some(name));
    others.map(str::to_owned).chain([format!("{name}={}", u8::from(on))]).map(|part| part + ";").collect()
}

pub const GROUPS: &[Group] = &[
    Group {
        title: "Light",
        settings: &[Setting {
            id: "night-light",
            label: "Night light",
            detail: "Warmer colors, easier on the eyes in the evening.",
            words: "blue light filter warm color temperature",
            kind: Kind::Switch(night_light::read, |on| night_light::set(on).map_err(Error::msg)),
        }],
    },
    Group {
        title: "Games in a window",
        settings: &[
            Setting {
                id: "windowed-games",
                label: "Faster games in a window",
                detail: "Less delay for games made for DirectX 10 and 11.",
                words: "optimizations windowed games flip latency",
                kind: Kind::Switch(|| Some(game("SwapEffectUpgradeEnable")), |on| set_game("SwapEffectUpgradeEnable", on)),
            },
            Setting {
                id: "variable-refresh",
                label: "Variable refresh rate",
                detail: "For games that don’t ask for it themselves, on a screen that has it.",
                words: "vrr g-sync freesync tearing",
                kind: Kind::Switch(|| Some(game("VRROptimizeEnable")), |on| set_game("VRROptimizeEnable", on)),
            },
        ],
    },
];

/// What every screen shows now, in Windows' own words, so all of it can be put back.
#[derive(Clone, Default)]
struct Layout {
    paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    modes: Vec<DISPLAYCONFIG_MODE_INFO>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Mode {
    width: u32,
    height: u32,
    hertz: u32,
}

#[derive(Clone)]
pub struct Screen {
    /// Its place among [`Layout::paths`].
    path: usize,
    /// Windows' own name (`\\.\DISPLAY2`), by which they are numbered here.
    device: String,
    name: String,
    at: (i32, i32),
    now: Mode,
    modes: Vec<Mode>,
    turned: usize,
    /// The place in [`SCALES`], and the first and last this screen takes.
    scale: Option<(usize, usize, usize)>,
    hdr: Option<bool>,
}
impl Screen {
    fn main(&self) -> bool {
        self.at == (0, 0)
    }
}

/// A change that is being tried.
pub struct Trial {
    until: Instant,
    keep: Sender<bool>,
}

#[derive(Default)]
pub struct State {
    screens: Option<Vec<Screen>>,
    /// More than one is plugged in, and how they work together.
    together: Option<usize>,
    chosen: usize,
    /// The screens that let their brightness be changed.
    lights: Vec<Light>,
    pub trial: Option<Trial>,
    /// Where the person put the screens on the board, until Windows is told.
    placed: Option<Vec<(i32, i32)>>,
    drag: Option<arrange::Drag>,
}

impl Layout {
    fn read() -> Result<Self> {
        let (mut paths, mut modes) = (0, 0);
        // SAFETY: the buffers are as large as Windows just said, and are cut to what it wrote.
        unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes).ok()?;
            let mut own = Self {
                paths: vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize],
                modes: vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize],
            };
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut paths,
                own.paths.as_mut_ptr(),
                &mut modes,
                own.modes.as_mut_ptr(),
                None,
            )
            .ok()?;
            own.paths.truncate(paths as usize);
            own.modes.truncate(modes as usize);
            Ok(own)
        }
    }

    fn set(&self, how: SET_DISPLAY_CONFIG_FLAGS) -> Result<()> {
        // SAFETY: both lists outlive the call.
        let done = unsafe {
            SetDisplayConfig(Some(&self.paths), Some(&self.modes), SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES | how)
        };
        ensure!(done == 0, "The screens can’t show that (Windows says {done}).");
        Ok(())
    }

    fn source(&self, path: usize) -> Option<usize> {
        // SAFETY: without the virtual-mode flags the union holds the plain place in the list.
        let at = unsafe { self.paths.get(path)?.sourceInfo.Anonymous.modeInfoIdx } as usize;
        (at < self.modes.len()).then_some(at)
    }
    /// What Windows keeps for a path's picture. The size is that of the screen lying flat, also
    /// while it is turned.
    fn flat(&self, path: usize) -> Option<DISPLAYCONFIG_SOURCE_MODE> {
        // SAFETY: a path's source points at a source mode.
        Some(unsafe { self.modes[self.source(path)?].Anonymous.sourceMode })
    }
    /// Size and place of a path's picture on the desktop.
    fn picture(&self, path: usize) -> Option<DISPLAYCONFIG_SOURCE_MODE> {
        let mut picture = self.flat(path)?;
        if self.paths[path].targetInfo.rotation.0 % 2 == 0 {
            (picture.width, picture.height) = (picture.height, picture.width);
        }
        Some(picture)
    }
    fn change_picture(&mut self, path: usize, change: impl FnOnce(&mut DISPLAYCONFIG_SOURCE_MODE)) {
        if let Some(at) = self.source(path) {
            // SAFETY: as in `flat`.
            change(unsafe { &mut self.modes[at].Anonymous.sourceMode });
        }
    }

    /// Another size or rate for one screen; Windows picks the signal for it.
    fn with_mode(mut self, path: usize, mode: Mode) -> Self {
        let before = self.picture(path);
        self.change_picture(path, |picture| (picture.width, picture.height) = (mode.width, mode.height));
        let target = &mut self.paths[path].targetInfo;
        target.Anonymous.modeInfoIdx = NO_MODE;
        target.refreshRate = DISPLAYCONFIG_RATIONAL { Numerator: mode.hertz, Denominator: 1 };
        self.make_room(path, before);
        self
    }

    fn with_turn(mut self, path: usize, turn: usize) -> Self {
        let before = self.picture(path);
        let target = &mut self.paths[path].targetInfo;
        target.rotation = DISPLAYCONFIG_ROTATION(turn as i32 + 1);
        target.Anonymous.modeInfoIdx = NO_MODE;
        self.make_room(path, before);
        self
    }

    /// Windows takes no gaps and no overlaps. A screen that changed its size keeps the edge toward
    /// the main one, which stays where it is, and those beyond it move along.
    fn make_room(&mut self, path: usize, before: Option<DISPLAYCONFIG_SOURCE_MODE>) {
        let (Some(before), Some(now)) = (before, self.picture(path)) else { return };
        let wider = now.width as i32 - before.width as i32;
        let taller = now.height as i32 - before.height as i32;
        // How far a screen moves along one side: `from`..`to` is where the changed one was.
        let shift = |own: bool, start: i32, end: i32, from: i32, to: i32, grown: i32| match to <= 0 {
            true if own || end <= from => -grown,
            false if !own && start >= to => grown,
            _ => 0,
        };
        let DISPLAYCONFIG_SOURCE_MODE { position: POINTL { x, y }, width, height, .. } = before;
        for other in 0..self.paths.len() {
            let own = other == path;
            let Some(is) = self.picture(other) else { continue };
            let at = is.position;
            let (right, bottom) = (at.x + is.width as i32, at.y + is.height as i32);
            self.change_picture(other, |picture| {
                picture.position.x += shift(own, at.x, right, x, x + width as i32, wider);
                picture.position.y += shift(own, at.y, bottom, y, y + height as i32, taller);
            });
        }
    }

    fn with_places(mut self, places: &[(usize, (i32, i32))]) -> Self {
        for &(path, (x, y)) in places {
            self.change_picture(path, |picture| picture.position = POINTL { x, y });
        }
        self
    }
}

/// A question or an order about one screen. `T` starts with Windows' header.
fn ask<T: Copy>(kind: i32, adapter: windows::Win32::Foundation::LUID, id: u32, mut packet: T) -> Option<T> {
    // SAFETY: every packet used here is `repr(C)` and starts with this header.
    unsafe {
        let header = (&raw mut packet).cast::<DISPLAYCONFIG_DEVICE_INFO_HEADER>();
        *header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(kind),
            size: size_of::<T>() as u32,
            adapterId: adapter,
            id,
        };
        (DisplayConfigGetDeviceInfo(header) == 0).then_some(packet)
    }
}
fn tell(kind: i32, adapter: windows::Win32::Foundation::LUID, id: u32, value: u32) -> Result<()> {
    let packet = Packet::<1> {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(kind),
            size: size_of::<Packet<1>>() as u32,
            adapterId: adapter,
            id,
        },
        values: [value],
    };
    // SAFETY: the packet starts with its header and outlives the call.
    let done = unsafe { DisplayConfigSetDeviceInfo(&packet.header) };
    ensure!(done == 0, "The screen did not take this (Windows says {done}).");
    Ok(())
}

/// A header, and numbers after it.
#[repr(C)]
#[derive(Clone, Copy)]
struct Packet<const N: usize> {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    values: [u32; N],
}
impl<const N: usize> Packet<N> {
    fn new() -> Self {
        Self { header: Default::default(), values: [0; N] }
    }
}

/// Text size is not documented: a query of its own, answered in steps from the size Windows
/// recommends for the screen.
const GET_SCALE: i32 = -3;
const SET_SCALE: i32 = -4;
/// The way since Windows 11 24H2, which tells HDR apart from wide color.
const GET_COLOR_2: i32 = 15;
const SET_HDR: i32 = 16;

fn scale(path: &DISPLAYCONFIG_PATH_INFO) -> Option<(usize, usize, usize)> {
    let answer = ask(GET_SCALE, path.sourceInfo.adapterId, path.sourceInfo.id, Packet::<3>::new())?;
    steps(answer.values.map(|value| value as i32))
}
/// The least, current and most steps from the recommended size, as places in [`SCALES`].
fn steps([least, now, most]: [i32; 3]) -> Option<(usize, usize, usize)> {
    let recommended = -least;
    let place = |step: i32| usize::try_from(recommended + step).ok().filter(|&at| at < SCALES.len());
    Some((place(now.clamp(least, most))?, 0, place(most)?))
}

fn set_scale(path: &DISPLAYCONFIG_PATH_INFO, to: usize) -> Result<()> {
    let (adapter, id) = (path.sourceInfo.adapterId, path.sourceInfo.id);
    let now = ask(GET_SCALE, adapter, id, Packet::<3>::new()).context("Windows did not say how large things are")?;
    let recommended = -(now.values[0] as i32);
    tell(SET_SCALE, adapter, id, (to as i32 - recommended) as u32)
}

fn hdr(path: &DISPLAYCONFIG_PATH_INFO) -> Option<bool> {
    let (adapter, id) = (path.targetInfo.adapterId, path.targetInfo.id);
    if let Some(answer) = ask(GET_COLOR_2, adapter, id, Packet::<4>::new()) {
        let flags = answer.values[0];
        return (flags & 1 << 4 != 0).then_some(flags & 1 << 5 != 0);
    }
    let answer = ask(DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO.0, adapter, id, Packet::<3>::new())?;
    (answer.values[0] & 1 != 0).then_some(answer.values[0] & 2 != 0)
}

fn set_hdr(path: &DISPLAYCONFIG_PATH_INFO, on: bool) -> Result<()> {
    let (adapter, id) = (path.targetInfo.adapterId, path.targetInfo.id);
    let new = ask(GET_COLOR_2, adapter, id, Packet::<4>::new()).is_some();
    let kind = if new { SET_HDR } else { DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE.0 };
    tell(kind, adapter, id, on.into())
}

/// Every size and rate a screen can show, the largest first.
fn modes(device: &str) -> Vec<Mode> {
    let device = HSTRING::from(device);
    let mut found = Vec::new();
    for at in 0.. {
        let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        // SAFETY: the structure outlives the call and has its size.
        let more = unsafe { EnumDisplaySettingsExW(&device, ENUM_DISPLAY_SETTINGS_MODE(at), &mut mode, Default::default()) };
        if !more.as_bool() {
            break;
        }
        if mode.dmBitsPerPel == 32 && mode.dmPelsWidth >= 800 && mode.dmPelsHeight >= 600 {
            found.push(Mode { width: mode.dmPelsWidth, height: mode.dmPelsHeight, hertz: mode.dmDisplayFrequency });
        }
    }
    found.sort_unstable_by_key(|mode| std::cmp::Reverse((mode.width, mode.height, mode.hertz)));
    found.dedup();
    found
}

fn screens(layout: &Layout) -> Vec<Screen> {
    let mut found: Vec<Screen> = Vec::new();
    for (at, path) in layout.paths.iter().enumerate() {
        let Some(flat) = layout.flat(at) else { continue };
        // The same picture on two screens is one place on the desktop.
        if found.iter().any(|own| own.at == (flat.position.x, flat.position.y)) {
            continue;
        }
        let (source, target) = (&path.sourceInfo, &path.targetInfo);
        let device = ask(
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME.0,
            source.adapterId,
            source.id,
            DISPLAYCONFIG_SOURCE_DEVICE_NAME::default(),
        );
        let device = device.map(|device| super::wide(&device.viewGdiDeviceName)).unwrap_or_default();
        let name = ask(
            DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME.0,
            target.adapterId,
            target.id,
            DISPLAYCONFIG_TARGET_DEVICE_NAME::default(),
        );
        let name = name.map(|name| super::wide(&name.monitorFriendlyDeviceName)).filter(|name| !name.is_empty());
        let turned = (target.rotation.0 - 1).clamp(0, 3) as usize;
        let rate = &target.refreshRate;
        let hertz = (f64::from(rate.Numerator) / f64::from(rate.Denominator.max(1))).round() as u32;
        let mut modes = modes(&device);
        for mode in &mut modes {
            // Windows lists a turned screen's sizes turned.
            if turned % 2 == 1 {
                (mode.width, mode.height) = (mode.height, mode.width);
            }
        }
        found.push(Screen {
            path: at,
            device,
            name: name.unwrap_or_else(|| "Built-in screen".into()),
            at: (flat.position.x, flat.position.y),
            now: Mode { width: flat.width, height: flat.height, hertz },
            modes,
            turned,
            scale: scale(path),
            hdr: hdr(path),
        });
    }
    found.sort_by(|a, b| (a.device.len(), &a.device).cmp(&(b.device.len(), &b.device)));
    found
}

/// With more than one screen plugged in: how they work together.
fn together() -> Option<usize> {
    let (mut paths, mut modes) = (0, 0);
    // SAFETY: as in `Layout::read`.
    unsafe {
        GetDisplayConfigBufferSizes(QDC_ALL_PATHS, &mut paths, &mut modes).ok().ok()?;
        let mut all = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut some = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        QueryDisplayConfig(QDC_ALL_PATHS, &mut paths, all.as_mut_ptr(), &mut modes, some.as_mut_ptr(), None).ok().ok()?;
        let mut plugged: Vec<_> = all[..paths as usize]
            .iter()
            .filter(|path| path.targetInfo.targetAvailable.as_bool())
            .map(|path| (path.targetInfo.adapterId.LowPart, path.targetInfo.id))
            .collect();
        plugged.sort_unstable();
        plugged.dedup();
        if plugged.len() < 2 {
            return None;
        }
        let mut how = DISPLAYCONFIG_TOPOLOGY_ID::default();
        GetDisplayConfigBufferSizes(QDC_DATABASE_CURRENT, &mut paths, &mut modes).ok().ok()?;
        all.resize(paths as usize, Default::default());
        some.resize(modes as usize, Default::default());
        let read = QueryDisplayConfig(
            QDC_DATABASE_CURRENT,
            &mut paths,
            all.as_mut_ptr(),
            &mut modes,
            some.as_mut_ptr(),
            Some(&mut how),
        );
        read.ok().ok()?;
        TOGETHER.iter().position(|(_, flag)| flag.0 as i32 == how.0)
    }
}

pub fn load(app: &mut App) {
    if app.state.display.trial.is_some() {
        return;
    }
    app.read(
        "screens",
        || (Layout::read().map(|layout| screens(&layout)).unwrap_or_default(), together()),
        |app, (screens, together)| {
            let state = &mut app.state.display;
            let places = |all: &[Screen]| all.iter().map(|own| (own.at, area(own))).collect::<Vec<_>>();
            match &state.screens {
                Some(before) if places(before) == places(&screens) => {}
                // Another arrangement than the one the person was changing.
                Some(_) => (state.placed, state.drag) = (None, None),
                None => state.chosen = screens.iter().position(Screen::main).unwrap_or(0),
            }
            state.chosen = state.chosen.min(screens.len().saturating_sub(1));
            state.screens = Some(screens);
            state.together = together;
        },
    );
    // Asking the screen itself over its cable takes a moment, so it comes after.
    app.read("brightness", || brightness(|lane| lane.lights.read()), |app, lights| app.state.display.lights = lights);
}

/// On the worker only, where the connection stays.
fn brightness<T>(work: impl FnOnce(&mut QuickLane) -> T) -> T {
    thread_local! {
        static LANE: RefCell<Option<QuickLane>> = const { RefCell::new(None) };
    }
    LANE.with_borrow_mut(|lane| work(lane.get_or_insert_with(QuickLane::new)))
}

/// Shows a change, and puts everything back unless the person keeps it in time. The waiting is
/// on a thread of its own, so it goes back even when the window can't be seen. Where the person
/// put the screens on the board counts too, and stays there when they go back.
fn attempt(app: &mut App, apply: impl FnOnce(&Layout) -> Result<()> + Send + 'static) {
    if app.state.display.trial.is_some() {
        return;
    }
    app.notice = None;
    let (keep, kept) = mpsc::channel();
    let shown = app.handle.clone();
    let state = &app.state.display;
    let placed: Vec<_> =
        state.screens.iter().flatten().map(|screen| screen.path).zip(state.placed.iter().flatten().copied()).collect();
    app.slow(
        "display-try",
        move || -> Result<bool> {
            let before = Layout::read()?;
            if let Err(error) = apply(&before.clone().with_places(&placed)) {
                // Half a change is worse than none.
                let _ = before.set(SDC_APPLY);
                return Err(error);
            }
            let until = Instant::now() + TRY;
            shown.send(Box::new(move |app| app.state.display.trial = Some(Trial { until, keep })));
            let keep = loop {
                let left = until.saturating_duration_since(Instant::now());
                match kept.recv_timeout(left.min(Duration::from_secs(1))) {
                    Ok(keep) => break keep,
                    // The question shows how many seconds are left.
                    Err(mpsc::RecvTimeoutError::Timeout) if !left.is_zero() => shown.send(Box::new(|_| {})),
                    Err(_) => break false,
                }
            };
            let now = if keep { Layout::read()? } else { before };
            now.set(SDC_APPLY | SDC_SAVE_TO_DATABASE)?;
            Ok(keep)
        },
        |app, done| {
            let state = &mut app.state.display;
            state.trial = None;
            if matches!(done, Ok(true)) {
                state.placed = None;
            }
            if let Err(error) = done {
                app.fail(&error);
            }
            if app.page == Page::Display {
                app.load();
            }
        },
    );
}

fn answer(app: &mut App, keep: bool) {
    if let Some(trial) = &app.state.display.trial {
        let _ = trial.keep.send(keep);
    }
}

/// "Keep this?", over the page, while a change is tried.
pub fn dialog(app: &App) -> Option<ui::Dialog> {
    let trial = app.state.display.trial.as_ref()?;
    let left = trial.until.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u64;
    let body = format!("It goes back by itself in {left} {}.", if left == 1 { "second" } else { "seconds" });
    let dialog = Dialog::new("Keep the screen like this?", body, |app: &mut App| answer(app, false));
    Some(dialog.cancel_label("Go back").confirm("Keep it", |app: &mut App| answer(app, true)).build())
}

/// The size of a screen's picture on the desktop.
fn area(screen: &Screen) -> (i32, i32) {
    let (w, h) = (screen.now.width as i32, screen.now.height as i32);
    if screen.turned % 2 == 1 { (h, w) } else { (w, h) }
}

fn on_path(app: &mut App, key: &str, path: usize, work: impl FnOnce(&DISPLAYCONFIG_PATH_INFO) -> Result<()> + Send + 'static) {
    app.change(key, move || work(Layout::read()?.paths.get(path).context("This screen is gone")?));
}

fn screen(app: &App, one: &Screen) -> Option<ui::V> {
    let (path, now) = (one.path, one.now);
    let mut sizes: Vec<_> = one.modes.iter().map(|mode| (mode.width, mode.height)).collect();
    sizes.dedup();
    let mut rows = Vec::new();
    if let Some(at) = sizes.iter().position(|&size| size == (now.width, now.height)) {
        let names: Vec<_> = sizes.iter().map(|(w, h)| format!("{w} × {h}")).collect();
        let modes = one.modes.clone();
        rows.push(ui::Row::new("Resolution").choice(app, names, at, move |app, at| {
            let (width, height) = sizes[at];
            // The closest rate that size has.
            let rates = modes.iter().filter(|mode| (mode.width, mode.height) == (width, height));
            let Some(&mode) = rates.min_by_key(|mode| mode.hertz.abs_diff(now.hertz)) else { return };
            if mode != now {
                attempt(app, move |layout| layout.clone().with_mode(path, mode).set(SDC_APPLY));
            }
        }));
    }
    let rates: Vec<_> =
        one.modes.iter().filter(|mode| (mode.width, mode.height) == (now.width, now.height)).copied().collect();
    if let Some(at) = rates.iter().enumerate().min_by_key(|(_, mode)| mode.hertz.abs_diff(now.hertz)).map(|(at, _)| at) {
        let names: Vec<_> = rates.iter().map(|mode| format!("{} Hz", mode.hertz)).collect();
        rows.push(ui::Row::new("Refresh rate").choice(app, names, at, move |app, to| {
            let mode = rates[to];
            if to != at {
                attempt(app, move |layout| layout.clone().with_mode(path, mode).set(SDC_APPLY));
            }
        }));
    }
    if let Some((at, first, last)) = one.scale {
        let names: Vec<_> = SCALES[first..=last].iter().map(|percent| format!("{percent}%")).collect();
        rows.push(ui::Row::new("Scale").detail("The size of text and apps.").choice(app, names, at - first, move |app, to| {
            if let Some(scale) = app.state.display.screens.iter_mut().flatten().find(|own| own.path == path).and_then(|own| own.scale.as_mut()) {
                scale.0 = first + to;
            }
            on_path(app, "scale", path, move |now| set_scale(now, first + to));
        }));
    }
    let turned = one.turned;
    rows.push(ui::Row::new("Turned").choice(app, TURNS, turned, move |app, to| {
        if to != turned {
            attempt(app, move |layout| layout.clone().with_turn(path, to).set(SDC_APPLY));
        }
    }));
    if let Some((at, light)) = app.state.display.lights.iter().enumerate().find(|(_, light)| light.device == one.device) {
        let says = format!("{}%", light.level);
        rows.push(ui::Row::new("Brightness").level(app, light.level as f32 / 100.0, 0.01, &says, move |app, share| {
            let lights = &mut app.state.display.lights;
            let Some(light) = lights.get_mut(at) else { return };
            light.level = (share * 100.0).round() as u32;
            let lights = lights.clone();
            app.change("brightness", move || brightness(|lane| lane.lights.set(&lights)).map_err(Error::msg));
        }));
    }
    if let Some(on) = one.hdr {
        rows.push(ui::Row::new("HDR").detail("Brighter lights and deeper darks in films and games made for it.").switch(
            app,
            on,
            move |app, on| {
                if let Some(own) = app.state.display.screens.iter_mut().flatten().find(|own| own.path == path) {
                    own.hdr = Some(on);
                }
                on_path(app, "hdr", path, move |now| set_hdr(now, on));
            },
        ));
    }
    let many = app.state.display.screens.as_ref().is_some_and(|all| all.len() > 1);
    if many && !one.main() {
        rows.push(ui::Row::new("Main screen").detail("Where the bar’s menus and new windows open.").button(app, "Make it the main one", move |app| {
            let Some(screens) = &app.state.display.screens else { return };
            let now = arrange::places(&app.state.display, screens);
            let Some(&(x, y)) = screens.iter().zip(&now).find(|(own, _)| own.path == path).map(|(_, at)| at) else { return };
            let places: Vec<_> = screens.iter().zip(now).map(|(own, at)| (own.path, (at.0 - x, at.1 - y))).collect();
            attempt(app, move |now| now.clone().with_places(&places).set(SDC_APPLY));
        }));
    }
    let number = app.state.display.chosen + 1;
    ui::group(&if many { format!("{number}. {}", one.name) } else { one.name.clone() }, rows)
}

pub fn view(app: &App) -> Vec<ui::V> {
    let state = &app.state.display;
    let Some(screens) = &state.screens else { return vec![ui::waiting("Looking at the screens…")] };
    let mut parts = Vec::new();
    if screens.len() > 1 {
        parts.extend(arrange::board(app, screens));
    }
    if let Some(at) = state.together {
        let row = ui::Row::new("With more than one display").icon(Icon::Desktop);
        parts.extend(ui::group(
            "",
            [row.choice(app, TOGETHER.map(|(name, _)| name), at, move |app, to| {
                if to != at {
                    attempt(app, move |_| {
                        // SAFETY: Windows arranges the screens itself.
                        let done = unsafe { SetDisplayConfig(None, None, SDC_APPLY | TOGETHER[to].1) };
                        ensure!(done == 0, "These screens can’t do that together (Windows says {done}).");
                        Ok(())
                    });
                }
            })],
        ));
    }
    parts.extend(screens.get(state.chosen).and_then(|one| screen(app, one)));
    parts.extend(ui::groups(app, GROUPS));
    parts.extend(ui::group(
        "",
        [
            ui::windows(app, "When night light turns on by itself", "And how warm it gets", "nightlight"),
            ui::windows(app, "Color profiles and a screen’s details", "", "display-advanced"),
        ],
    ));
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn at(place: (i32, i32), width: u32, height: u32, path: usize) -> Screen {
        Screen {
            path,
            device: String::new(),
            name: "Screen".into(),
            at: place,
            now: Mode { width, height, hertz: 60 },
            modes: Vec::new(),
            turned: 0,
            scale: None,
            hdr: None,
        }
    }

    #[test]
    fn games_keep_their_other_switches() {
        assert_eq!(with_game("VRROptimizeEnable=1;Other=2;", "VRROptimizeEnable", false), "Other=2;VRROptimizeEnable=0;");
        assert_eq!(with_game("", "SwapEffectUpgradeEnable", true), "SwapEffectUpgradeEnable=1;");
    }

    #[test]
    fn sizes_count_from_the_recommended_one() {
        // Recommended 150 % with 125 % in use, up to 225 %.
        assert_eq!(steps([-2, -1, 3]), Some((1, 0, 5)));
        assert_eq!(steps([0, 0, 0]), Some((0, 0, 0)));
        assert_eq!(steps([-20, 0, 1]), None);
    }

    #[test]
    fn screens_stay_together_when_one_turns() {
        let screens = [(0, 0, 1920, 1080), (-2560, 0, 2560, 1440), (-4480, 0, 1920, 1080), (1920, 0, 1920, 1080)];
        let mut layout = Layout::default();
        for (at, (x, y, width, height)) in screens.into_iter().enumerate() {
            let mut path = DISPLAYCONFIG_PATH_INFO::default();
            path.sourceInfo.Anonymous.modeInfoIdx = at as u32;
            path.targetInfo.rotation = DISPLAYCONFIG_ROTATION(1);
            layout.paths.push(path);
            let mut mode = DISPLAYCONFIG_MODE_INFO::default();
            mode.Anonymous.sourceMode =
                DISPLAYCONFIG_SOURCE_MODE { width, height, position: POINTL { x, y }, ..Default::default() };
            layout.modes.push(mode);
        }
        let across = |layout: Layout| {
            (0..4).map(|at| layout.picture(at).unwrap()).map(|p| (p.position.x, p.width)).collect::<Vec<_>>()
        };
        assert_eq!(across(layout.clone().with_turn(1, 1)), [(0, 1920), (-1440, 1440), (-3360, 1920), (1920, 1920)]);
        assert_eq!(across(layout.clone().with_turn(0, 3)), [(0, 1080), (-2560, 2560), (-4480, 1920), (1080, 1920)]);
        assert_eq!(across(layout.clone().with_turn(1, 2)), [(0, 1920), (-2560, 2560), (-4480, 1920), (1920, 1920)]);
        // Dragged to the other side first and not applied yet: both count.
        let dragged = layout.with_places(&[(1, (3840, 0)), (2, (-1920, 0))]);
        assert_eq!(across(dragged.with_turn(3, 1)), [(0, 1920), (3000, 2560), (-1920, 1920), (1920, 1080)]);
    }

    /// Asks Windows whether it would take these, and changes nothing.
    #[test]
    fn windows_takes_every_change_this_page_makes() {
        let Ok(now) = Layout::read() else { return };
        for screen in screens(&now) {
            assert!(screen.now.width > 0 && !screen.name.is_empty());
            let take = |what: &str, layout: Layout| {
                layout.set(SDC_VALIDATE).unwrap_or_else(|error| panic!("{} {what}: {error}", screen.name));
            };
            take("as it is", now.clone());
            let mut sizes = screen.modes.clone();
            sizes.dedup_by_key(|mode| (mode.width, mode.height));
            for mode in screen.modes.iter().take(4).chain(&sizes) {
                take(&format!("{mode:?}"), now.clone().with_mode(screen.path, *mode));
            }
            for turn in 0..4 {
                take(TURNS[turn], now.clone().with_turn(screen.path, turn));
            }
        }
    }
}
