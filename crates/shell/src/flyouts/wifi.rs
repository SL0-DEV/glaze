//! Wi-Fi: the radio switch, the networks in range (signal, security), connecting and
//! disconnecting (the `wifi` lane; its scan notification refreshes the list). Nothing expands
//! inline: clicking an open or saved network connects directly, password-protected networks hand
//! off to Windows' own prompt (`ms-availablenetworks:`), enterprise ones to Settings, and right-
//! clicking (or clicking the connected network) opens an anchored action menu. Typing filters
//! long lists cleanly.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use glaze_bars::flyouts::quick::RadioKind;
use glaze_bars::flyouts::wifi::{Network, Security, WifiError, WifiState};
use glaze_bars::flyouts::{Done, Watched};
use glaze_bars::system;
use glaze_bars::wake::Msg;
use glaze_ui::icons::Icon;
use glaze_ui::layout::{Align, Stack};
use glaze_ui::{
    Accessory, ButtonKind, Entry, Frame, HitId, Lead, ListRow, Rect, Scroll, TextRole,
};

use super::filter::TypeFilter;
use super::kit::{CARD_INSET, HEADER_HEIGHT, Kit, footer, header_button, row_separator};
use super::{Cx, Effect, LIST, Panel, PanelCommand, Reply, controls};

/// How often the open panel reads the radio again (a change is read back at once).
const POLL: Duration = Duration::from_secs(5);

const RADIO: HitId = 1;
const SCAN: HitId = 2;
const SETTINGS: HitId = 3;
const LOCATION: HitId = 4;
const ETHERNET: HitId = 8;
const VPN: HitId = 9;
const CLEAR_FILTER: HitId = 10;

/// What a network takes to join from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    /// Connected: it can only be left.
    Leave,
    /// A saved profile or an open network: one click.
    Direct,
    /// A password: Windows' own prompt asks for it.
    Prompt,
    /// Enterprise sign-in and the rest: Settings.
    Settings,
}

pub fn join(network: &Network) -> Join {
    match network.security {
        _ if network.connected => Join::Leave,
        _ if network.known => Join::Direct,
        Security::Open => Join::Direct,
        Security::Wpa2 | Security::Wpa3 | Security::Wpa => Join::Prompt,
        Security::Enterprise | Security::Other => Join::Settings,
    }
}

/// 1 to 4 bars for a 0-100 signal quality.
pub fn bars(signal: u32) -> usize {
    match signal {
        0..=24 => 1,
        25..=49 => 2,
        50..=74 => 3,
        _ => 4,
    }
}

thread_local! {
    /// The networks and the radio when the panel last closed (the UI thread's).
    static LAST: std::cell::RefCell<(Option<WifiState>, Option<bool>)> =
        const { std::cell::RefCell::new((None, None)) };
}

impl Drop for Wifi {
    fn drop(&mut self) {
        let last = (self.state.take(), self.radio);
        LAST.with_borrow_mut(|l| *l = last);
    }
}

pub struct Wifi {
    state: Option<WifiState>,
    radio: Option<bool>,
    /// Network currently being connected to or highlighted.
    pending_ssid: Option<String>,
    status: Option<String>,
    /// Type-to-filter state for long network lists.
    filter: TypeFilter,
    /// Anchored secondary-action menu (`Effect::Menu`).
    menu_entries: Vec<Entry<PanelCommand>>,
    /// The list's scroll position (only the networks scroll).
    scroll: Scroll,
    /// Quick-lane reads of the radio in flight, oldest first: `true` for a change (see `quick`).
    jobs: VecDeque<bool>,
    /// When the radio is read again.
    poll_due: Instant,
}

impl Wifi {
    pub fn new(cx: &mut Cx) -> Self {
        cx.lanes.wifi(|lane| {
            lane.scan();
            Reply::Wifi(lane.read())
        });
        cx.lanes
            .quick(|_| Reply::QuickControl(controls::read(), None));
        Self {
            // What was last shown, so a reopen keeps its layout (see `quick`).
            state: LAST.with_borrow(|l| l.0.clone()),
            radio: LAST.with_borrow(|l| l.1),
            pending_ssid: None,
            status: None,
            filter: TypeFilter::default(),
            menu_entries: Vec::new(),
            scroll: Scroll::new(&cx.look.theme().motion),
            jobs: VecDeque::from([false]),
            poll_due: Instant::now() + POLL,
        }
    }

    #[cfg(test)]
    pub fn with(state: WifiState, radio: Option<bool>, highlighted: Option<&str>) -> Self {
        Self {
            state: Some(state),
            radio,
            pending_ssid: highlighted.map(Into::into),
            status: None,
            filter: TypeFilter::default(),
            menu_entries: Vec::new(),
            scroll: Scroll::default(),
            jobs: VecDeque::new(),
            poll_due: Instant::now() + POLL,
        }
    }

    /// Networks matching the active type-to-filter, with original indices preserved.
    fn visible(&self) -> Vec<(usize, &Network)> {
        let Some(state) = &self.state else {
            return Vec::new();
        };
        state
            .networks
            .iter()
            .enumerate()
            .filter(|(_, n)| self.filter.matches(&n.ssid))
            .collect()
    }

    fn network(&self, id: HitId) -> Option<&Network> {
        let index = id.checked_sub(LIST)? as usize;
        self.state.as_ref()?.networks.get(index)
    }

    fn connect_network(&mut self, network: &Network, cx: &mut Cx) -> Effect {
        match join(network) {
            Join::Leave => self.open_network_menu(network),
            Join::Direct => {
                let ssid = network.ssid.clone();
                self.pending_ssid = Some(ssid.clone());
                self.status = Some(format!("Connecting to {ssid}…"));
                cx.lanes.wifi(move |lane| match lane.connect(&ssid, None) {
                    Ok(()) => Reply::Done,
                    Err(e) => Reply::Failed(e),
                });
                Effect::Redraw
            }
            Join::Prompt => open("ms-availablenetworks:"),
            Join::Settings => open("ms-settings:network-wifi"),
        }
    }

    fn open_network_menu(&mut self, network: &Network) -> Effect {
        let mut entries = Vec::new();
        let join = join(network);
        let action = match join {
            Join::Leave => Entry::action("Disconnect", PanelCommand::WifiDisconnect),
            Join::Direct => Entry::action(
                "Connect",
                PanelCommand::WifiConnect(network.ssid.clone()),
            ),
            Join::Prompt => Entry::action("Connect…", PanelCommand::WifiPrompt),
            Join::Settings => Entry::action("Connect in Settings", PanelCommand::WifiSettings),
        };
        let settings = glaze_ui::MenuIcon::Glyph(Icon::Settings.glyph());
        if join == Join::Settings {
            entries.push(action.with_icon(settings));
        } else {
            entries.push(action);
            entries.push(Entry::Separator);
            entries.push(
                Entry::action("Wi-Fi settings", PanelCommand::WifiSettings).with_icon(settings),
            );
        }
        self.menu_entries = entries;
        Effect::Menu
    }
}

fn security(network: &Network) -> &'static str {
    if network.connected {
        return match network.security {
            Security::Open => "Connected · Open",
            Security::Wpa3 => "Connected · WPA3",
            Security::Enterprise => "Connected · Enterprise",
            _ => "Connected · Secured",
        };
    }
    match network.security {
        Security::Open => "Open",
        Security::Wpa3 => "Secured (WPA3)",
        Security::Wpa => "Secured (WPA)",
        Security::Enterprise => "Enterprise",
        Security::Wpa2 | Security::Other => {
            if network.known {
                "Saved · Secured"
            } else {
                "Secured"
            }
        }
    }
}

impl Panel for Wifi {
    fn width(&self) -> f32 {
        340.0
    }

    fn view(&self, kit: &mut Kit) {
        kit.frame(|f, area| {
            let c = f.theme.color;
            let gap = f.px(8.0);
            let mut column = Stack::column(area, gap);
            // Unified header: Title2, radio switch, and scan button.
            let head = column.next(f.px(HEADER_HEIGHT));
            let (scan, title) = head.take_right(f.px(30.0), f.px(4.0));
            header_button(f, SCAN, scan, Icon::Refresh, 28.0, "Scan again", false, true);
            let title = match self.radio {
                Some(on) => {
                    let mid = title.top + title.height() / 2.0;
                    let switch = f.switch(
                        RADIO,
                        title.right,
                        mid,
                        on,
                        "Wi-Fi",
                        !self.jobs.contains(&true),
                    );
                    Rect {
                        right: switch.left - f.px(8.0),
                        ..title
                    }
                }
                None => title,
            };
            f.text_in(title, "Wi-Fi", TextRole::Title2, c.label, Align::Start);

            // Optional type-to-filter bar when active.
            self.filter.view(f, &mut column, CLEAR_FILTER);

            // Reserve room for status line + footer + Ethernet/VPN buttons.
            let status_h = self
                .status
                .as_ref()
                .map_or(0.0, |_| f.line(TextRole::Footnote) + gap);
            let footer_h = f.px(9.0)
                + f.px(f.theme.metrics.row_single)
                + f.px(f.theme.metrics.control)
                + 3.0 * gap
                + status_h;
            let notice = |f: &mut Frame, column: &mut Stack, icon, title: &str, detail| {
                let rect = column.rest();
                let h = f.empty(rect, Some(icon), title, detail);
                column.next(h);
            };
            match &self.state {
                None => notice(f, &mut column, Icon::Wifi(3), "Looking for networks…", None),
                Some(WifiState {
                    error: Some(WifiError::Location),
                    ..
                }) => {
                    notice(
                        f,
                        &mut column,
                        Icon::Location,
                        "Location access is off",
                        Some("Windows shows apps Wi-Fi networks only with location access on."),
                    );
                    let row = column.next(f.px(f.theme.metrics.control));
                    let (w, _) = f.button_size("Location settings", false);
                    let r = row.place(w, row.height(), Align::Center, Align::Center);
                    f.button(LOCATION, r, "Location settings", None, ButtonKind::Gray, true);
                }
                Some(WifiState {
                    error: Some(WifiError::NoAdapter),
                    ..
                }) => notice(f, &mut column, Icon::Offline, "No Wi-Fi adapter", None),
                Some(WifiState { error: Some(_), .. }) => notice(
                    f,
                    &mut column,
                    Icon::Offline,
                    "Wi-Fi isn't available right now",
                    None,
                ),
                Some(state) if state.networks.is_empty() => {
                    let (icon, title) = if self.radio == Some(false) {
                        (Icon::Offline, "Wi-Fi is off")
                    } else {
                        (Icon::Wifi(3), "Looking for networks…")
                    };
                    notice(f, &mut column, icon, title, None)
                }
                Some(_) => {
                    let visible = self.visible();
                    if visible.is_empty() {
                        notice(
                            f,
                            &mut column,
                            Icon::Search,
                            "No matching networks",
                            Some("Press Escape to clear the filter."),
                        );
                    } else {
                        // Networks live inside a concentric card in a scroll view; no inline expansion.
                        let width = column.rect.width();
                        let row_h = f.px(f.theme.metrics.row);
                        let inset = f.px(CARD_INSET);
                        let content = visible.len() as f32 * row_h + 2.0 * inset;
                        let room = (column.rest().height() - footer_h).max(row_h + 2.0 * inset);
                        let viewport = column.next(content.min(room));
                        f.scroll(viewport, &self.scroll, Instant::now(), |f, at| {
                            let card = Rect::new(at.x, at.y, width, content);
                            f.fill(card, f.px(f.theme.radius.card), c.card);
                            let inner = card.inflate(-inset);
                            let mut list = Stack::column(inner, 0.0);
                            for (pos, &(idx, network)) in visible.iter().enumerate() {
                                let rect = list.next(row_h);
                                if pos > 0 {
                                    row_separator(f, inner, rect.top);
                                }
                                let is_pending =
                                    self.pending_ssid.as_deref() == Some(network.ssid.as_str());
                                let accessory = if network.connected {
                                    Accessory::Check
                                } else {
                                    match join(network) {
                                        Join::Prompt => Accessory::Text("Password"),
                                        Join::Settings => Accessory::Chevron,
                                        _ => Accessory::None,
                                    }
                                };
                                let row = ListRow {
                                    id: LIST + idx as HitId,
                                    lead: Lead::Badge(
                                        Icon::Wifi(bars(network.signal) as u8 - 1),
                                        network.connected,
                                    ),
                                    title: &network.ssid,
                                    subtitle: Some(security(network)),
                                    accessory,
                                    selected: is_pending && !network.connected,
                                    enabled: true,
                                };
                                f.row(&row, rect);
                            }
                            content
                        });
                    }
                }
            }
            if let Some(status) = &self.status {
                let line = column.next(f.line(TextRole::Footnote));
                f.text_in(line, status, TextRole::Footnote, c.secondary, Align::Start);
            }
            footer(f, &mut column, SETTINGS, "Network & internet settings");
            let buttons = column.next(f.px(f.theme.metrics.control));
            let btn_gap = f.px(8.0);
            let w = (buttons.width() - btn_gap) / 2.0;
            f.button(
                ETHERNET,
                Rect {
                    right: buttons.left + w,
                    ..buttons
                },
                "Ethernet",
                Some(Icon::Ethernet),
                ButtonKind::Gray,
                true,
            );
            f.button(
                VPN,
                Rect {
                    left: buttons.right - w,
                    ..buttons
                },
                "VPN",
                Some(Icon::Lock),
                ButtonKind::Gray,
                true,
            );
            area.top + column.used()
        });
    }

    fn activate(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        if id == CLEAR_FILTER {
            self.filter.clear();
            self.scroll.reset();
            return Effect::Redraw;
        }
        if id == ETHERNET || id == VPN {
            system::open(
                if id == ETHERNET {
                    "ms-settings:network-ethernet"
                } else {
                    "ms-settings:network-vpn"
                }
                .into(),
            );
            return Effect::Close;
        }
        match id {
            RADIO => {
                if self.jobs.contains(&true) {
                    return Effect::None;
                }
                let Some(on) = self.radio else {
                    return Effect::None;
                };
                self.jobs.push_back(true);
                self.status = None;
                super::quick::change_radio(cx, RadioKind::Wifi, !on);
                Effect::Redraw
            }
            SCAN => {
                self.status = Some("Scanning…".into());
                cx.lanes.wifi(|lane| {
                    lane.scan();
                    Reply::Wifi(lane.read())
                });
                Effect::Redraw
            }
            SETTINGS => open("ms-settings:network-status"),
            LOCATION => open("ms-settings:privacy-location"),
            id => {
                let Some(network) = self.network(id).cloned() else {
                    return Effect::None;
                };
                self.connect_network(&network, cx)
            }
        }
    }

    fn context(&mut self, id: HitId, _: &mut Cx) -> Effect {
        let Some(network) = self.network(id).cloned() else {
            return Effect::None;
        };
        self.open_network_menu(&network)
    }

    fn menu(&mut self) -> Vec<Entry<PanelCommand>> {
        std::mem::take(&mut self.menu_entries)
    }

    fn command(&mut self, command: PanelCommand, cx: &mut Cx) -> Effect {
        match command {
            PanelCommand::WifiConnect(ssid) => {
                self.pending_ssid = Some(ssid.clone());
                self.status = Some(format!("Connecting to {ssid}…"));
                cx.lanes.wifi(move |lane| match lane.connect(&ssid, None) {
                    Ok(()) => Reply::Done,
                    Err(e) => Reply::Failed(e),
                });
                Effect::Redraw
            }
            PanelCommand::WifiDisconnect => {
                self.status = Some("Disconnecting…".into());
                cx.lanes.wifi(|lane| match lane.disconnect() {
                    Ok(()) => Reply::Done,
                    Err(e) => Reply::Failed(e),
                });
                Effect::Redraw
            }
            PanelCommand::WifiPrompt => open("ms-availablenetworks:"),
            PanelCommand::WifiSettings => open("ms-settings:network-wifi"),
            _ => Effect::None,
        }
    }

    fn wheel(&mut self, _: Option<HitId>, delta: i16, cx: &mut Cx) -> Effect {
        if self.scroll.wheel(delta, cx.scale, Instant::now()) {
            Effect::Redraw
        } else {
            Effect::None
        }
    }

    fn key(&mut self, key: u16, _: &mut Cx) -> Option<Effect> {
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_NEXT, VK_PRIOR};
        if key == VK_NEXT.0 || key == VK_PRIOR.0 {
            self.scroll.page(key == VK_NEXT.0, Instant::now());
            return Some(Effect::Redraw);
        }
        if self.filter.on_key(key) {
            self.scroll.reset();
            return Some(Effect::Redraw);
        }
        None
    }

    fn reply(&mut self, reply: &Reply, cx: &mut Cx) -> bool {
        match reply {
            Reply::Wifi(state) => {
                let changed = self.state.as_ref() != Some(state) || self.status.is_some();
                self.state = Some(state.clone());
                if self.status.as_deref() == Some("Scanning…") {
                    self.status = None;
                }
                if let Some(ssid) = &self.pending_ssid
                    && state.networks.iter().any(|n| &n.ssid == ssid && n.connected)
                {
                    self.pending_ssid = None;
                    self.status = None;
                }
                changed
            }
            Reply::Quick(_, quick) => {
                let radio = quick
                    .radios
                    .iter()
                    .find(|r| r.kind == RadioKind::Wifi)
                    .map(|r| r.on);
                let changed = radio != self.radio;
                self.radio = radio;
                changed
            }
            Reply::QuickControl(live, error) => {
                self.jobs.pop_front();
                let radio = live
                    .radios
                    .iter()
                    .filter(|r| r.kind == RadioKind::Wifi)
                    .map(|r| r.on)
                    .reduce(|a, b| a || b);
                let changed = radio != self.radio || error.is_some();
                if radio != self.radio {
                    cx.lanes.wifi(|lane| {
                        lane.scan();
                        Reply::Wifi(lane.read())
                    });
                }
                self.radio = radio;
                if error.is_some() {
                    self.status = error.clone();
                }
                changed
            }
            Reply::Done => {
                self.status = None;
                cx.lanes.wifi(|lane| Reply::Wifi(lane.read()));
                true
            }
            Reply::Failed(e) => {
                self.pending_ssid = None;
                self.status = Some(e.clone());
                true
            }
            _ => false,
        }
    }

    fn changed(&mut self, msg: &Msg, cx: &mut Cx) -> bool {
        if matches!(msg, Msg::Flyout(Done::Changed(Watched::Wifi))) {
            cx.lanes.wifi(|lane| Reply::Wifi(lane.read()));
        }
        false
    }

    fn tick(&mut self, now: Instant, cx: &mut Cx) -> (bool, Option<Instant>) {
        // The radio every few seconds; the scroll's glide and fade at frame rate while they run.
        if now >= self.poll_due {
            self.poll_due = now + POLL;
            if self.jobs.is_empty() {
                self.jobs.push_back(false);
                cx.lanes
                    .quick(|_| Reply::QuickControl(controls::read(), None));
            }
        }
        let (scrolled, next) = self.scroll.tick(now);
        (scrolled, Some(next.map_or(self.poll_due, |n| n.min(self.poll_due))))
    }
}

fn open(uri: &str) -> Effect {
    system::open(uri.into());
    Effect::Close
}
