//! Quick settings. Four tiles say what this PC is connected to, plays through and how hard it
//! works, each with a page of its own in the same panel (`Effect::Turn`); under them brightness
//! and volume, a grid of small switches, what is playing, and a footer with the battery.
//!
//! Every switch has live system readback (`controls`, read every five seconds while open and
//! right after each change): radios, power mode and the hotspot through documented APIs; do not
//! disturb, night light and airplane mode through `toggles` (undocumented, read back after each
//! change). They show the state Windows reports, never the one asked for.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use glaze_bars::actions::PowerAction;
use glaze_bars::audio::Volume;
use glaze_bars::flyouts::bluetooth;
use glaze_bars::flyouts::controls;
use glaze_bars::flyouts::lights::{self, Light};
use glaze_bars::flyouts::quick::{PowerMode, RadioKind};
use glaze_bars::flyouts::toggles::Toggle;
use glaze_bars::network::{self, Kind as Link, NetworkInfo};
use glaze_bars::system::{self, Battery};
use glaze_bars::wake::Msg;
use glaze_ui::icons::Icon;
use glaze_ui::layout::{self, Align, Stack};
use glaze_ui::{Frame, HitId, Image, Rect, Role, TextRole};

use super::energy;
use super::kit::{Kit, LEVEL, PAGE, device_icon, header_button, level, note, percentage, volume_icon};
use super::player::Player;
use super::slider::{self, Latest, Readback};
use super::{Cx, Effect, Kind, Panel, Reply};

const WIFI: HitId = 1;
const WIFI_PAGE: HitId = 2;
const BLUETOOTH: HitId = 3;
const BLUETOOTH_PAGE: HitId = 4;
const SOUND_PAGE: HitId = 5;
const ENERGY_PAGE: HitId = 6;
const BRIGHTNESS: HitId = 7;
const VOLUME: HitId = 8;
const MUTE: HitId = 9;
const BATTERY: HitId = 13;
const SETTINGS: HitId = 14;
const LOCK: HitId = 15;
const POWER: HitId = 16;
const DND: HitId = 20;
const NIGHT_LIGHT: HitId = 21;
const DARK: HitId = 22;
const AWAKE: HitId = 23;
const AIRPLANE: HitId = 24;
const HOTSPOT: HitId = 25;
const SCREENSHOT: HitId = 26;
const PICK_COLOR: HitId = 27;
/// Unfolds a slider for each screen.
const EACH: HitId = 28;
/// The brightness of one screen, by its place in `Quick::lights`.
const LIGHTS: HitId = 40;

/// Heights of a tile and a small switch, and the gap between everything, design px.
const TILE: f32 = 56.0;
const SWITCH: f32 = 54.0;
const GAP: f32 = 8.0;
/// One of the four tiles.
struct Tile {
    icon: Icon,
    title: &'static str,
    subtitle: String,
    on: bool,
    /// What a click switches (id, and whether it can be now); without it the whole tile opens
    /// the page.
    switch: Option<(HitId, bool)>,
    page: HitId,
}

/// A small switch, or with `on` `None` something to do.
struct Small {
    id: HitId,
    icon: Icon,
    label: &'static str,
    /// The full name, where `label` is short for it.
    name: &'static str,
    on: Option<bool>,
}

pub struct Quick {
    /// What Windows reports (radios, power mode, the toggles), `None` until first read.
    live: Option<controls::State>,
    /// The screens' brightness (its own slower read: DDC/CI).
    lights: Vec<Light>,
    /// With several screens: a slider for each under the one for all.
    each: bool,
    volume: Option<Volume>,
    /// The output that is playing.
    output: Option<String>,
    mixer_dirty: bool,
    network: NetworkInfo,
    /// The connected Bluetooth devices' names.
    connected: Vec<String>,
    awake: bool,
    battery: Option<Battery>,
    left: Option<Duration>,
    player: Player,
    brightness_drag: bool,
    brightness_writes: Latest<Vec<Light>>,
    brightness_read: Readback,
    volume_drag: bool,
    volume_dirty: bool,
    error: Option<String>,
    /// Quick-lane jobs answering with `QuickControl`, oldest first: `true` for a change. The
    /// lane runs them in order, so each reply pops the front. Tiles wait only while a change is
    /// on its way; a click never waits behind a plain read.
    jobs: VecDeque<bool>,
    /// When the switches and the display are read again.
    poll_due: Instant,
}

/// How often the open panel reads the system again. Changes are read back at once; this only
/// follows changes made elsewhere (Windows' own quick settings, a hardware key).
const POLL: Duration = Duration::from_secs(5);

/// What the panel showed when it last closed (the UI thread's).
#[derive(Clone, Default)]
struct Last {
    live: Option<controls::State>,
    lights: Vec<Light>,
    each: bool,
    volume: Option<Volume>,
    output: Option<String>,
    connected: Vec<String>,
}

thread_local! {
    static LAST: std::cell::RefCell<Last> = std::cell::RefCell::default();
}

impl Drop for Quick {
    fn drop(&mut self) {
        LAST.set(Last {
            live: self.live.take(),
            lights: std::mem::take(&mut self.lights),
            each: self.each,
            volume: self.volume,
            output: self.output.take(),
            connected: std::mem::take(&mut self.connected),
        });
    }
}

impl Quick {
    pub fn new(cx: &mut Cx) -> Self {
        let mut brightness_read = Readback::default();
        brightness_read.request();
        cx.lanes
            .quick(|_| Reply::QuickControl(controls::read(), None));
        cx.lanes.mixer(|lane| Reply::Outputs(lane.devices()));
        cx.lanes.devices(|| Reply::Bluetooth(bluetooth::paired().map_err(|e| e.message())));
        // A reopen starts from what was last shown, so its first frame has its final layout;
        // the reads that follow update it in place.
        let last = LAST.with_borrow(Clone::clone);
        Self {
            live: last.live.or_else(controls::seen),
            lights: last.lights,
            each: last.each,
            // The endpoint (COM activation, tens of ms cold) is opened once on screen.
            volume: last.volume,
            output: last.output,
            mixer_dirty: false,
            network: network::read(None),
            connected: last.connected,
            awake: crate::awake::on(),
            battery: system::battery(),
            left: system::battery_left(),
            player: Player::follow(cx),
            brightness_drag: false,
            brightness_writes: Latest::default(),
            brightness_read,
            volume_drag: false,
            volume_dirty: false,
            error: None,
            jobs: VecDeque::from([false]),
            poll_due: Instant::now() + POLL,
        }
    }

    /// Shown with this state (tests).
    #[cfg(test)]
    pub fn with(
        live: controls::State,
        lights: Vec<Light>,
        volume: Option<Volume>,
        battery: Option<Battery>,
    ) -> Self {
        Self::with_media(live, lights, volume, battery, None, None)
    }

    /// Shown with media and an output (tests).
    #[cfg(test)]
    pub fn with_media(
        live: controls::State,
        lights: Vec<Light>,
        volume: Option<Volume>,
        battery: Option<Battery>,
        media: Option<super::player::Card>,
        output: Option<&str>,
    ) -> Self {
        Self {
            live: Some(live),
            each: lights.len() > 1,
            lights,
            volume,
            output: output.map(Into::into),
            mixer_dirty: false,
            network: NetworkInfo {
                kind: Link::Wifi,
                name: Some("Home".into()),
                signal: Some(80),
            },
            connected: Vec::new(),
            awake: false,
            battery,
            left: None,
            player: Player::showing(media),
            brightness_drag: false,
            brightness_writes: Latest::default(),
            brightness_read: Readback::default(),
            volume_drag: false,
            volume_dirty: false,
            error: None,
            jobs: VecDeque::new(),
            poll_due: Instant::now() + POLL,
        }
    }

    /// Whether a change is on its way (its readback hasn't come yet).
    fn changing(&self) -> bool {
        self.jobs.contains(&true)
    }

    /// Runs `job` (a change; its error, if any) on the quick lane, then reads everything back.
    fn change(
        &mut self,
        cx: &mut Cx,
        job: impl FnOnce() -> Option<String> + Send + 'static,
    ) -> Effect {
        self.jobs.push_back(true);
        cx.lanes.quick(move |_| {
            let error = job();
            Reply::QuickControl(controls::read(), error)
        });
        Effect::Redraw
    }

    fn radio(&self, kind: RadioKind) -> Option<bool> {
        self.live.as_ref()?.radio(kind)
    }

    fn set_radio(&mut self, kind: RadioKind, cx: &mut Cx) -> Effect {
        let Some(on) = self.radio(kind).filter(|_| !self.changing()) else {
            return Effect::None;
        };
        self.jobs.push_back(true);
        change_radio(cx, kind, !on);
        Effect::Redraw
    }

    /// Flips `toggle` from the state Windows last reported, then reads everything back.
    fn flip(&mut self, toggle: Toggle, on: Option<bool>, cx: &mut Cx) -> Effect {
        let Some(on) = on.filter(|_| !self.changing()) else {
            return Effect::None;
        };
        self.change(cx, move || toggle.set(!on).err())
    }

    fn tiles(&self) -> [Tile; 4] {
        let live = self.live.as_ref();
        let ready = !self.changing();
        let waiting = |is: &str| if live.is_none() { "…".to_owned() } else { is.to_owned() };
        let on_off = |on: bool| if on { "On" } else { "Off" }.to_owned();
        let wifi = self.radio(RadioKind::Wifi);
        let name = self.network.name.clone();
        let network = match (wifi, self.network.kind) {
            (Some(on), link) => Tile {
                icon: Icon::Wifi(3),
                title: "Wi-Fi",
                subtitle: match name.filter(|_| on && link == Link::Wifi) {
                    Some(name) => name,
                    None if link == Link::Ethernet => "Using the cable".into(),
                    None if on => "Not connected".into(),
                    None => "Off".into(),
                },
                on,
                switch: Some((WIFI, ready)),
                page: WIFI_PAGE,
            },
            (None, link) => {
                let (icon, title, state) = match link {
                    Link::Ethernet => (Icon::Ethernet, "Ethernet", "Connected"),
                    Link::Wifi => (Icon::Wifi(3), "Wi-Fi", "Connected"),
                    Link::None => (Icon::Offline, "Network", "Not connected"),
                };
                let on = link != Link::None;
                let subtitle = name.filter(|_| on).unwrap_or_else(|| state.into());
                Tile { icon, title, subtitle, on, switch: None, page: WIFI_PAGE }
            }
        };
        let radio = self.radio(RadioKind::Bluetooth);
        let bluetooth = Tile {
            icon: Icon::Bluetooth,
            title: "Bluetooth",
            subtitle: match (radio, &self.connected[..]) {
                (None, _) => waiting("Unavailable"),
                (Some(true), [name]) => name.clone(),
                (Some(true), [_, _, ..]) => format!("{} connected", self.connected.len()),
                (Some(on), _) => on_off(on),
            },
            on: radio == Some(true),
            switch: radio.map(|_| (BLUETOOTH, ready)),
            page: BLUETOOTH_PAGE,
        };
        let output = self.output.as_deref();
        let sound = Tile {
            icon: output.map_or(Icon::Speaker, device_icon),
            title: "Sound",
            subtitle: output.unwrap_or("No output").to_owned(),
            on: false,
            switch: None,
            page: SOUND_PAGE,
        };
        let mode = live.and_then(|l| l.power);
        let power = Tile {
            icon: Icon::Gauge,
            title: "Power",
            subtitle: mode.map_or_else(|| waiting("Sleep and battery"), |mode| energy::name(mode).into()),
            on: mode.is_some_and(|mode| mode != PowerMode::Balanced),
            switch: None,
            page: ENERGY_PAGE,
        };
        [network, bluetooth, sound, power]
    }

    /// The small switches this PC has; `dark`: how Glaze looks now.
    fn small(&self, dark: bool) -> Vec<Small> {
        let live = self.live.as_ref();
        let switch = |id, icon, label, name, on: Option<bool>| on.map(|on| Small { id, icon, label, name, on: Some(on) });
        let action = |id, icon, label, name| Some(Small { id, icon, label, name, on: None });
        [
            switch(DND, Icon::BellOff, "Quiet", "Do not disturb", live.and_then(|l| l.dnd)),
            switch(NIGHT_LIGHT, Icon::NightLight, "Night light", "Night light", live.and_then(|l| l.night_light)),
            switch(DARK, Icon::Moon, "Dark mode", "Dark mode", Some(dark)),
            switch(AWAKE, Icon::Eye, "Keep awake", "Keep awake", Some(self.awake)),
            switch(AIRPLANE, Icon::Airplane, "Airplane", "Airplane mode", live.and_then(|l| l.airplane)),
            switch(HOTSPOT, Icon::Hotspot, "Hotspot", "Mobile hotspot", live.and_then(|l| l.hotspot)),
            action(SCREENSHOT, Icon::Camera, "Screenshot", "Take a screenshot"),
            action(PICK_COLOR, Icon::Droplet, "Pick color", "Pick a color from the screen"),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn draw_tile(&self, f: &mut Frame, tile: &Tile, rect: Rect) {
        let c = f.theme.color;
        let radius = f.px(f.theme.radius.card);
        f.fill(rect, radius, c.card);
        let (chevron, rest) = rect.take_right(f.px(28.0), 0.0);
        let enabled = tile.switch.is_none_or(|(_, enabled)| enabled);
        match tile.switch {
            Some((id, enabled)) => {
                f.wash(id, rest, radius, enabled);
                f.wash(tile.page, chevron, radius, true);
            }
            None => f.wash(tile.page, rect, radius, true),
        }
        let d = f.px(32.0);
        let (disc, text) = Rect { left: rest.left + f.px(10.0), ..rest }.take_left(d, f.px(9.0));
        let disc = disc.place(d, d, Align::Center, Align::Center);
        let (fill, ink) = match (tile.on, enabled) {
            (true, true) => (c.accent, c.on_accent),
            (true, false) => (c.accent_wash, c.accent),
            (false, _) => (c.fill, c.label),
        };
        f.fill(disc, d / 2.0, fill);
        f.icon(disc, tile.icon, 16.0, ink);
        let (title, sub) = (f.line(TextRole::Headline), f.line(TextRole::Footnote));
        let text = text.place(text.width(), title + sub, Align::Start, Align::Center);
        let (top, bottom) = text.take_top(title, 0.0);
        f.text_in(top, tile.title, TextRole::Headline, c.label, Align::Start);
        f.text_in(bottom, &tile.subtitle, TextRole::Footnote, c.secondary, Align::Start);
        f.icon(chevron, Icon::ChevronRight, 13.0, c.tertiary);
        let says = format!("{}, {}", tile.title, tile.subtitle);
        match tile.switch {
            Some((id, enabled)) => {
                f.focus_ring(id, rest, radius);
                f.hit(id, rest, Role::Switch, &says, enabled, Some(tile.on));
                f.focus_ring(tile.page, chevron, radius);
                f.hit(tile.page, chevron, Role::Button, &format!("More about {}", tile.title), true, None);
            }
            None => {
                f.focus_ring(tile.page, rect, radius);
                f.hit(tile.page, rect, Role::Button, &says, true, None);
            }
        }
    }

    fn draw_small(&self, f: &mut Frame, small: &Small, rect: Rect) {
        let c = f.theme.color;
        let radius = f.px(f.theme.radius.card);
        let on = small.on == Some(true);
        // Those of Glaze's own answer at once; Windows' wait while a change is on its way.
        let enabled = !self.changing() || matches!(small.id, DARK | AWAKE | SCREENSHOT | PICK_COLOR);
        f.fill(rect, radius, if on { c.accent } else { c.card });
        f.wash(small.id, rect, radius, enabled);
        let ink = if on { c.on_accent } else { c.label };
        let (icon, label) = rect.inflate(-f.px(4.0)).take_top(f.px(28.0), 0.0);
        f.icon(icon, small.icon, 17.0, ink);
        let ink = if on { c.on_accent } else { c.secondary };
        let label = Rect { bottom: label.top + f.line(TextRole::Caption), ..label };
        f.text_in(label, small.label, TextRole::Caption, ink, Align::Center);
        f.focus_ring(small.id, rect, radius);
        let role = if small.on.is_some() { Role::Switch } else { Role::Button };
        f.hit(small.id, rect, role, small.name, enabled, small.on);
    }

    /// The button beside the brightness of all screens, for that of each.
    fn draw_fold(&self, f: &mut Frame, rect: Rect) {
        let c = f.theme.color;
        let radius = f.control_radius(rect.height());
        f.fill(rect, radius, c.card);
        f.wash(EACH, rect, radius, true);
        f.icon(rect, if self.each { Icon::ChevronUp } else { Icon::ChevronDown }, 13.0, c.secondary);
        f.focus_ring(EACH, rect, radius);
        let says = if self.each { "All screens together" } else { "Each screen by itself" };
        f.hit(EACH, rect, Role::Button, says, true, None);
    }

    /// The battery at the left, what to do with the PC at the right.
    fn draw_footer(&self, f: &mut Frame, row: Rect) {
        let c = f.theme.color;
        let mut rest = row;
        let buttons = [(SETTINGS, Icon::Settings, "Settings"), (LOCK, Icon::Lock, "Lock"), (POWER, Icon::Power, "Power")];
        for (id, icon, label) in buttons.into_iter().rev() {
            let (button, left) = rest.take_right(f.px(30.0), f.px(4.0));
            header_button(f, id, button, icon, 28.0, label, false, true);
            rest = left;
        }
        let Some(battery) = self.battery else { return };
        let text = energy::charge(battery, self.left);
        let style = f.font(TextRole::Callout);
        let (width, _) = f.text.measure(&text, &style);
        let button = Rect { right: (rest.left + f.px(38.0) + width).min(rest.right), ..rest };
        let radius = f.control_radius(button.height());
        f.wash(BATTERY, button, radius, true);
        let (icon, words) = Rect { left: button.left + f.px(6.0), ..button }.take_left(f.px(20.0), f.px(6.0));
        f.icon(icon, energy::battery_icon(battery), 17.0, c.secondary);
        f.text_in(words, &text, TextRole::Callout, c.secondary, Align::Start);
        f.focus_ring(BATTERY, button, radius);
        f.hit(BATTERY, button, Role::Button, &format!("Battery, {text}"), true, None);
    }
}

/// The picture in a `data:image/...;base64,...` URI, at most `size`.
pub(crate) fn data_image(ui: &glaze_ui::Ui, uri: &str, size: (u32, u32)) -> Option<Arc<Image>> {
    let (_, base64) = uri.strip_prefix("data:")?.split_once(";base64,")?;
    ui.decode_image(&decode_base64(base64)?, size).ok().map(Arc::new)
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
}

/// Request consent in a UI context, wait and write off-thread, and always read back the OS
/// state, even on failure. Never leave an optimistic switch showing a refused operation.
pub(super) fn change_radio(cx: &mut Cx, kind: RadioKind, on: bool) {
    let access = windows::Devices::Radios::Radio::RequestAccessAsync();
    cx.lanes.quick(move |_| {
        let result = access
            .and_then(|op| op.join())
            .map_err(|e| e.to_string())
            .and_then(|access| controls::set_radio(kind, on, access));
        Reply::QuickControl(controls::read(), result.err())
    });
}

fn settings(uri: &str) -> Effect {
    system::open(uri.into());
    Effect::Close
}

impl Panel for Quick {
    fn width(&self) -> f32 {
        PAGE
    }

    fn slider_cap(&self, _: HitId) -> f32 {
        LEVEL
    }

    fn view(&self, kit: &mut Kit) {
        kit.frame(|f, area| {
            let gap = f.px(GAP);
            let mut column = Stack::column(area, gap);
            let height = f.px(TILE);
            let tiles = column.next(2.0 * height + gap);
            for (i, tile) in self.tiles().iter().enumerate() {
                self.draw_tile(f, tile, layout::grid(tiles, 2, gap, height, i));
            }
            if let Some(all) = lights::level(&self.lights) {
                let value = all as f32 / 100.0;
                let mut bar = column.next(f.px(LEVEL));
                if self.lights.len() > 1 {
                    let (fold, rest) = bar.take_right(bar.height(), gap);
                    self.draw_fold(f, fold);
                    bar = rest;
                }
                let slider = (BRIGHTNESS, value, "Brightness", Icon::Brightness);
                level(f, bar, slider, None, &percentage(value, false), None);
                for (id, light) in (LIGHTS..).zip(self.lights.iter().filter(|_| self.each && self.lights.len() > 1)) {
                    let value = light.level as f32 / 100.0;
                    let bar = column.next(f.px(LEVEL));
                    let slider = (id, value, &*light.name, Icon::Desktop);
                    level(f, bar, slider, Some(&light.name), &percentage(value, false), None);
                }
            }
            if let Some(volume) = self.volume {
                let value = slider::level(volume);
                let bar = column.next(f.px(LEVEL));
                let slider = (VOLUME, value, "Volume", volume_icon(value, volume.muted));
                let mute = if volume.muted { "Unmute" } else { "Mute" };
                level(f, bar, slider, None, &percentage(value, volume.muted), Some((MUTE, mute)));
            }
            let small = self.small(f.theme.dark());
            let columns = match small.len() {
                n @ ..=4 => n,
                5 | 6 => 3,
                _ => 4,
            };
            let (height, rows) = (f.px(SWITCH), small.len().div_ceil(columns) as f32);
            let grid = column.next(rows * height + (rows - 1.0) * gap);
            for (i, small) in small.iter().enumerate() {
                self.draw_small(f, small, layout::grid(grid, columns, gap, height, i));
            }
            self.player.draw(f, &mut column);
            if let Some(error) = &self.error {
                note(f, &mut column, error, f.theme.color.destructive);
            }
            let footer = column.next(f.px(30.0));
            self.draw_footer(f, footer);
            area.top + column.used()
        });
    }

    fn activate(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        self.error = None;
        let live = self.live.as_ref();
        let (dnd, night, airplane, hotspot) = (
            live.and_then(|l| l.dnd),
            live.and_then(|l| l.night_light),
            live.and_then(|l| l.airplane),
            live.and_then(|l| l.hotspot),
        );
        match id {
            WIFI => self.set_radio(RadioKind::Wifi, cx),
            BLUETOOTH => self.set_radio(RadioKind::Bluetooth, cx),
            WIFI_PAGE => Effect::Turn(Kind::Wifi),
            BLUETOOTH_PAGE => Effect::Turn(Kind::Bluetooth),
            SOUND_PAGE => Effect::Turn(Kind::Mixer),
            ENERGY_PAGE | BATTERY => Effect::Turn(Kind::Energy),
            POWER => Effect::Turn(Kind::Power),
            SETTINGS => settings("ms-settings:"),
            LOCK => {
                system::power(PowerAction::Lock);
                Effect::Close
            }
            DND => self.flip(Toggle::Dnd, dnd, cx),
            NIGHT_LIGHT => self.flip(Toggle::NightLight, night, cx),
            AIRPLANE => self.flip(Toggle::Airplane, airplane, cx),
            DARK => {
                // The panel is drawn again once its look has changed.
                super::set_dark(!cx.look.theme().dark());
                Effect::None
            }
            AWAKE => {
                self.awake = crate::awake::toggle();
                Effect::Redraw
            }
            SCREENSHOT => {
                super::open_capture();
                Effect::Close
            }
            PICK_COLOR => {
                super::pick_color();
                Effect::Close
            }
            HOTSPOT => {
                let Some(on) = hotspot.filter(|_| !self.changing()) else {
                    return Effect::None;
                };
                self.change(cx, move || controls::set_hotspot(!on).err())
            }
            MUTE => {
                let muted = self.volume.is_some_and(|v| v.muted);
                self.volume = cx
                    .lanes
                    .audio()
                    .and_then(|a| a.change(None, Some(!muted), None));
                Effect::Redraw
            }
            EACH => {
                self.each = !self.each;
                Effect::Redraw
            }
            _ if self.player.activate(id) => Effect::Redraw,
            _ => Effect::None,
        }
    }

    fn slider_current(&self, id: HitId) -> Option<f32> {
        match id {
            VOLUME => self.volume.map(slider::level),
            BRIGHTNESS => lights::level(&self.lights).map(|v| v as f32 / 100.0),
            LIGHTS.. => self.lights.get((id - LIGHTS) as usize).map(|light| light.level as f32 / 100.0),
            _ => None,
        }
    }

    fn slide(&mut self, id: HitId, value: f32, done: bool, cx: &mut Cx) -> Effect {
        match id {
            VOLUME => {
                self.volume_drag = !done;
                slider::master(cx.lanes, &mut self.volume, value, done);
                Effect::Redraw
            }
            BRIGHTNESS | LIGHTS.. => {
                self.brightness_drag = !done;
                let level = (value * 100.0).round() as u32;
                self.brightness_read.request();
                let mut lights = self.lights.clone();
                if id == BRIGHTNESS {
                    if lights::level(&lights) != Some(level) {
                        lights = lights::linked(&lights, level);
                    }
                } else if let Some(light) = lights.get_mut((id - LIGHTS) as usize) {
                    light.level = level;
                }
                if lights != self.lights {
                    self.lights = lights;
                    // All of them each time: the last value of one isn't lost when another
                    // follows quickly.
                    if let Some(latest) = self.brightness_writes.push(self.lights.clone()) {
                        cx.lanes.quick(move |lane| match lane.lights.set(&latest()) {
                            Ok(()) => Reply::Done,
                            Err(e) => Reply::Failed(e),
                        });
                    }
                }
                Effect::Redraw
            }
            _ => Effect::None,
        }
    }

    fn reply(&mut self, reply: &Reply, cx: &mut Cx) -> bool {
        match reply {
            Reply::Quick(ticket, state) => {
                if !self.brightness_read.accept(*ticket) {
                    return false;
                }
                let changed = self.lights != state.lights;
                self.lights.clone_from(&state.lights);
                changed
            }
            Reply::QuickControl(live, error) => {
                let change = self.jobs.pop_front().unwrap_or(false);
                let changed = change || error.is_some() || self.live.as_ref() != Some(live);
                if error.is_some() {
                    self.error = error.clone();
                }
                self.live = Some(live.clone());
                changed
            }
            Reply::Outputs(devices) => {
                let output = devices.iter().find(|d| d.default).map(|d| d.name.clone());
                let changed = self.output != output;
                self.output = output;
                if changed && let Some(audio) = cx.lanes.audio.as_mut() {
                    audio.follow_default();
                    self.volume = audio.read();
                }
                changed
            }
            Reply::Bluetooth(Ok(devices)) => {
                let connected = devices.iter().filter(|d| d.connected).map(|d| d.name.clone()).collect();
                let changed = self.connected != connected;
                self.connected = connected;
                changed
            }
            Reply::Failed(e) => {
                log::warn!("quick settings: {e}");
                self.error = Some(e.clone());
                self.brightness_read.request();
                true
            }
            _ => false,
        }
    }

    fn opened(&mut self, cx: &mut Cx) -> bool {
        self.volume = cx.lanes.audio().and_then(|a| a.read());
        self.volume.is_some()
    }

    fn refresh(&mut self, cx: &mut Cx) -> bool {
        // Device changes can arrive in bursts. Submit one read per loop pass.
        if std::mem::take(&mut self.mixer_dirty) {
            cx.lanes.mixer(|lane| Reply::Outputs(lane.devices()));
        }
        if !self.brightness_drag && let Some(ticket) = self.brightness_read.start() {
            cx.lanes.quick(move |lane| Reply::Quick(ticket, lane.read()));
        }
        let previous = self.volume;
        if !self.volume_drag && std::mem::take(&mut self.volume_dirty)
            && let Some(a) = cx.lanes.audio.as_mut()
        {
            a.follow_default();
            self.volume = a.read();
        }
        self.player.sync(cx) || previous != self.volume
    }

    /// A right click opens a tile's page, and Windows' own page of a small switch.
    fn context(&mut self, id: HitId, _: &mut Cx) -> Effect {
        match id {
            WIFI => Effect::Turn(Kind::Wifi),
            BLUETOOTH => Effect::Turn(Kind::Bluetooth),
            HOTSPOT => settings("ms-settings:network-mobilehotspot"),
            DND => settings("ms-settings:notifications"),
            NIGHT_LIGHT => settings("ms-settings:nightlight"),
            DARK => settings("ms-settings:colors"),
            AIRPLANE => settings("ms-settings:network-airplanemode"),
            _ => Effect::None,
        }
    }

    fn tick(&mut self, now: Instant, cx: &mut Cx) -> (bool, Option<Instant>) {
        // One read of everything every few seconds; nothing in between (Rule 2).
        if now >= self.poll_due {
            self.poll_due = now + POLL;
            if self.jobs.is_empty() {
                self.jobs.push_back(false);
                cx.lanes
                    .quick(|_| Reply::QuickControl(controls::read(), None));
            }
            if !self.brightness_drag && let Some(ticket) = {
                self.brightness_read.request();
                self.brightness_read.start()
            } {
                cx.lanes.quick(move |lane| Reply::Quick(ticket, lane.read()));
            }
        }
        let before = (self.battery, self.left, self.awake);
        (self.battery, self.left, self.awake) = (system::battery(), system::battery_left(), crate::awake::on());
        (before != (self.battery, self.left, self.awake), Some(self.poll_due))
    }

    fn changed(&mut self, msg: &Msg, _: &mut Cx) -> bool {
        if matches!(msg, Msg::Flyout(super::Done::Changed(super::Watched::Mixer))) {
            self.mixer_dirty = true;
            return false;
        }
        if matches!(msg, Msg::Volume) {
            self.volume_dirty = true;
            return false;
        }
        if matches!(msg, Msg::Network) {
            let network = network::read(None);
            let changed = self.network != network;
            self.network = network;
            return changed;
        }
        false
    }
}
