//! What plays where, and how loud.
use super::routes::{self, Route};
use crate::{
    app::App,
    lane,
    pages::Page,
    reg::{self, Hive},
    setting::{Group, Kind, Setting},
    ui,
};
use anyhow::{Context, Error, Result};
use glaze_app::{
    Handle,
    glaze_ui::{
        el::{self, col},
        icons::Icon,
    },
    parts,
};
use glaze_bars::{
    audio::{Audio, Side, Volume},
    flyouts::mixer::{Device, MixerLane, Session},
};
use std::cell::RefCell;
use windows::{
    Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC},
    core::w,
};

const AUDIO: &str = r"Software\Microsoft\Multimedia\Audio";
const DUCKING: [u32; 4] = [3, 2, 1, 0];

pub const GROUPS: &[Group] = &[Group {
    title: "During calls",
    settings: &[Setting {
        id: "call-ducking",
        label: "Other sounds get",
        detail: "",
        words: "communications ducking lower volume",
        kind: Kind::Choice(
            &["No quieter", "A little quieter", "Much quieter", "Muted"],
            || {
                let value = reg::number(Hive::User, AUDIO, "UserDuckingPreference").unwrap_or(1);
                DUCKING.iter().position(|&own| own == value)
            },
            |at| reg::set_number(Hive::User, AUDIO, "UserDuckingPreference", DUCKING[at]),
        ),
    }],
}];

/// One side's devices, and the level of the one in use.
#[derive(Clone, Default)]
struct End {
    devices: Vec<Device>,
    volume: Option<Volume>,
}

#[derive(Default)]
pub struct State {
    now: Option<[End; 2]>,
    apps: Vec<Session>,
    routes: Vec<Route>,
    /// The app whose devices show under its volume.
    unfolded: Option<String>,
}

/// Core Audio's objects, which stay on the worker's thread. They tell when something changes.
struct Desk {
    ends: [Option<Audio>; 2],
    mixer: MixerLane,
}
thread_local! {
    static DESK: RefCell<Option<Desk>> = const { RefCell::new(None) };
}
const SIDES: [Side; 2] = [Side::Output, Side::Microphone];

/// On the worker only.
fn desk<T>(handle: &Handle<crate::app::Message>, work: impl FnOnce(&mut Desk) -> T) -> T {
    DESK.with_borrow_mut(|desk| {
        work(desk.get_or_insert_with(|| {
            let waker = lane::waker(handle, Page::Sound);
            let icons = std::env::temp_dir().join("glaze-settings-icons");
            Desk {
                ends: SIDES.map(|side| Audio::of(side, waker.clone())),
                mixer: MixerLane::new(waker, icons),
            }
        }))
    })
}

fn read(desk: &mut Desk) -> State {
    let mixer = &desk.mixer;
    let mut ends = SIDES.map(|side| End { devices: mixer.devices_of(side), volume: None });
    for (end, audio) in ends.iter_mut().zip(&mut desk.ends) {
        end.volume = audio.as_mut().and_then(|audio| {
            audio.follow_default();
            audio.read()
        });
    }
    let routes = routes::read(ends.each_ref().map(|end| end.devices.as_slice()));
    State { now: Some(ends), apps: desk.mixer.read().sessions, routes, unfolded: None }
}

pub fn load(app: &mut App) {
    let handle = app.handle.clone();
    app.read("sound", move || desk(&handle, read), |app, state| {
        let unfolded = app.state.sound.unfolded.take();
        app.state.sound = State { unfolded, ..state };
    });
}

pub fn route(app: &mut App, route: Route, id: String) {
    change(app, route.id(), move |desk| {
        let devices = SIDES.map(|side| desk.mixer.devices_of(side));
        route.change(&id, devices.each_ref().map(Vec::as_slice))
    });
}

pub fn agent_routes(change: Option<(&str, &str)>) -> Result<serde_json::Value> {
    let mixer = quiet_lane();
    let devices = SIDES.map(|side| mixer.devices_of(side));
    let devices = devices.each_ref().map(Vec::as_slice);
    let rows = routes::read(devices);
    if let Some((id, to)) = change {
        let row = rows.iter().find(|row| row.id() == id).context("Refresh the app audio settings first.")?;
        row.change(to, devices)?;
        return Ok(serde_json::json!({"id":id, "before":row.current, "value":to}));
    }
    let settings: Vec<_> = rows.iter().map(|row| row.setting(devices)).collect();
    Ok(serde_json::json!({"settings":settings}))
}

/// The default output's and microphone's ids for the person's own agents.
const DEFAULTS: [(&str, &str); 2] = [("audio/output", "Sound output"), ("audio/microphone", "Microphone")];

/// Which of [`SIDES`] a default's id stands for.
pub fn side(id: &str) -> Option<usize> {
    DEFAULTS.iter().position(|own| own.0 == id)
}

fn quiet_lane() -> MixerLane {
    MixerLane::new(glaze_bars::wake::Waker::new(std::sync::mpsc::channel().0, 0), std::env::temp_dir())
}

/// The device each side uses, and what else it could.
pub fn defaults() -> Result<serde_json::Value> {
    let mixer = quiet_lane();
    let rows = DEFAULTS.iter().zip(SIDES).map(|(&(id, name), side)| {
        let devices = mixer.devices_of(side);
        let choices: Vec<_> = devices.iter().map(|own| serde_json::json!({"id":own.id, "name":own.name})).collect();
        let now = devices.iter().find(|own| own.default).map(|own| &own.id);
        serde_json::json!({"id":id, "name":name, "page":"Sound", "value":now, "choices":choices})
    });
    Ok(rows.collect())
}

pub fn set_default(side: usize, to: &str) -> Result<serde_json::Value> {
    let mixer = quiet_lane();
    let devices = mixer.devices_of(SIDES[side]);
    let new = devices.iter().find(|own| own.id == to || own.name == to).context("Choose an available device.")?;
    mixer.set_output(&new.id).map_err(Error::msg)?;
    let before = devices.iter().find(|own| own.default).map(|own| &own.id);
    Ok(serde_json::json!({"id":DEFAULTS[side].0, "before":before, "value":new.id}))
}

fn change(app: &mut App, key: String, work: impl FnOnce(&mut Desk) -> Result<()> + Send + 'static) {
    let handle = app.handle.clone();
    app.change(key, move || desk(&handle, work));
}

fn set_volume(app: &mut App, at: usize, level: Option<f32>, mute: Option<bool>) {
    if let Some(volume) = app.state.sound.now.as_mut().and_then(|now| now[at].volume.as_mut()) {
        volume.level = level.unwrap_or(volume.level);
        volume.muted = mute.unwrap_or(volume.muted && level.is_none());
    }
    let what = if mute.is_some() { "mute" } else { "level" };
    change(app, format!("{what} {at}"), move |desk| {
        let audio = desk.ends[at].as_ref().context("Windows has no device for this")?;
        audio.change(level, mute, None).context("The device did not take this")?;
        Ok(())
    });
}

fn set_app(app: &mut App, id: &str, level: Option<f32>, mute: Option<bool>) {
    if let Some(own) = app.state.sound.apps.iter_mut().find(|own| own.id == id) {
        own.level = level.unwrap_or(own.level);
        own.muted = mute.unwrap_or(own.muted);
    }
    let what = if mute.is_some() { "mute" } else { "level" };
    let id = id.to_owned();
    change(app, format!("{what} {id}"), move |desk| desk.mixer.set_session(&id, level, mute).map_err(Error::msg));
}

fn percent(level: f32) -> String {
    format!("{}%", (level * 100.0).round())
}

fn speaker(level: f32, muted: bool) -> Icon {
    match level {
        _ if muted => Icon::Volume(0),
        level if level < 0.34 => Icon::Volume(1),
        level if level < 0.67 => Icon::Volume(2),
        _ => Icon::Volume(3),
    }
}

fn end(app: &App, at: usize, end: &End) -> Option<ui::V> {
    let (title, none) = [("Output", "Nothing to play sound on"), ("Input", "No microphone")][at];
    let row = ui::Row::new("Device").key(format!("device/{at}"));
    let Some(chosen) = end.devices.iter().position(|device| device.default) else {
        return ui::group(title, [ui::Row::new(none).plain(app)]);
    };
    let device = if end.devices.len() == 1 {
        row.fact(app, end.devices[chosen].name.clone())
    } else {
        let ids: Vec<_> = end.devices.iter().map(|device| device.id.clone()).collect();
        row.choice(app, end.devices.iter().map(|device| device.name.clone()), chosen, move |app, to| {
            if let Some(now) = &mut app.state.sound.now {
                for (own, device) in now[at].devices.iter_mut().enumerate() {
                    device.default = own == to;
                }
            }
            let id = ids[to].clone();
            change(app, format!("device {at}"), move |desk| desk.mixer.set_output(&id).map_err(Error::msg));
        })
    };
    let volume = end.volume.map(|Volume { level, muted }| {
        let glyph = match at {
            0 => speaker(level, muted),
            _ if muted => Icon::Mute,
            _ => Icon::Mic,
        };
        let press = if muted { "Unmute" } else { "Mute" };
        ui::Row::new("Volume")
            .key(format!("volume/{at}"))
            .lead(parts::tool(glyph, press, move |app: &mut App| set_volume(app, at, None, Some(!muted))))
            .level(app, level, 0.02, &if muted { "Muted".into() } else { percent(level) }, move |app, level| {
                set_volume(app, at, Some(level), None);
            })
    });
    let mut rows = vec![device];
    rows.extend(volume);
    if at == 0 {
        rows.push(ui::Row::new("Hear how loud it is").button(app, "Play a sound", |_| {
            // SAFETY: one of Windows' own sounds, by its name.
            let _ = unsafe { PlaySoundW(w!("SystemAsterisk"), None, SND_ALIAS | SND_ASYNC) };
        }));
    }
    ui::group(title, rows)
}

pub fn view(app: &App) -> Vec<ui::V> {
    let state = &app.state.sound;
    let Some(now) = &state.now else { return vec![ui::waiting("Listening…")] };
    let mut parts: Vec<_> = now.iter().enumerate().filter_map(|(at, one)| end(app, at, one)).collect();
    let devices = now.each_ref().map(|end| end.devices.as_slice());
    // An app's devices are folded under its volume. One that only listens has no volume here.
    let folded = |id: &str| state.routes.iter().filter(|route| route.owns(id)).collect::<Vec<_>>();
    let any = state.apps.iter().any(|own| !folded(&own.id).is_empty());
    let alone = state.routes.iter().filter(|route| !state.apps.iter().any(|own| route.owns(&own.id)));
    parts.extend(ui::group(
        "Apps",
        state.apps.iter().map(|own| {
            let (id, dragged, muted) = (own.id.clone(), own.id.clone(), own.muted);
            let press = format!("{} {}", if muted { "Unmute" } else { "Mute" }, own.name);
            let routes = folded(&own.id);
            let open = state.unfolded.as_ref() == Some(&own.id);
            let mut row = ui::Row::new(own.name.clone());
            if !routes.is_empty() {
                let (id, name) = (own.id.clone(), format!("Devices for {}", own.name));
                row = row.more(
                    parts::tool(if open { Icon::ChevronUp } else { Icon::ChevronDown }, name, move |app: &mut App| {
                        app.state.sound.unfolded = (!open).then(|| id.clone());
                    })
                    .expanded(open),
                );
                if open {
                    row = row.below(col().w_full().pad_x(28.0).children(routes.iter().map(|route| route.row(app, devices, true))));
                }
            } else if any {
                row = row.more(el::el().w(30.0));
            }
            row
                .key(format!("app/{}", own.id))
                .detail(if own.active { "Playing" } else { "" })
                .lead(parts::tool(speaker(own.level, muted), press, move |app: &mut App| {
                    set_app(app, &id, None, Some(!muted));
                }))
                .level(app, own.level, 0.02, &if muted { "Muted".into() } else { percent(own.level) }, move |app, level| {
                    set_app(app, &dragged, Some(level), None);
                })
        })
        .chain(alone.map(|route| route.row(app, devices, false))),
    ));
    parts.extend(ui::groups(app, GROUPS));
    parts.extend(ui::group(
        "",
        [
            ui::Row::new("Help with hearing")
                .icon(Icon::Accessibility)
                .link(app, Icon::ChevronRight, |app| app.go(Page::Access)),
            ui::windows(app, "Quality, effects and spatial sound", "", "sound"),
        ],
    ));
    parts
}
