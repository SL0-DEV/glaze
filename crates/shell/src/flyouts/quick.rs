//! Control Center (quick settings): header with Settings and Power shortcuts, toggle tiles two
//! to a row, Display and Sound slider cards (with live value readout and output device picker),
//! a Now Playing media card (leased from SMTC only while open), and a battery footer on laptops.
//!
//! Every tile is a real switch with live system readback (`controls`, read every five seconds
//! while open and right after each change): radios, power mode and the hotspot through documented
//! APIs; do not disturb, night light and airplane mode through `toggles` (undocumented, read back
//! after each change). A tile shows the state Windows reports, never the one asked for. Secondary
//! clicks open the matching Settings page.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use glaze_bars::audio::Volume;
use super::slider::{self, Latest, Readback};
use glaze_bars::flyouts::mixer::Device;
use glaze_bars::flyouts::quick::{PowerMode, RadioKind};
use glaze_bars::network::{self, Kind as Link, NetworkInfo};
use glaze_bars::system::{self, Battery};
use glaze_bars::wake::Msg;
use glaze_integrations::{Action, Data, Lease, Provider, media::Action as MediaControl};
use glaze_ui::icons::Icon;
use glaze_ui::layout::{self, Align, Stack};
use glaze_ui::{Entry, Frame, HitId, Image, MenuIcon, Op, Rect, Role, TextRole, Tile};

use super::controls;
use super::kit::{
    Kit, device_icon, header, header_button, slider_card_height, slider_card_labeled, volume_icon,
};
use super::toggles::Toggle;
use super::{Cx, Effect, Kind, Panel, PanelCommand, Reply};

const WIFI: HitId = 1;
const WIFI_MORE: HitId = 2;
const BLUETOOTH: HitId = 3;
const POWER: HitId = 4;
const HOTSPOT: HitId = 5;
const DND: HitId = 6;
const NIGHT_LIGHT: HitId = 7;
const AIRPLANE: HitId = 8;
const BRIGHTNESS: HitId = 9;
const VOLUME: HitId = 10;
const MUTE: HitId = 11;
const MIXER: HitId = 12;
const SETTINGS: HitId = 13;
const BLUETOOTH_MORE: HitId = 14;
const POWER_MENU: HitId = 15;
const OUTPUT_PICKER: HitId = 16;
const MEDIA_PREV: HitId = 17;
const MEDIA_TOGGLE: HitId = 18;
const MEDIA_NEXT: HitId = 19;
const BATTERY_SETTINGS: HitId = 20;

/// A tile's height and the gap between blocks, design px.
const TILE: f32 = 58.0;
const GAP: f32 = 10.0;
/// Media card height, design px.
const MEDIA_CARD_H: f32 = 68.0;

/// Snapshot of the active media session shown in Control Center.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaCard {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub progress: Option<f32>,
    pub artwork_src: Option<String>,
}

pub struct Quick {
    /// What Windows reports (radios, power mode, the toggles), `None` until first read.
    live: Option<controls::State>,
    /// The display's brightness, 0–100 (its own slower read: DDC/CI).
    display: Option<u32>,
    volume: Option<Volume>,
    /// Available audio output devices for the Sound card's device picker dropdown.
    devices: Vec<Device>,
    mixer_dirty: bool,
    switch_output: bool,
    network: NetworkInfo,
    battery: Option<Battery>,
    /// Active SMTC media lease, held only while Control Center is open.
    media_lease: Option<Lease>,
    media_revision: u64,
    media: Option<MediaCard>,
    artwork: Option<Arc<Image>>,
    brightness_drag: bool,
    brightness_writes: Latest<u32>,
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
    /// Anchored output-device dropdown entries.
    menu_entries: Vec<Entry<PanelCommand>>,
}

/// How often the open panel reads the system again. Changes are read back at once; this only
/// follows changes made elsewhere (Windows' own quick settings, a hardware key).
const POLL: Duration = Duration::from_secs(5);

/// What the panel showed when it last closed (the UI thread's).
#[derive(Clone, Default)]
struct Last {
    live: Option<controls::State>,
    display: Option<u32>,
    volume: Option<Volume>,
    devices: Vec<Device>,
}

thread_local! {
    static LAST: std::cell::RefCell<Last> = std::cell::RefCell::default();
}

impl Drop for Quick {
    fn drop(&mut self) {
        let last = Last {
            live: self.live.take(),
            display: self.display,
            volume: self.volume,
            devices: std::mem::take(&mut self.devices),
        };
        LAST.with_borrow_mut(|l| *l = last);
    }
}

impl Quick {
    pub fn new(cx: &mut Cx) -> Self {
        let switch_output = cx.look.switch_output;
        let mut brightness_read = Readback::default();
        brightness_read.request();
        cx.lanes
            .quick(|_| Reply::QuickControl(controls::read(), None));
        cx.lanes.mixer(|lane| Reply::Outputs(lane.devices()));
        let media_lease = crate::integrations::acquire(Provider::Media).ok();
        // A reopen starts from what was last shown, so its first frame has its final layout;
        // the reads that follow update it in place.
        let last = LAST.with_borrow(Clone::clone);
        let mut quick = Self {
            live: last.live,
            display: last.display,
            // The endpoint (COM activation, tens of ms cold) is opened once on screen.
            volume: last.volume,
            devices: last.devices,
            mixer_dirty: false,
            switch_output,
            network: network::read(None),
            battery: system::battery(),
            media_lease,
            media_revision: u64::MAX,
            media: None,
            artwork: None,
            brightness_drag: false,
            brightness_writes: Latest::default(),
            brightness_read,
            volume_drag: false,
            volume_dirty: false,
            error: None,
            jobs: VecDeque::from([false]),
            poll_due: Instant::now() + POLL,
            menu_entries: Vec::new(),
        };
        quick.sync_media(cx);
        quick
    }

    /// Shown with this state (tests).
    #[cfg(test)]
    pub fn with(
        live: controls::State,
        display: Option<u32>,
        volume: Option<Volume>,
        battery: Option<Battery>,
    ) -> Self {
        Self::with_media(live, display, volume, battery, None, Vec::new())
    }

    /// Shown with media and output devices (tests).
    #[cfg(test)]
    pub fn with_media(
        live: controls::State,
        display: Option<u32>,
        volume: Option<Volume>,
        battery: Option<Battery>,
        media: Option<MediaCard>,
        devices: Vec<Device>,
    ) -> Self {
        Self {
            live: Some(live),
            display,
            volume,
            devices,
            mixer_dirty: false,
            switch_output: true,
            network: NetworkInfo {
                kind: Link::Wifi,
                name: Some("Home".into()),
                signal: Some(80),
            },
            battery,
            media_lease: None,
            media_revision: 0,
            media,
            artwork: None,
            brightness_drag: false,
            brightness_writes: Latest::default(),
            brightness_read: Readback::default(),
            volume_drag: false,
            volume_dirty: false,
            error: None,
            jobs: VecDeque::new(),
            poll_due: Instant::now() + POLL,
            menu_entries: Vec::new(),
        }
    }

    /// Pulls the latest media snapshot from the shared SMTC lease without polling.
    fn sync_media(&mut self, cx: &mut Cx) -> bool {
        let Some(lease) = &self.media_lease else {
            return false;
        };
        let snapshot = lease.snapshot();
        if snapshot.revision == self.media_revision {
            return false;
        }
        self.media_revision = snapshot.revision;
        let next = match snapshot.data {
            Some(Data::Media(m)) if !m.title.is_empty() || !m.artist.is_empty() => {
                let progress = match (m.position_ms, m.duration_ms) {
                    (Some(pos), Some(dur)) if dur > 0 => {
                        Some((pos.max(0) as f32 / dur as f32).clamp(0.0, 1.0))
                    }
                    _ => None,
                };
                Some(MediaCard {
                    title: if m.title.is_empty() { m.app_id.clone() } else { m.title },
                    artist: if m.artist.is_empty() { m.app_id } else { m.artist },
                    playing: m.playing,
                    progress,
                    artwork_src: m.artwork,
                })
            }
            _ => None,
        };
        let changed = self.media != next;
        let art_changed = self.media.as_ref().and_then(|m| m.artwork_src.as_deref())
            != next.as_ref().and_then(|m| m.artwork_src.as_deref());
        if art_changed {
            self.artwork = next
                .as_ref()
                .and_then(|m| m.artwork_src.as_deref())
                .and_then(|src| decode_artwork(cx, src));
        }
        self.media = next;
        changed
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
        self.live
            .as_ref()?
            .radios
            .iter()
            .filter(|r| r.kind == kind)
            .map(|r| r.on)
            .reduce(|a, b| a || b)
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

    /// Active audio output device, if known.
    fn active_device(&self) -> Option<&Device> {
        self.devices
            .iter()
            .find(|d| d.default)
            .or_else(|| self.devices.first())
    }

    fn output_menu(&self) -> Vec<Entry<PanelCommand>> {
        let mut entries: Vec<_> = self
            .devices
            .iter()
            .map(|device| Entry::Action {
                label: device.name.clone(),
                command: PanelCommand::SelectAudioOutput(device.id.clone()),
                checked: Some(device.default),
                enabled: self.switch_output,
            })
            .collect();
        entries.push(Entry::Separator);
        let label = if self.switch_output {
            "Sound settings"
        } else {
            "Change output in Settings"
        };
        entries.push(
            Entry::action(label, PanelCommand::OpenSoundSettings)
                .with_icon(MenuIcon::Glyph(Icon::Settings.glyph())),
        );
        entries
    }

    /// The tiles, in Control Center's order: connectivity, then focus and display, then power.
    fn tiles(&self) -> Vec<(Tile<'static>, String)> {
        let live = self.live.as_ref();
        let loading = live.is_none();
        let enabled = !self.changing();
        let on_off = |on: bool| if on { "On" } else { "Off" };
        let mut tiles = Vec::new();
        let wifi = self.radio(RadioKind::Wifi);
        let wifi_detail = match wifi {
            None if loading => "…".to_owned(),
            None => "Unavailable".to_owned(),
            Some(true) => self
                .network
                .name
                .clone()
                .filter(|_| self.network.kind == Link::Wifi)
                .unwrap_or_else(|| "On".into()),
            Some(false) => "Off".into(),
        };
        tiles.push((
            Tile {
                id: WIFI,
                icon: Icon::Wifi(3),
                title: "Wi-Fi",
                subtitle: "",
                on: wifi == Some(true),
                enabled: wifi.is_some() && enabled,
                more: Some(WIFI_MORE),
            },
            wifi_detail,
        ));
        let bluetooth = self.radio(RadioKind::Bluetooth);
        tiles.push((
            Tile {
                id: BLUETOOTH,
                icon: Icon::Bluetooth,
                title: "Bluetooth",
                subtitle: "",
                on: bluetooth == Some(true),
                enabled: bluetooth.is_some() && enabled,
                more: Some(BLUETOOTH_MORE),
            },
            match bluetooth {
                None if loading => "…".into(),
                None => "Unavailable".into(),
                Some(on) => on_off(on).into(),
            },
        ));
        let mut toggle = |id, icon, title, state: Option<bool>| {
            if let Some(on) = state {
                tiles.push((
                    Tile {
                        id,
                        icon,
                        title,
                        subtitle: "",
                        on,
                        enabled,
                        more: None,
                    },
                    on_off(on).into(),
                ));
            }
        };
        toggle(DND, Icon::Moon, "Do Not Disturb", live.and_then(|l| l.dnd));
        toggle(
            NIGHT_LIGHT,
            Icon::NightLight,
            "Night Light",
            live.and_then(|l| l.night_light),
        );
        toggle(
            AIRPLANE,
            Icon::Airplane,
            "Airplane Mode",
            live.and_then(|l| l.airplane),
        );
        toggle(
            HOTSPOT,
            Icon::Hotspot,
            "Hotspot",
            live.and_then(|l| l.hotspot),
        );
        let power = live.and_then(|l| l.power);
        tiles.push((
            Tile {
                id: POWER,
                icon: Icon::Gauge,
                title: "Power Mode",
                subtitle: "",
                on: power.is_some_and(|p| p != PowerMode::Balanced),
                enabled: power.is_some() && enabled,
                more: None,
            },
            match power {
                None if loading => "…".into(),
                None => "Unavailable".into(),
                Some(mode) => power_label(mode).into(),
            },
        ));
        tiles
    }

    /// Draws the Now Playing media card inside `rect`.
    fn draw_media(&self, f: &mut Frame, rect: Rect, media: &MediaCard) {
        let c = f.theme.color;
        let inner = f.card(rect);
        let art_size = inner.height().min(f.px(44.0));
        let (art_slot, rest) = inner.take_left(art_size, f.px(10.0));
        let art_rect = art_slot.place(art_size, art_size, Align::Center, Align::Center);
        let art_radius = f.px(f.theme.radius.small + 2.0);
        if let Some(image) = &self.artwork {
            f.push(Op::RoundedImage {
                rect: art_rect,
                image: image.clone(),
                opacity: 1.0,
                source: None,
                radius: art_radius,
            });
        } else {
            f.fill(art_rect, art_radius, c.accent);
            f.icon(art_rect, Icon::Music, 20.0, c.on_accent);
        }
        // Transport controls at the right: Previous, Play/Pause (filled), Next.
        let (next_r, rest) = rest.take_right(f.px(26.0), f.px(2.0));
        let (toggle_r, rest) = rest.take_right(f.px(32.0), f.px(2.0));
        let (prev_r, info) = rest.take_right(f.px(26.0), f.px(8.0));
        header_button(f, MEDIA_PREV, prev_r, Icon::Previous, 26.0, "Previous track", false, true);
        f.icon_button(
            MEDIA_TOGGLE,
            toggle_r,
            if media.playing { Icon::Pause } else { Icon::Play },
            32.0,
            if media.playing { "Pause" } else { "Play" },
            true,
        );
        header_button(f, MEDIA_NEXT, next_r, Icon::Next, 26.0, "Next track", false, true);
        // Track title, artist, and optional progress bar.
        let (title_r, below) = info.take_top(f.line(TextRole::Headline), f.px(1.0));
        f.text_in(title_r, &media.title, TextRole::Headline, c.label, Align::Start);
        let (artist_r, prog_area) = below.take_top(f.line(TextRole::Footnote), f.px(4.0));
        f.text_in(artist_r, &media.artist, TextRole::Footnote, c.secondary, Align::Start);
        if let Some(progress) = media.progress
            && prog_area.height() >= f.px(3.0)
        {
            let bar = prog_area.place(prog_area.width(), f.px(3.0), Align::Start, Align::Center);
            f.progress(bar, progress, None);
        }
    }
}

/// Decodes a `data:image/...;base64,...` URI or file path into a `glaze_ui::Image`.
fn decode_artwork(cx: &mut Cx, src: &str) -> Option<Arc<Image>> {
    if let Some(rest) = src.strip_prefix("data:") {
        let (_, b64) = rest.split_once(";base64,")?;
        let bytes = decode_base64(b64)?;
        return cx.ui.decode_image(&bytes, (96, 96)).ok().map(Arc::new);
    }
    cx.image(Some(src))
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

fn power_label(mode: PowerMode) -> &'static str {
    match mode {
        PowerMode::Efficiency => "Best efficiency",
        PowerMode::Balanced => "Balanced",
        PowerMode::Performance => "Best performance",
    }
}

fn next_power(mode: PowerMode) -> PowerMode {
    match mode {
        PowerMode::Efficiency => PowerMode::Balanced,
        PowerMode::Balanced => PowerMode::Performance,
        PowerMode::Performance => PowerMode::Efficiency,
    }
}

impl Panel for Quick {
    fn width(&self) -> f32 {
        360.0
    }

    fn view(&self, kit: &mut Kit) {
        let tiles = self.tiles();
        let brightness = self.display;
        let volume = self.volume;
        let battery = self.battery;
        let error = self.error.as_deref();
        let active_device = self.active_device().map(|d| d.name.clone());
        let has_picker = self.devices.len() > 1;
        kit.frame(|f, area| {
            let c = f.theme.color;
            let gap = f.px(GAP);
            let mut column = Stack::column(area, gap);
            header(
                f,
                &mut column,
                "Control Center",
                &[
                    (SETTINGS, Icon::Settings, "All settings", false),
                    (POWER_MENU, Icon::Power, "Power", false),
                ],
            );
            // The tiles, two to a row; an odd trailing tile spans the full width cleanly.
            let height = f.px(TILE);
            let rows = tiles.len().div_ceil(2);
            let grid = column.next(rows as f32 * height + rows.saturating_sub(1) as f32 * gap);
            for (i, (tile, subtitle)) in tiles.iter().enumerate() {
                let mut cell = layout::grid(grid, 2, gap, height, i);
                if tiles.len() % 2 == 1 && i + 1 == tiles.len() {
                    cell.left = grid.left;
                    cell.right = grid.right;
                }
                let tile = Tile {
                    subtitle: subtitle.as_str(),
                    ..tile.clone()
                };
                f.tile(&tile, cell);
            }
            // Display and Sound, each a card with live value readout and a Control Center slider.
            let card = slider_card_height(f);
            if let Some(level) = brightness {
                let pct = format!("{level}%");
                slider_card_labeled(
                    f,
                    column.next(card),
                    "Display",
                    Some(&pct),
                    &[],
                    (BRIGHTNESS, level as f32 / 100.0, "Brightness", Icon::Brightness),
                );
            }
            if let Some(volume) = volume {
                let level = if volume.muted { 0.0 } else { volume.level };
                let icon = volume_icon(level, volume.muted);
                let mute_label = if volume.muted { "Unmute" } else { "Mute" };
                let pct = if volume.muted {
                    "Muted".to_owned()
                } else {
                    format!("{}%", (level * 100.0).round() as u32)
                };
                let mut btns = Vec::with_capacity(3);
                if has_picker {
                    let dev_icon = active_device
                        .as_deref()
                        .map_or(Icon::Speaker, device_icon);
                    btns.push((OUTPUT_PICKER, dev_icon, "Audio output", false));
                }
                btns.push((MUTE, icon, mute_label, volume.muted));
                btns.push((MIXER, Icon::ChevronRight, "Volume mixer", false));
                slider_card_labeled(
                    f,
                    column.next(card),
                    "Sound",
                    Some(&pct),
                    &btns,
                    (VOLUME, level, "Volume", icon),
                );
            }
            if let Some(media) = &self.media {
                let rect = column.next(f.px(MEDIA_CARD_H));
                self.draw_media(f, rect, media);
            }
            if let Some(error) = error {
                let width = column.rect.width();
                let lines = f.line_count(error, TextRole::Footnote, width, 2);
                let at = column.next(lines as f32 * f.line(TextRole::Footnote));
                f.paragraph(at.left, at.top, width, error, TextRole::Footnote, c.destructive, 2);
            }
            // Battery footer (shown only on battery-powered devices).
            if let Some(b) = battery {
                let foot = column.next(f.px(28.0));
                let radius = f.control_radius(foot.height());
                f.wash(BATTERY_SETTINGS, foot, radius, true);
                let inner = Rect {
                    left: foot.left + f.px(4.0),
                    right: foot.right - f.px(4.0),
                    ..foot
                };
                let (chev, rest) = inner.take_right(f.px(16.0), f.px(4.0));
                f.icon(chev, Icon::ChevronRight, 13.0, c.tertiary);
                let text = format!(
                    "{}%{}",
                    b.percent,
                    if b.charging { " · Charging" } else { "" }
                );
                let (icon_r, text_r) = rest.take_left(f.px(20.0), f.px(6.0));
                let level = if b.charging {
                    Icon::Charging
                } else {
                    Icon::Battery((b.percent / 10).min(10))
                };
                f.icon(icon_r, level, 16.0, c.secondary);
                f.text_in(text_r, &text, TextRole::Callout, c.secondary, Align::Start);
                f.focus_ring(BATTERY_SETTINGS, foot, radius);
                f.hit(
                    BATTERY_SETTINGS,
                    foot,
                    Role::Button,
                    &format!("Battery {text}"),
                    true,
                    None,
                );
            }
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
            WIFI_MORE => Effect::Switch(Kind::Wifi),
            BLUETOOTH => self.set_radio(RadioKind::Bluetooth, cx),
            BLUETOOTH_MORE => settings("ms-settings:bluetooth"),
            DND => self.flip(Toggle::Dnd, dnd, cx),
            NIGHT_LIGHT => self.flip(Toggle::NightLight, night, cx),
            AIRPLANE => self.flip(Toggle::Airplane, airplane, cx),
            POWER => {
                let Some(mode) = live.and_then(|l| l.power).filter(|_| !self.changing()) else {
                    return Effect::None;
                };
                let next = next_power(mode);
                self.change(cx, move || controls::set_power_mode(next).err())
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
            OUTPUT_PICKER => {
                if self.devices.is_empty() {
                    return Effect::Switch(Kind::Mixer);
                }
                self.menu_entries = self.output_menu();
                Effect::Menu
            }
            MIXER => Effect::Switch(Kind::Mixer),
            POWER_MENU => Effect::Switch(Kind::Power),
            SETTINGS => settings("ms-settings:"),
            BATTERY_SETTINGS => settings("ms-settings:powersleep"),
            MEDIA_PREV | MEDIA_TOGGLE | MEDIA_NEXT => {
                if let Some(lease) = &self.media_lease {
                    let action = match id {
                        MEDIA_PREV => MediaControl::Previous,
                        MEDIA_NEXT => MediaControl::Next,
                        _ => MediaControl::Toggle,
                    };
                    let _ = lease.action(Action::Media(action));
                }
                Effect::Redraw
            }
            _ => Effect::None,
        }
    }

    fn menu(&mut self) -> Vec<Entry<PanelCommand>> {
        std::mem::take(&mut self.menu_entries)
    }

    fn command(&mut self, command: PanelCommand, cx: &mut Cx) -> Effect {
        match command {
            PanelCommand::SelectAudioOutput(id) => {
                if !self.switch_output {
                    return settings("ms-settings:sound");
                }
                cx.lanes.mixer(move |lane| match lane.set_output(&id) {
                    Ok(()) => Reply::Outputs(lane.devices()),
                    Err(e) => Reply::Failed(e),
                });
                Effect::Redraw
            }
            PanelCommand::OpenSoundSettings => settings("ms-settings:sound"),
            _ => Effect::None,
        }
    }

    fn slider_current(&self, id: HitId) -> Option<f32> {
        match id {
            VOLUME => self.volume.map(slider::level),
            BRIGHTNESS => self.display.map(|v| v as f32 / 100.0),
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
            BRIGHTNESS => {
                self.brightness_drag = !done;
                let level = (value * 100.0).round() as u32;
                self.brightness_read.request();
                if self.display.replace(level) != Some(level)
                    && let Some(latest) = self.brightness_writes.push(level)
                {
                    cx.lanes.quick(move |lane| match lane.set_brightness(latest()) {
                        Ok(()) => Reply::Done,
                        Err(e) => Reply::Failed(e),
                    });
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
                let changed = self.display != state.brightness;
                self.display = state.brightness;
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
                let changed = self.devices != *devices;
                let switched = self.devices.iter().find(|d| d.default).map(|d| &d.id)
                    != devices.iter().find(|d| d.default).map(|d| &d.id);
                self.devices.clone_from(devices);
                if switched && let Some(audio) = cx.lanes.audio.as_mut() {
                    audio.follow_default();
                    self.volume = audio.read();
                }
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
        self.sync_media(cx) || previous != self.volume
    }

    fn context(&mut self, id: HitId, _: &mut Cx) -> Effect {
        match id {
            WIFI => settings("ms-settings:network-wifi"),
            BLUETOOTH => settings("ms-settings:bluetooth"),
            POWER => settings("ms-settings:powersleep"),
            HOTSPOT => settings("ms-settings:network-mobilehotspot"),
            DND => settings("ms-settings:notifications"),
            NIGHT_LIGHT => settings("ms-settings:nightlight"),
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
        (false, Some(self.poll_due))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_menu_only_offers_device_switches_when_permitted() {
        let mut quick = Quick::with(Default::default(), None, None, None);
        quick.devices = vec![
            Device { id: "a".into(), name: "Speakers".into(), default: true },
            Device { id: "b".into(), name: "Headset".into(), default: false },
        ];
        for enabled in [true, false] {
            quick.switch_output = enabled;
            let menu = quick.output_menu();
            assert!(matches!(menu[0].plain(), Entry::Action { checked: Some(true), .. }));
            assert_eq!(menu[1].selectable(), enabled);
            assert!(matches!(menu[1].plain(), Entry::Action {
                command: PanelCommand::SelectAudioOutput(id), ..
            } if id == "b"));
            assert!(menu.last().unwrap().selectable());
            assert!(menu.last().unwrap().icon().is_some());
        }
    }
}
