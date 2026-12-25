//! Wi-Fi and what else connects this PC: the radio switch, a cable that is plugged in, the
//! networks in range (the `wifi` lane; its scan notification refreshes the list) and the VPNs.
//! A click joins an open or saved network; one with a password asks for it here, in place of the
//! list. Only company networks with a sign-in of their own go to Settings. A click on the
//! connected network, or a right click on any, opens a menu. Typing filters long lists.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use glaze_bars::flyouts::controls;
use glaze_bars::flyouts::quick::RadioKind;
use glaze_bars::flyouts::vpn::{self, Profile};
use glaze_bars::flyouts::wifi::{Network, Security, WifiError, WifiState, valid_password};
use glaze_bars::flyouts::{Done, Watched};
use glaze_bars::network::{self, Kind as Link, NetworkInfo};
use glaze_bars::system;
use glaze_bars::wake::Msg;
use glaze_ui::icons::Icon;
use glaze_ui::layout::{Align, Stack};
use glaze_ui::{
    Accessory, ButtonKind, Entry, Frame, HitId, Lead, ListRow, Op, Rect, Scroll, TextField, TextRole,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_NEXT, VK_PRIOR};

use super::filter::TypeFilter;
use super::kit::{
    CARD_INSET, Kit, PAGE, header, header_button, list_card, note, note_height, row_separator,
};
use super::{Cx, Effect, LIST, Panel, PanelCommand, Reply};

/// How often the open panel reads the radio again (a change is read back at once).
const POLL: Duration = Duration::from_secs(5);

const RADIO: HitId = 1;
const SCAN: HitId = 2;
const SETTINGS: HitId = 3;
const LOCATION: HitId = 4;
const JOIN: HitId = 5;
const CANCEL: HitId = 6;
/// Shows the password's letters, or hides them again.
const REVEAL: HitId = 7;
const CLEAR_FILTER: HitId = 10;
/// VPN connections: `VPNS + index`.
const VPNS: HitId = 100;

const SCANNING: &str = "Scanning…";

/// What a network takes to join from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    /// Connected: it can only be left.
    Leave,
    /// A saved profile or an open network: one click.
    Direct,
    /// A password, asked for in the panel.
    Password,
    /// Enterprise sign-in and the rest: Settings.
    Settings,
}

pub fn join(network: &Network) -> Join {
    match network.security {
        _ if network.connected => Join::Leave,
        _ if network.known => Join::Direct,
        Security::Open => Join::Direct,
        Security::Wpa2 | Security::Wpa3 | Security::Wpa => Join::Password,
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

/// What the panel showed when it last closed (the UI thread's).
#[derive(Clone, Default)]
struct Last {
    state: Option<WifiState>,
    radio: Option<bool>,
    vpns: Vec<Profile>,
}

thread_local! {
    static LAST: std::cell::RefCell<Last> = std::cell::RefCell::default();
}

impl Drop for Wifi {
    fn drop(&mut self) {
        LAST.set(Last { state: self.state.take(), radio: self.radio, vpns: std::mem::take(&mut self.vpns) });
    }
}

/// The password of a network, being typed.
struct Asking {
    ssid: String,
    /// Without one (tests), the field is drawn empty.
    field: Option<TextField>,
    typed: String,
    shown: bool,
    /// Why it is asked for again.
    wrong: Option<&'static str>,
}

pub struct Wifi {
    state: Option<WifiState>,
    radio: Option<bool>,
    network: NetworkInfo,
    vpns: Vec<Profile>,
    /// The VPN that is connecting or going.
    vpn_changing: Option<String>,
    /// Network currently being connected to or highlighted.
    pending_ssid: Option<String>,
    /// `pending_ssid`'s password was typed here just now: if it is wrong, it isn't kept.
    new_password: bool,
    asking: Option<Asking>,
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
        read_vpns(cx);
        // What was last shown, so a reopen keeps its layout (see `quick`).
        let last = LAST.with_borrow(Clone::clone);
        let mut wifi = Self::blank(last.state, last.radio);
        wifi.network = network::read(None);
        wifi.vpns = last.vpns;
        wifi.scroll = Scroll::new(&cx.look.theme().motion);
        wifi.jobs.push_back(false);
        wifi
    }

    fn blank(state: Option<WifiState>, radio: Option<bool>) -> Self {
        Self {
            state,
            radio,
            network: NetworkInfo { kind: Link::None, name: None, signal: None },
            vpns: Vec::new(),
            vpn_changing: None,
            pending_ssid: None,
            new_password: false,
            asking: None,
            status: None,
            filter: TypeFilter::default(),
            menu_entries: Vec::new(),
            scroll: Scroll::default(),
            jobs: VecDeque::new(),
            poll_due: Instant::now() + POLL,
        }
    }

    #[cfg(test)]
    pub fn with(state: WifiState, radio: Option<bool>, highlighted: Option<&str>) -> Self {
        let mut wifi = Self::blank(Some(state), radio);
        wifi.pending_ssid = highlighted.map(Into::into);
        wifi
    }

    /// With a cable plugged in and these VPNs (tests).
    #[cfg(test)]
    pub fn wired(mut self, name: &str, vpns: Vec<Profile>) -> Self {
        self.network = NetworkInfo { kind: Link::Ethernet, name: Some(name.into()), signal: None };
        self.vpns = vpns;
        self
    }

    /// Asking for `ssid`'s password (tests).
    #[cfg(test)]
    pub fn asking(mut self, ssid: &str, wrong: Option<&'static str>) -> Self {
        self.asking = Some(Asking { ssid: ssid.into(), field: None, typed: String::new(), shown: false, wrong });
        self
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

    fn listed(&self, id: HitId) -> Option<&Network> {
        let index = id.checked_sub(LIST)? as usize;
        self.state.as_ref()?.networks.get(index)
    }

    fn cable(&self) -> bool {
        self.network.kind == Link::Ethernet
    }

    fn connect(&mut self, ssid: String, password: Option<String>, cx: &mut Cx) -> Effect {
        self.pending_ssid = Some(ssid.clone());
        self.new_password = password.is_some();
        self.status = Some(format!("Connecting to {ssid}…"));
        cx.lanes.wifi(move |lane| match lane.connect(&ssid, password.as_deref()) {
            Ok(()) => Reply::Done,
            Err(e) => Reply::Failed(e),
        });
        Effect::Redraw
    }

    fn choose(&mut self, network: &Network, cx: &mut Cx) -> Effect {
        match join(network) {
            Join::Leave => self.open_network_menu(network),
            Join::Direct => self.connect(network.ssid.clone(), None, cx),
            Join::Password => {
                self.ask(network.ssid.clone(), None, cx);
                Effect::Redraw
            }
            Join::Settings => open("ms-settings:network-wifi"),
        }
    }

    fn ask(&mut self, ssid: String, wrong: Option<&'static str>, cx: &mut Cx) {
        let theme = cx.look.theme();
        let field = TextField::new(cx.window, Rect::default(), false, 13.0 * cx.scale, theme.color.label)
            .inspect_err(|e| log::warn!("Wi-Fi password field: {e:#}"))
            .ok();
        if let Some(field) = &field {
            field.set_password(true);
        }
        self.status = None;
        self.filter.clear();
        self.asking = Some(Asking { ssid, field, typed: String::new(), shown: false, wrong });
    }

    fn send_password(&mut self, cx: &mut Cx) -> Effect {
        let Some(asking) = self.asking.take_if(|asking| valid_password(&asking.typed)) else {
            return Effect::None;
        };
        self.connect(asking.ssid, Some(asking.typed), cx)
    }

    fn open_network_menu(&mut self, network: &Network) -> Effect {
        let join = join(network);
        let ssid = || network.ssid.clone();
        let mut entries = vec![match join {
            Join::Leave => Entry::action("Disconnect", PanelCommand::WifiDisconnect),
            Join::Direct | Join::Password => Entry::action("Connect", PanelCommand::WifiConnect(ssid())),
            Join::Settings => Entry::action("Connect in Settings", PanelCommand::WifiSettings),
        }];
        if network.known {
            entries.push(Entry::action("Forget this network", PanelCommand::WifiForget(ssid())));
        }
        if join != Join::Settings {
            let settings = glaze_ui::MenuIcon::Glyph(Icon::Settings.glyph());
            entries.push(Entry::Separator);
            entries.push(Entry::action("Wi-Fi settings", PanelCommand::WifiSettings).with_icon(settings));
        }
        self.menu_entries = entries;
        Effect::Menu
    }

    fn draw_password(&self, f: &mut Frame, column: &mut Stack, asking: &Asking) {
        let c = f.theme.color;
        let line = column.next(f.line(TextRole::Callout));
        f.text_in(line, &format!("The password of “{}”", asking.ssid), TextRole::Callout, c.secondary, Align::Start);
        let row = column.next(f.px(f.theme.metrics.control + 4.0));
        let (reveal, _) = row.take_right(f.px(36.0), 0.0);
        let inner = f.field_frame(row, "Password", asking.typed.is_empty(), true, None);
        if let Some(field) = &asking.field {
            let style = f.font(TextRole::Body);
            let (_, height) = f.text.measure("Ag", &style);
            let height = height.ceil();
            let text = Rect { right: reveal.left, ..inner }.place(
                reveal.left - inner.left,
                height,
                Align::Start,
                Align::Center,
            );
            field.set_rect(text);
            field.set_style(&style, c.label);
            f.push(Op::TextField { rect: text, field: field.clone(), revision: field.revision() });
        }
        let label = if asking.shown { "Hide the password" } else { "Show the password" };
        header_button(f, REVEAL, reveal, Icon::Eye, 26.0, label, asking.shown, true);
        match asking.wrong {
            Some(wrong) => note(f, column, wrong, c.destructive),
            None => note(f, column, "8 characters or more. This PC remembers it.", c.tertiary),
        }
        let row = column.next(f.px(f.theme.metrics.control));
        let gap = f.px(8.0);
        let width = (row.width() - gap) / 2.0;
        f.button(CANCEL, Rect { right: row.left + width, ..row }, "Cancel", None, ButtonKind::Gray, true);
        let join = Rect { left: row.right - width, ..row };
        f.button(JOIN, join, "Join", None, ButtonKind::Filled, valid_password(&asking.typed));
    }

    /// The networks, or why there are none, leaving `below` free under them.
    fn draw_networks(&self, f: &mut Frame, column: &mut Stack, below: f32) {
        let c = f.theme.color;
        let notice = |f: &mut Frame, column: &mut Stack, icon, title: &str, detail| {
            let h = f.empty(column.rest(), Some(icon), title, detail);
            column.next(h);
        };
        let state = match &self.state {
            None => return notice(f, column, Icon::Wifi(3), "Looking for networks…", None),
            Some(state) => state,
        };
        match state.error {
            Some(WifiError::Location) => {
                notice(
                    f,
                    column,
                    Icon::Location,
                    "Location access is off",
                    Some("Windows shows apps Wi-Fi networks only with location access on."),
                );
                let row = column.next(f.px(f.theme.metrics.control));
                let (w, _) = f.button_size("Location settings", false);
                let r = row.place(w, row.height(), Align::Center, Align::Center);
                f.button(LOCATION, r, "Location settings", None, ButtonKind::Gray, true);
                return;
            }
            // A PC on a cable is not missing anything.
            Some(WifiError::NoAdapter) if self.cable() => return,
            Some(WifiError::NoAdapter) => return notice(f, column, Icon::Offline, "No Wi-Fi adapter", None),
            Some(WifiError::Unavailable) => {
                return notice(f, column, Icon::Offline, "Wi-Fi isn't available right now", None);
            }
            None => {}
        }
        if state.networks.is_empty() {
            return match self.radio {
                Some(false) => notice(f, column, Icon::Offline, "Wi-Fi is off", None),
                _ => notice(f, column, Icon::Wifi(3), "Looking for networks…", None),
            };
        }
        let visible = self.visible();
        if visible.is_empty() {
            let detail = Some("Press Escape to clear the filter.");
            return notice(f, column, Icon::Search, "No matching networks", detail);
        }
        let width = column.rect.width();
        let row_h = f.px(f.theme.metrics.row);
        let inset = f.px(CARD_INSET);
        let content = visible.len() as f32 * row_h + 2.0 * inset;
        let room = (column.rest().height() - below).max(row_h + 2.0 * inset);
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
                let pending = self.pending_ssid.as_deref() == Some(network.ssid.as_str());
                let accessory = match join(network) {
                    Join::Leave => Accessory::Check,
                    Join::Settings => Accessory::Chevron,
                    Join::Direct | Join::Password => Accessory::None,
                };
                let row = ListRow {
                    id: LIST + idx as HitId,
                    lead: Lead::Badge(Icon::Wifi(bars(network.signal) as u8 - 1), network.connected),
                    title: &network.ssid,
                    subtitle: Some(security(network)),
                    accessory,
                    selected: pending && !network.connected,
                    enabled: true,
                };
                f.row(&row, rect);
            }
            content
        });
    }

    fn draw_vpns(&self, f: &mut Frame, column: &mut Stack) {
        let head = column.next(f.px(22.0));
        f.section_header(head, "VPN", None);
        let row_h = f.px(f.theme.metrics.row_single);
        list_card(f, column, self.vpns.len() as f32 * row_h, |f, inner| {
            let mut rows = Stack::column(inner, 0.0);
            for (i, vpn) in self.vpns.iter().enumerate() {
                let rect = rows.next(row_h);
                if i > 0 {
                    row_separator(f, inner, rect.top);
                }
                let changing = self.vpn_changing.as_ref() == Some(&vpn.id);
                let row = ListRow {
                    id: VPNS + i as HitId,
                    lead: Lead::Badge(Icon::Lock, vpn.connected),
                    title: &vpn.name,
                    subtitle: None,
                    accessory: match changing {
                        true if vpn.connected => Accessory::Text("Disconnecting…"),
                        true => Accessory::Text("Connecting…"),
                        false => Accessory::Switch(vpn.connected),
                    },
                    selected: false,
                    enabled: vpn.can_change && (changing || self.vpn_changing.is_none()),
                };
                f.row(&row, rect);
            }
        });
    }
}

fn read_vpns(cx: &mut Cx) {
    cx.lanes.devices(|| {
        Reply::Vpn(vpn::read().inspect_err(|e| log::warn!("VPN connections: {e:#}")).unwrap_or_default())
    });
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
        _ if network.known => "Saved",
        Security::Open => "Open",
        Security::Wpa3 => "Needs a password (WPA3)",
        Security::Wpa | Security::Wpa2 => "Needs a password",
        Security::Enterprise => "Enterprise",
        Security::Other => "Secured",
    }
}

impl Panel for Wifi {
    fn width(&self) -> f32 {
        PAGE
    }

    fn view(&self, kit: &mut Kit) {
        let back = kit.back;
        kit.frame(|f, area| {
            let c = f.theme.color;
            let gap = f.px(8.0);
            let mut column = Stack::column(area, gap);
            let settings = (SETTINGS, Icon::Settings, "Network settings", false);
            let scan = (SCAN, Icon::Refresh, "Scan again", false);
            let radio = self.radio.filter(|_| self.asking.is_none());
            let buttons = if radio == Some(true) { vec![scan, settings] } else { vec![settings] };
            let title = if self.radio.is_none() && self.cable() { "Network" } else { "Wi-Fi" };
            let rest = header(f, &mut column, title, back, &buttons);
            if let Some(on) = radio {
                let mid = rest.top + rest.height() / 2.0;
                f.switch(RADIO, rest.right - f.px(4.0), mid, on, "Wi-Fi", !self.jobs.contains(&true));
            }
            if let Some(asking) = &self.asking {
                self.draw_password(f, &mut column, asking);
                return area.top + column.used();
            }
            self.filter.view(f, &mut column, CLEAR_FILTER);
            if self.cable() {
                let row_h = f.px(f.theme.metrics.row);
                list_card(f, &mut column, row_h, |f, inner| {
                    let row = ListRow {
                        id: glaze_ui::kit::NONE,
                        lead: Lead::Badge(Icon::Ethernet, true),
                        title: self.network.name.as_deref().unwrap_or("Ethernet"),
                        subtitle: Some("Connected by cable"),
                        accessory: Accessory::Check,
                        selected: false,
                        enabled: true,
                    };
                    f.row(&row, inner);
                });
            }
            // The networks take what the rest leaves.
            let vpns = self.vpns.len() as f32;
            let mut below = self.status.as_ref().map_or(0.0, |status| note_height(f, &column, status, gap));
            if vpns > 0.0 {
                below += f.px(22.0) + vpns * f.px(f.theme.metrics.row_single) + 2.0 * f.px(CARD_INSET) + 2.0 * gap;
            }
            self.draw_networks(f, &mut column, below);
            if let Some(status) = &self.status {
                note(f, &mut column, status, c.secondary);
            }
            if vpns > 0.0 {
                self.draw_vpns(f, &mut column);
            }
            area.top + column.used()
        });
    }

    fn activate(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        match id {
            CLEAR_FILTER => {
                self.filter.clear();
                self.scroll.reset();
                Effect::Redraw
            }
            RADIO => {
                let Some(on) = self.radio.filter(|_| !self.jobs.contains(&true)) else {
                    return Effect::None;
                };
                self.jobs.push_back(true);
                self.status = None;
                super::quick::change_radio(cx, RadioKind::Wifi, !on);
                Effect::Redraw
            }
            SCAN => {
                self.status = Some(SCANNING.into());
                cx.lanes.wifi(|lane| {
                    lane.scan();
                    Reply::Wifi(lane.read())
                });
                Effect::Redraw
            }
            SETTINGS => open("ms-settings:network-status"),
            LOCATION => open("ms-settings:privacy-location"),
            JOIN => self.send_password(cx),
            CANCEL => {
                self.asking = None;
                Effect::Redraw
            }
            REVEAL => {
                if let Some(asking) = &mut self.asking {
                    asking.shown = !asking.shown;
                    if let Some(field) = &asking.field {
                        field.set_password(!asking.shown);
                    }
                }
                Effect::Redraw
            }
            id if (VPNS..LIST).contains(&id) => {
                let vpn = self.vpns.get((id - VPNS) as usize).filter(|_| self.vpn_changing.is_none()).cloned();
                let Some(vpn) = vpn else { return Effect::None };
                self.vpn_changing = Some(vpn.id.clone());
                self.status = None;
                cx.lanes.devices(move || match vpn::change(&vpn, !vpn.connected, Default::default()) {
                    Ok(()) => Reply::Done,
                    Err(e) => Reply::Failed(e.to_string()),
                });
                Effect::Redraw
            }
            id => {
                let Some(network) = self.listed(id).cloned() else {
                    return Effect::None;
                };
                self.choose(&network, cx)
            }
        }
    }

    fn context(&mut self, id: HitId, _: &mut Cx) -> Effect {
        let Some(network) = self.listed(id).cloned() else {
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
                let network = self.state.iter().flat_map(|s| &s.networks).find(|n| n.ssid == ssid).cloned();
                network.map_or(Effect::None, |network| self.choose(&network, cx))
            }
            PanelCommand::WifiDisconnect => {
                self.status = Some("Disconnecting…".into());
                cx.lanes.wifi(|lane| match lane.disconnect() {
                    Ok(()) => Reply::Done,
                    Err(e) => Reply::Failed(e),
                });
                Effect::Redraw
            }
            PanelCommand::WifiForget(ssid) => {
                cx.lanes.wifi(move |lane| match lane.forget(&ssid) {
                    Ok(()) => Reply::Done,
                    Err(e) => Reply::Failed(e),
                });
                Effect::Redraw
            }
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
        if self.asking.is_some() {
            return (key == VK_ESCAPE.0).then(|| {
                self.asking = None;
                Effect::Redraw
            });
        }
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

    fn field(&self) -> Option<&TextField> {
        self.asking.as_ref()?.field.as_ref()
    }

    fn text_changed(&mut self, _: &mut Cx) -> Effect {
        let Some(asking) = &mut self.asking else { return Effect::None };
        let text = asking.field.as_ref().and_then(|field| field.text().ok()).unwrap_or_default();
        let text = text.trim_end_matches(['\r', '\n']);
        if text == asking.typed {
            return Effect::None;
        }
        text.clone_into(&mut asking.typed);
        Effect::Redraw
    }

    fn submit(&mut self, cx: &mut Cx) -> Effect {
        self.send_password(cx)
    }

    fn reply(&mut self, reply: &Reply, cx: &mut Cx) -> bool {
        match reply {
            Reply::Wifi(state) => {
                let changed = self.state.as_ref() != Some(state) || self.status.is_some();
                self.state = Some(state.clone());
                if self.status.as_deref() == Some(SCANNING) {
                    self.status = None;
                }
                let Some(ssid) = self.pending_ssid.clone() else { return changed };
                if state.networks.iter().any(|n| n.ssid == ssid && n.connected) {
                    self.pending_ssid = None;
                    self.status = None;
                } else if state.failed.as_ref() == Some(&ssid) {
                    self.pending_ssid = None;
                    if std::mem::take(&mut self.new_password) {
                        // Windows kept the password with the network: the next try would use it.
                        let wrong = ssid.clone();
                        cx.lanes.wifi(move |lane| {
                            let _ = lane.forget(&wrong);
                            Reply::Wifi(lane.read())
                        });
                        self.ask(ssid, Some("That didn't work. Check the password and try again."), cx);
                    } else {
                        self.status = Some(format!("{ssid} didn't let this PC in."));
                    }
                    return true;
                }
                changed
            }
            Reply::Vpn(vpns) => {
                let changed = self.vpns != *vpns || self.vpn_changing.is_some();
                self.vpns.clone_from(vpns);
                self.vpn_changing = None;
                changed
            }
            Reply::QuickControl(live, error) => {
                let changed = self.jobs.pop_front().unwrap_or(false);
                let radio = live.radio(RadioKind::Wifi);
                let before = std::mem::replace(&mut self.radio, radio);
                if radio != before {
                    cx.lanes.wifi(|lane| {
                        lane.scan();
                        Reply::Wifi(lane.read())
                    });
                }
                if error.is_some() {
                    self.status.clone_from(error);
                }
                changed || radio != before || error.is_some()
            }
            // The network's own news say when it is connected; only then the status goes.
            Reply::Done => {
                if self.vpn_changing.is_some() {
                    read_vpns(cx);
                }
                cx.lanes.wifi(|lane| Reply::Wifi(lane.read()));
                if self.pending_ssid.is_none() {
                    self.status = None;
                }
                true
            }
            Reply::Failed(e) => {
                self.pending_ssid = None;
                self.status = Some(e.clone());
                if self.vpn_changing.is_some() {
                    read_vpns(cx);
                }
                true
            }
            _ => false,
        }
    }

    fn changed(&mut self, msg: &Msg, cx: &mut Cx) -> bool {
        match msg {
            Msg::Flyout(Done::Changed(Watched::Wifi)) => {
                cx.lanes.wifi(|lane| Reply::Wifi(lane.read()));
                false
            }
            Msg::Network => {
                let before = std::mem::replace(&mut self.network, network::read(None));
                before != self.network
            }
            _ => false,
        }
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
