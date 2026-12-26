//! The notification center: Windows' toasts from the shared integration lease,
//! grouped by app with the newest group first. A group of several is a
//! stack (its newest card, a count badge, and the cards under it peeking out) until clicked open.
//! Each card dismisses with its × or swipe, a group with its own clear button, everything with
//! "Clear all", and noisy apps can be muted per-app (persisted locally). The bell switches
//! do not disturb (`toggles::dnd`) and shows what Windows reads back. The month sits under the
//! list, as Windows 11 puts it (the clock opens this center).
//!
//! Drawn with the kit (`glaze_ui::kit`, docs/ui.md "Porting a surface"): the header and the
//! month never move; only the list scrolls, inside a viewport whose height depends on the
//! cards, never on where the list is scrolled to. Touchpads scroll it pixel by pixel, a wheel
//! notch glides, and the overlay scrollbar lives inside the viewport and fades when idle.
//!
//! The list is read when it opens and every few seconds while open; nothing runs while closed
//! (the bar's badge has its own slower count).

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use glaze_bars::flyouts::index::epoch_ms;
use glaze_bars::flyouts::notifications::{Notification, NotificationList};
use glaze_bars::flyouts::toast::{self, Offer};
use glaze_bars::flyouts::toggles;
use glaze_bars::system;
use glaze_integrations::{Action, Availability, Data, Lease, Provider};
use glaze_ui::icons::Icon;
use glaze_ui::interact::Interaction;
use glaze_ui::kit::{ButtonKind, Frame};
use glaze_ui::layout::{Align, Stack};
use glaze_ui::{Entry, HitId, Image, Op, Rect, Role, Scroll, TextRole};

use super::calendar::Calendar;
use super::kit::{Kit, header_button};
use super::{Cx, Effect, LIST, Panel, PanelCommand, Reply};

const CLEAR_ALL: HitId = 10;
const DND: HitId = 11;
const SETTINGS: HitId = 12;
const REFRESH: HitId = 13;
const GRANT: HitId = 14;
const STUDIO: HitId = 15;
const MUTED_MENU: HitId = 16;
/// A group's clear button: `GROUP + index`.
const GROUP: HitId = 500;
/// A group's mute button: `GROUP_MUTE + index`.
const GROUP_MUTE: HitId = 1_100;
/// The room between the month and the edges of its card, design px.
const MONTH_PAD: f32 = 10.0;
/// A card: `CARD + 3 * index` (the card), `+ 1` (dismiss ×), `+ 2` (more / mute menu).
const CARD: HitId = LIST + 2_000;
const TOGGLE_GROUP: HitId = 20_000;

/// How often the open center reads the list again.
const POLL: Duration = Duration::from_secs(4);

thread_local! {
    /// Do not disturb as last read, so a reopen's bell shows it on its first frame.
    static LAST_DND: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Toasts of one app, newest first.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub key: String,
    pub app: String,
    pub icon: Option<String>,
    pub items: Vec<Notification>,
}

/// What an app's notifications are grouped and muted by.
pub fn app_key(note: &Notification) -> String {
    match (&note.aumid, &note.package_family_name) {
        (Some(aumid), _) => format!("app:{aumid}"),
        (None, Some(pfn)) => format!("package:{pfn}:{}", note.app),
        (None, None) => format!("name:{}", note.app),
    }
}

/// Toasts grouped by app identity, the apps in the order of their newest toast.
pub fn by_app(list: &[Notification]) -> Vec<Group> {
    let mut sorted = list.to_vec();
    sorted.sort_by_key(|n| std::cmp::Reverse(n.at));
    let mut groups: Vec<Group> = Vec::new();
    for item in sorted {
        let key = app_key(&item);
        match groups.iter_mut().find(|g| g.key == key) {
            Some(group) => {
                if group.icon.is_none() {
                    group.icon.clone_from(&item.icon);
                }
                group.items.push(item);
            }
            None => groups.push(Group {
                key,
                app: item.app.clone(),
                icon: item.icon.clone(),
                items: vec![item],
            }),
        }
    }
    groups
}

/// "now", "5 min", "2 h", "Yesterday", or the date: how long ago `at` (ms since the epoch) was.
pub fn ago(at: u64, now: u64) -> String {
    let minutes = now.saturating_sub(at) / 60_000;
    match minutes {
        0 => "now".into(),
        1..=59 => format!("{minutes} min"),
        60..=1439 => format!("{} h", minutes / 60),
        1440..=2879 => "Yesterday".into(),
        _ => format!("{} days", minutes / 1440),
    }
}

pub struct Center {
    list: Option<NotificationList>,
    groups: Vec<Group>,
    /// Groups opened from their stack.
    open: BTreeSet<String>,
    /// Do not disturb, as Windows reports it (`toggles::dnd`).
    dnd: Option<bool>,
    icons: Vec<Option<Arc<Image>>>,
    calendar: Calendar,
    /// The current time for "ago" labels (refreshed with each read).
    now: u64,
    /// The list's scroll position (only the list scrolls).
    scroll: Scroll,
    /// When the next read of the list is due (ticks also come for the scroll's motion).
    poll_at: Instant,
    lease: Option<Lease>,
    revision: u64,
    generation: u64,
    logos: HashMap<String, Option<String>>,
    /// Those whose offers were asked for.
    asked: BTreeSet<u32>,
    /// What each can do, once Windows said so.
    offers: HashMap<u32, Offer>,
    error: Option<String>,
    availability: Availability,
    /// App keys muted by the user (persisted in `%LOCALAPPDATA%\glaze\muted-notifications.json`).
    muted_apps: BTreeSet<String>,
    /// Anchored secondary-action menu entries (`Effect::Menu`).
    menu_entries: Vec<Entry<PanelCommand>>,
}

/// Loads the persisted per-app notification mute list, by [`app_key`] (additive local file).
pub(super) fn load_muted_apps() -> BTreeSet<String> {
    if cfg!(test) {
        return BTreeSet::new();
    }
    glaze_bars::files::local("muted-notifications.json")
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<BTreeSet<String>>(&s).ok())
        .unwrap_or_default()
}

/// Persists the per-app notification mute list atomically.
fn save_muted_apps(muted: &BTreeSet<String>) {
    if cfg!(test) {
        return;
    }
    if let Ok(path) = glaze_bars::files::local("muted-notifications.json")
        && let Ok(json) = serde_json::to_string_pretty(muted)
    {
        let _ = glaze_bars::files::write_atomic(&path, json.as_bytes());
    }
}

impl Center {
    pub fn new(cx: &mut Cx) -> Self {
        cx.lanes.quick(|_| Reply::Dnd(toggles::dnd::read(), None));
        let lease = crate::integrations::acquire(Provider::Notifications);
        let error = lease.as_ref().err().map(ToString::to_string);
        let mut center = Self {
            list: None,
            groups: Vec::new(),
            open: BTreeSet::new(),
            dnd: LAST_DND.get(),
            icons: Vec::new(),
            calendar: Calendar::new(cx),
            now: epoch_ms(),
            scroll: Scroll::new(&cx.look.theme().motion),
            poll_at: Instant::now(),
            lease: lease.ok(),
            revision: u64::MAX,
            generation: crate::integrations::generation(),
            logos: HashMap::new(),
            asked: BTreeSet::new(),
            offers: HashMap::new(),
            error,
            availability: Availability::Connecting,
            muted_apps: load_muted_apps(),
            menu_entries: Vec::new(),
        };
        // The shared lease already holds the list (the bar's badge reads it): the first frame
        // shows it, instead of "Loading…" and a resize a frame later.
        center.refresh(cx);
        center
    }

    #[cfg(test)]
    pub fn with(list: NotificationList, calendar: Calendar, now: u64) -> Self {
        let groups = by_app(&list.notifications);
        Self {
            icons: vec![None; groups.len()],
            groups,
            list: Some(list),
            open: BTreeSet::new(),
            dnd: Some(false),
            calendar,
            now,
            scroll: Scroll::default(),
            poll_at: Instant::now(),
            lease: None,
            revision: 0,
            generation: crate::integrations::generation(),
            logos: HashMap::new(),
            asked: BTreeSet::new(),
            offers: HashMap::new(),
            error: None,
            availability: Availability::Live,
            muted_apps: BTreeSet::new(),
            menu_entries: Vec::new(),
        }
    }

    #[cfg(test)]
    pub fn fixture(data: Data) -> Self {
        let list = match data {
            Data::Notifications(state) => NotificationList {
                notifications: state.cards.into_iter().map(card).collect(),
                error: None,
            },
            _ => unreachable!("notification center fixture requires notifications"),
        };
        Self::with(
            list,
            Calendar::at(
                windows::Win32::Foundation::SYSTEMTIME {
                    wYear: 2026,
                    wMonth: 11,
                    wDay: 5,
                    wDayOfWeek: 4,
                    wHour: 9,
                    wMinute: 41,
                    ..Default::default()
                },
                Some(0),
            ),
            1_793_869_260_000,
        )
    }

    fn accept(&mut self, list: NotificationList, cx: &mut Cx) -> bool {
        let now = epoch_ms();
        let ages_changed = self.list.as_ref().is_some_and(|old| {
            old.notifications
                .iter()
                .any(|n| ago(n.at, now) != ago(n.at, self.now))
        });
        self.now = now;
        if self.list.as_ref() == Some(&list) {
            return ages_changed;
        }
        self.groups = by_app(&list.notifications);
        self.icons = self
            .groups
            .iter()
            .map(|g| cx.image(g.icon.as_deref()))
            .collect();
        self.list = Some(list);
        true
    }

    /// The visible (unmuted) cards shown, in order: (group, item) indices.
    fn cards(&self) -> Vec<(usize, usize)> {
        self.groups
            .iter()
            .enumerate()
            .filter(|(_, g)| !self.muted_apps.contains(&g.key))
            .flat_map(|(g, group)| {
                let shown = if self.open.contains(&group.key) {
                    group.items.len()
                } else {
                    1
                };
                (0..shown).map(move |i| (g, i))
            })
            .collect()
    }

    /// The menu of a card: what its app offers with it, then muting the app.
    fn options(&self, g: usize, i: usize) -> Vec<Entry<PanelCommand>> {
        let group = &self.groups[g];
        let note = &group.items[i];
        let mut entries = Vec::new();
        if let Some(offer) = self.offers.get(&note.id) {
            if offer.sends().is_some() {
                let note = Notification { offer: Some(offer.clone()), ..note.clone() };
                entries.push(Entry::action("Reply", PanelCommand::AnswerNotification(note.into())));
            }
            let others = offer.buttons.iter().enumerate().filter(|(_, button)| !button.sends);
            entries.extend(others.map(|(at, button)| Entry::action(&button.label, PanelCommand::PressNotification(note.id, at))));
            if !entries.is_empty() {
                entries.push(Entry::Separator);
            }
        }
        let mute = PanelCommand::MuteNotificationApp(group.key.clone());
        entries.push(Entry::action(&format!("Mute {}", group.app), mute));
        entries
    }

    /// Passes a click on to the app of the notification, on one of its buttons or on itself.
    fn press(&mut self, id: u32, button: Option<usize>) -> Effect {
        let note = self.groups.iter().flat_map(|group| &group.items).find(|note| note.id == id);
        let Some(app) = note.and_then(|note| note.aumid.clone()) else { return Effect::None };
        toast::press(app, id, self.offers.remove(&id), button, String::new());
        Effect::Close
    }

    /// Count of retained notifications currently hidden by per-app mute.
    fn muted_count(&self) -> usize {
        self.groups
            .iter()
            .filter(|g| self.muted_apps.contains(&g.key))
            .map(|g| g.items.len())
            .sum()
    }

    fn dismiss(&mut self, ids: Vec<u32>, cx: &mut Cx) {
        let Some(lease) = &self.lease else { return };
        if let Err(e) = lease.action(Action::Dismiss(ids.clone())) {
            self.error = Some(e.to_string());
            return;
        }
        if let Some(list) = &mut self.list {
            list.notifications.retain(|n| !ids.contains(&n.id));
            let list = list.clone();
            // Keep images aligned when removing the first app group.
            self.list = None;
            self.accept(list, cx);
        }
    }
}

pub(super) fn card(card: glaze_integrations::notifications::Card) -> Notification {
    Notification {
        id: card.id,
        app: card.app,
        aumid: Some(card.app_id),
        package_family_name: None,
        icon: None,
        title: card.title,
        body: card.body,
        at: glaze_bars::flyouts::notifications::epoch_ms(card.at),
        offer: None,
    }
}

impl Panel for Center {
    fn width(&self) -> f32 {
        380.0
    }

    fn view(&self, kit: &mut Kit) {
        let theme = kit.theme.clone();
        let input = Interaction {
            hover: kit.hover,
            pressed: kit.pressed,
            focus: kit.focus,
            focus_visible: kit.focus.is_some(),
        };
        let (left, right, top) = (kit.left, kit.right, kit.y);
        // The month takes a fixed band at the bottom; the list gets what is left.
        let list_bottom = kit.limit - kit.px(self.calendar.band_height()) - 2.0 * kit.px(MONTH_PAD);
        let mut f = Frame::new(kit.text, &theme, kit.s, &input);
        let c = theme.color;
        let mut column = Stack::column(
            Rect::new(left, top, right - left, (list_bottom - top).max(0.0)),
            f.px(8.0),
        );

        // The header: the title, optional "Clear all", refresh, and DND state toggle.
        let head = column.next(f.px(super::kit::HEADER_HEIGHT));
        let cards = self.cards();
        let has_visible = !cards.is_empty();
        let mut title = head;
        let dnd_on = self.dnd == Some(true);
        let (dnd_btn, rest) = title.take_right(f.px(30.0), f.px(4.0));
        header_button(
            &mut f,
            DND,
            dnd_btn,
            if dnd_on { Icon::BellOff } else { Icon::Bell },
            28.0,
            if dnd_on {
                "Do not disturb (on)"
            } else {
                "Do not disturb"
            },
            dnd_on,
            self.dnd.is_some(),
        );
        title = rest;
        let (ref_btn, rest) = title.take_right(f.px(30.0), f.px(4.0));
        header_button(
            &mut f,
            REFRESH,
            ref_btn,
            Icon::Refresh,
            28.0,
            "Refresh notifications",
            false,
            true,
        );
        title = rest;
        if has_visible {
            let (w, _) = f.button_size("Clear all", false);
            let (clear_btn, rest) = title.take_right(w, f.px(4.0));
            let clear_btn = clear_btn.place(w, f.px(26.0), Align::End, Align::Center);
            f.button(CLEAR_ALL, clear_btn, "Clear all", None, ButtonKind::Plain, true);
            title = rest;
        }
        f.text_in(title, "Notifications", TextRole::Title2, c.label, Align::Start);
        if !self.muted_apps.is_empty() {
            let hidden = self.muted_count();
            let label = if hidden > 0 {
                format!("{} muted ({hidden} hidden)", self.muted_apps.len())
            } else {
                format!("{} muted", self.muted_apps.len())
            };
            let row = column.next(f.px(24.0));
            f.section_header(row, &label, Some((MUTED_MENU, "Manage…")));
        }

        // A notice in place of the list (access, errors, loading, empty).
        let notice = |f: &mut Frame, column: &mut Stack, title: &str, detail: Option<&str>| {
            let rect = column.rest();
            let h = f.empty(rect, Some(Icon::Bell), title, detail);
            column.next(h);
        };
        let buttons = |f: &mut Frame, column: &mut Stack, buttons: &[(HitId, &str)]| {
            let row = column.next(f.px(theme.metrics.control));
            let mut x = row.right;
            for (id, label) in buttons.iter().rev() {
                let (w, h) = f.button_size(label, false);
                let r = Rect::new(x - w, row.top, w, h);
                f.button(*id, r, label, None, ButtonKind::Gray, true);
                x = r.left - f.px(8.0);
            }
        };
        if self.lease.is_none() && self.error.is_some() {
            notice(
                &mut f,
                &mut column,
                "Notifications are off",
                Some("Enable Windows notifications in Studio to show retained toasts here."),
            );
            buttons(&mut f, &mut column, &[(STUDIO, "Open Studio")]);
        } else if let Some(error) = &self.error {
            notice(&mut f, &mut column, "Notifications can't be read", Some(error));
            buttons(
                &mut f,
                &mut column,
                &[
                    (GRANT, "Grant access"),
                    (SETTINGS, "Notification settings"),
                ],
            );
        } else if let Availability::Stale(error) | Availability::Unavailable(error) =
            &self.availability
        {
            notice(&mut f, &mut column, "Notifications can't be read", Some(error));
            buttons(
                &mut f,
                &mut column,
                &[
                    (GRANT, "Grant access"),
                    (SETTINGS, "Notification settings"),
                ],
            );
        }
        match &self.list {
            None if self.error.is_none() && self.availability == Availability::Connecting => {
                notice(&mut f, &mut column, "Loading notifications…", None)
            }
            None => {}
            Some(NotificationList { error: Some(_), .. }) => {
                notice(
                    &mut f,
                    &mut column,
                    "Notifications can't be read",
                    Some("Turn on notification access in Settings."),
                );
                buttons(&mut f, &mut column, &[(SETTINGS, "Notification settings")]);
            }
            Some(_) if !has_visible => {
                let detail = if self.muted_count() > 0 {
                    Some("Muted apps are hidden above.")
                } else {
                    None
                };
                notice(&mut f, &mut column, "No new notifications", detail);
            }
            Some(_) => {
                // The viewport's height follows the cards (up to the room there is), never the
                // scroll position: scrolling never resizes the flyout.
                let width = column.rect.width();
                let mut content = 0.0;
                // Measured once: each wrap is a fresh DirectWrite layout.
                let mut heights = Vec::with_capacity(cards.len());
                let mut shown_group = None;
                for &(g, i) in &cards {
                    if shown_group != Some(g) {
                        shown_group = Some(g);
                        if self.open.contains(&self.groups[g].key) && self.groups[g].items.len() > 1 {
                            content += f.px(28.0) + f.px(4.0);
                        }
                    }
                    let h = self.card_height(&mut f, g, i, width);
                    heights.push(h);
                    content += h + f.px(8.0);
                }
                content = (content - f.px(8.0)).max(0.0);
                let room = column.rest().height();
                let viewport = column.next(content.min(room));
                f.scroll(viewport, &self.scroll, Instant::now(), |f, at| {
                    self.list(f, &cards, &heights, Rect::new(at.x, at.y, width, content))
                });
            }
        }
        // The month, in its fixed band.
        let line = (top + column.used()).round() + f.px(8.0);
        let pad = f.px(MONTH_PAD);
        let month = Rect::new(left + pad, line + pad, right - left - 2.0 * pad, f.px(self.calendar.band_height()));
        // On a card, whose height the month decides.
        let under = f.list.ops.len();
        kit.y = self.calendar.month(&mut f, month, true).round() + pad;
        f.card(Rect::new(left, line, right - left, kit.y - line));
        f.list.ops[under..].rotate_right(1);
        let mut list = f.list;
        kit.list.ops.append(&mut list.ops);
        kit.list.hits.append(&mut list.hits);
    }

    fn activate(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        if self.calendar.page(id) {
            return Effect::Redraw;
        }
        match id {
            STUDIO => {
                crate::apps::open_studio();
                Effect::Close
            }
            REFRESH => {
                if let Some(lease) = &self.lease {
                    if matches!(self.availability, Availability::Live | Availability::Cached) {
                        self.error = lease
                            .action(Action::RefreshNotifications)
                            .err()
                            .map(|e| e.to_string());
                    } else {
                        lease.retry();
                    }
                } else {
                    let lease = crate::integrations::acquire(Provider::Notifications);
                    self.error = lease.as_ref().err().map(ToString::to_string);
                    self.lease = lease.ok();
                }
                Effect::Redraw
            }
            GRANT => {
                // WinRT requires the permission request itself on this UI thread and explicit click.
                match glaze_integrations::notifications::request_access() {
                    Ok(operation) => cx.lanes.apps(move |_| Reply::NotificationAccess(
                        operation.join().map_err(|e| e.to_string()).and_then(|status| {
                            if status == windows::UI::Notifications::Management::UserNotificationListenerAccessStatus::Allowed {
                                Ok(())
                            } else { Err("Windows notification access was not granted".into()) }
                        })
                    )),
                    Err(e) => self.error = Some(e.to_string()),
                }
                Effect::Redraw
            }
            id if id >= TOGGLE_GROUP => {
                if let Some(group) = self.groups.get((id - TOGGLE_GROUP) as usize)
                    && !self.open.remove(&group.key)
                {
                    self.open.insert(group.key.clone());
                }
                Effect::Redraw
            }
            DND => {
                // Switched for real, then read back (`toggles::dnd`); unknown state: no guess.
                let Some(on) = self.dnd else {
                    return Effect::None;
                };
                cx.lanes.quick(move |_| {
                    let error = toggles::dnd::set(!on).err();
                    Reply::Dnd(toggles::dnd::read(), error)
                });
                Effect::None
            }
            SETTINGS => {
                system::open("ms-settings:notifications".into());
                Effect::Close
            }
            CLEAR_ALL => {
                let ids = self
                    .groups
                    .iter()
                    .filter(|g| !self.muted_apps.contains(&g.key))
                    .flat_map(|g| g.items.iter().map(|n| n.id))
                    .collect();
                self.dismiss(ids, cx);
                Effect::Redraw
            }
            MUTED_MENU => {
                self.menu_entries = self
                    .muted_apps
                    .iter()
                    .map(|key| {
                        let name = self
                            .groups
                            .iter()
                            .find(|g| &g.key == key)
                            .map(|g| g.app.as_str())
                            .unwrap_or_else(|| {
                                key.rsplit(':').next().unwrap_or(key.as_str())
                            });
                        Entry::action(
                            &format!("Unmute {name}"),
                            PanelCommand::UnmuteNotificationApp(key.clone()),
                        )
                    })
                    .collect();
                if self.menu_entries.is_empty() {
                    Effect::None
                } else {
                    Effect::Menu
                }
            }
            id if (GROUP_MUTE..CARD).contains(&id) => {
                let Some(group) = self.groups.get((id - GROUP_MUTE) as usize) else {
                    return Effect::None;
                };
                self.muted_apps.insert(group.key.clone());
                save_muted_apps(&self.muted_apps);
                Effect::Redraw
            }
            id if (GROUP..GROUP_MUTE).contains(&id) => {
                let Some(group) = self.groups.get((id - GROUP) as usize) else {
                    return Effect::None;
                };
                let ids = group.items.iter().map(|n| n.id).collect();
                self.dismiss(ids, cx);
                Effect::Redraw
            }
            id if id >= CARD => {
                let cards = self.cards();
                let offset = id - CARD;
                let Some(&(g, i)) = cards.get((offset / 3) as usize) else {
                    return Effect::None;
                };
                let group = &self.groups[g];
                match offset % 3 {
                    1 => {
                        let dismissed = vec![group.items[i].id];
                        self.dismiss(dismissed, cx);
                        return Effect::Redraw;
                    }
                    2 => {
                        self.menu_entries = self.options(g, i);
                        return Effect::Menu;
                    }
                    _ => {}
                }
                if group.items.len() > 1 && !self.open.contains(&group.key) {
                    self.open.insert(group.key.clone());
                    return Effect::Redraw;
                }
                self.press(group.items[i].id, None)
            }
            _ => Effect::None,
        }
    }

    fn scrolls(&mut self) -> Option<&mut Scroll> {
        Some(&mut self.scroll)
    }

    fn wheel(&mut self, id: Option<HitId>, delta: i16, cx: &mut Cx) -> Effect {
        // The month pages on its own; everywhere else the wheel scrolls the list.
        if id.is_some_and(|id| (100..140).contains(&id)) {
            self.calendar.wheel_page(delta);
            return Effect::Redraw;
        }
        if self.scroll.wheel(delta, cx.scale, Instant::now()) {
            Effect::Redraw
        } else {
            Effect::None
        }
    }

    fn context(&mut self, id: HitId, _: &mut Cx) -> Effect {
        let Some(offset) = id.checked_sub(CARD) else {
            return Effect::None;
        };
        let cards = self.cards();
        let Some(&(g, i)) = cards.get((offset / 3) as usize) else {
            return Effect::None;
        };
        self.menu_entries = self.options(g, i);
        Effect::Menu
    }

    fn menu(&mut self) -> Vec<Entry<PanelCommand>> {
        std::mem::take(&mut self.menu_entries)
    }

    fn command(&mut self, command: PanelCommand, _: &mut Cx) -> Effect {
        match command {
            PanelCommand::MuteNotificationApp(key) => {
                self.muted_apps.insert(key);
                save_muted_apps(&self.muted_apps);
                Effect::Redraw
            }
            PanelCommand::PressNotification(id, button) => self.press(id, Some(button)),
            PanelCommand::UnmuteNotificationApp(key) => {
                self.muted_apps.remove(&key);
                save_muted_apps(&self.muted_apps);
                Effect::Redraw
            }
            _ => Effect::None,
        }
    }

    fn swipe(&mut self, id: HitId, _: f32, cx: &mut Cx) -> Effect {
        if let Some(index) = id.checked_sub(CARD)
            && let Some(&(g, i)) = self.cards().get((index / 3) as usize)
        {
            self.dismiss(vec![self.groups[g].items[i].id], cx);
            return Effect::Redraw;
        }
        Effect::None
    }

    fn key(&mut self, key: u16, _: &mut Cx) -> Option<Effect> {
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_NEXT, VK_PRIOR};
        if key == VK_NEXT.0 || key == VK_PRIOR.0 {
            self.scroll.page(key == VK_NEXT.0, Instant::now());
            return Some(Effect::Redraw);
        }
        None
    }

    fn reply(&mut self, reply: &Reply, cx: &mut Cx) -> bool {
        match reply {
            Reply::NotificationIcons(icons) => {
                for (id, path) in icons {
                    self.logos.insert(id.clone(), path.clone());
                }
                if let Some(mut list) = self.list.clone() {
                    for n in &mut list.notifications {
                        n.icon = n
                            .aumid
                            .as_ref()
                            .and_then(|id| self.logos.get(id))
                            .cloned()
                            .flatten();
                    }
                    return self.accept(list, cx);
                }
                false
            }
            Reply::NotificationOffers(offers) => {
                self.offers.extend(offers.iter().cloned());
                false
            }
            Reply::NotificationAccess(result) => {
                self.error = result.as_ref().err().cloned();
                if result.is_ok()
                    && let Some(lease) = &self.lease
                {
                    lease.retry();
                }
                true
            }
            // A refused change is logged by `toggles`; the bell shows what Windows reads back.
            Reply::Dnd(dnd, _) => {
                let changed = self.dnd != *dnd;
                self.dnd = *dnd;
                LAST_DND.set(*dnd);
                changed
            }
            _ => false,
        }
    }

    fn refresh(&mut self, cx: &mut Cx) -> bool {
        let calendar_changed = self.calendar.refresh_calendar(cx.look.first_day);
        let generation = crate::integrations::generation();
        if generation != self.generation {
            self.generation = generation;
            let lease = crate::integrations::acquire(Provider::Notifications);
            self.error = lease.as_ref().err().map(ToString::to_string);
            self.lease = lease.ok();
            self.revision = u64::MAX;
            self.list = None;
            self.groups.clear();
            self.icons.clear();
            if self.lease.is_none() {
                return true;
            }
        }
        let Some(state) = self.lease.as_ref().map(Lease::snapshot) else {
            return calendar_changed;
        };
        if state.revision == self.revision {
            return calendar_changed;
        }
        self.revision = state.revision;
        self.availability = state.availability;
        self.error = state.action_error;
        if let Some(Data::Notifications(state)) = state.data {
            let mut pending = BTreeSet::new();
            let notifications: Vec<Notification> = state
                .cards
                .into_iter()
                .map(|c| {
                    let mut n = card(c);
                    if let Some(id) = &n.aumid {
                        if let Some(path) = self.logos.get(id) {
                            n.icon = path.clone();
                        } else {
                            pending.insert(id.clone());
                        }
                    }
                    n
                })
                .collect();
            let shown: BTreeSet<u32> = notifications.iter().map(|n| n.id).collect();
            let new: Vec<u32> = shown.difference(&self.asked).copied().collect();
            self.asked = shown;
            if !new.is_empty() {
                let offer = |id| toast::offer(id).map(|offer| (id, offer));
                cx.lanes.apps(move |_| Reply::NotificationOffers(new.into_iter().filter_map(offer).collect()));
            }
            if !pending.is_empty() {
                let ids: Vec<_> = pending.into_iter().collect();
                for id in &ids {
                    self.logos.insert(id.clone(), None);
                }
                cx.lanes.notification_icons(ids);
            }
            self.accept(
                NotificationList {
                    notifications,
                    error: None,
                },
                cx,
            );
        }
        true
    }

    fn tick(&mut self, now: Instant, cx: &mut Cx) -> (bool, Option<Instant>) {
        // The scroll's glide and the scrollbar's fade tick at frame rate; the list's read and
        // the minute only when due.
        let (scrolled, scroll_next) = self.scroll.tick(now);
        let (minute, next_minute) = self.calendar.follow_clock(now);
        let mut ages = false;
        if now >= self.poll_at {
            self.poll_at = now + POLL;
            if matches!(self.availability, Availability::Live | Availability::Cached)
                && let Some(lease) = &self.lease
            {
                let _ = lease.action(Action::RefreshNotifications);
            }
            ages = self.list.clone().is_some_and(|list| self.accept(list, cx));
        }
        let next = [Some(self.poll_at), next_minute, scroll_next]
            .into_iter()
            .flatten()
            .min();
        (minute || ages || scrolled, next)
    }
}

impl Center {
    /// The list's content from `rect`'s top: group headers of opened stacks, and cards.
    /// Returns its height.
    fn list(&self, f: &mut Frame, cards: &[(usize, usize)], heights: &[f32], rect: Rect) -> f32 {
        let gap = f.px(8.0);
        let mut column = Stack::column(rect, gap);
        let mut shown_group = None;
        for (n, &(g, i)) in cards.iter().enumerate() {
            let group = &self.groups[g];
            let open = self.open.contains(&group.key) && group.items.len() > 1;
            if shown_group != Some(g) {
                shown_group = Some(g);
                if open {
                    let head = column.next(f.px(28.0));
                    column.space(-gap + f.px(4.0));
                    self.group_header(f, g, group, head);
                }
            }
            let stacked = (!open && group.items.len() > 1).then_some(group.items.len() - 1);
            let h = heights[n];
            self.card(f, n, g, &group.items[i], stacked, column.next(h));
        }
        column.used()
    }

    /// A card's height: its padding, the app line, the title, up to three lines of body, and
    /// the stack's peek.
    fn card_height(&self, f: &mut Frame, g: usize, i: usize, width: f32) -> f32 {
        let group = &self.groups[g];
        let item = &group.items[i];
        let pad = f.px(f.theme.metrics.pad);
        let lines = if item.body.trim().is_empty() {
            0
        } else {
            f.line_count(&item.body, TextRole::Callout, width - 2.0 * pad, 3)
        };
        let stacked = !self.open.contains(&group.key) && group.items.len() > 1;
        let mut h = 2.0 * pad
            + f.line(TextRole::Footnote)
            + f.px(4.0)
            + f.line(TextRole::Headline)
            + lines as f32 * f.line(TextRole::Callout);
        if stacked {
            h += f.px(8.0);
        }
        h
    }

    /// An opened stack's header: the app, "Show less", mute and clear buttons.
    fn group_header(&self, f: &mut Frame, g: usize, group: &Group, rect: Rect) {
        let (clear, rest) = rect.take_right(f.px(26.0), f.px(4.0));
        header_button(
            f,
            GROUP + g as HitId,
            clear,
            Icon::Close,
            24.0,
            &format!("Clear {}", group.app),
            false,
            true,
        );
        let (mute, rest) = rest.take_right(f.px(26.0), f.px(4.0));
        header_button(
            f,
            GROUP_MUTE + g as HitId,
            mute,
            Icon::BellOff,
            24.0,
            &format!("Mute {}", group.app),
            false,
            true,
        );
        f.section_header(
            rest,
            &format!("{} ({})", group.app, group.items.len()),
            Some((TOGGLE_GROUP + g as HitId, "Show less")),
        );
    }

    fn card(
        &self,
        f: &mut Frame,
        n: usize,
        g: usize,
        item: &Notification,
        under: Option<usize>,
        rect: Rect,
    ) {
        let t = f.theme;
        let c = t.color;
        let id = CARD + 3 * n as HitId;
        let radius = f.px(t.radius.card);
        let peek = if under.is_some() { f.px(8.0) } else { 0.0 };
        let body = Rect {
            bottom: rect.bottom - peek,
            ..rect
        };
        if under.is_some() {
            // The cards under it peek out below, narrower and fainter. Only the part below
            // the card is drawn: the card is translucent, and a second card showing through it
            // would read as a second edge.
            let below = Rect::new(
                rect.left + f.px(12.0),
                body.top + f.px(8.0),
                rect.width() - f.px(24.0),
                body.height(),
            );
            f.push(Op::Clip {
                rect: Rect {
                    top: body.bottom,
                    ..rect
                },
            });
            f.fill(below, radius, c.card.with_alpha(c.card.a * 0.6));
            f.push(Op::Unclip);
        }
        f.fill(body, radius, c.card);
        f.wash(id, body, radius, true);
        let pad = f.px(t.metrics.pad);
        let inner = body.inflate(-pad);
        // The app line: icon, app, stack count badge, time, more (mute), and dismiss ×.
        let (top, rest) = inner.take_top(f.line(TextRole::Footnote), f.px(4.0));
        let icon = f.px(16.0);
        let icon_rect = top.place(icon, icon, Align::Start, Align::Center);
        match self.icons.get(g).cloned().flatten() {
            Some(image) => f.push(Op::Image {
                rect: icon_rect,
                image,
                opacity: 1.0,
                source: None,
            }),
            None => f.icon(icon_rect, Icon::Bell, 13.0, c.secondary),
        }
        let (dismiss, top) = top.take_right(f.px(20.0), f.px(4.0));
        let (more, top) = top.take_right(f.px(20.0), f.px(4.0));
        let ago_text = ago(item.at, self.now);
        let ago_style = f.font(TextRole::Footnote);
        let (ago_w, _) = f.text.measure(&ago_text, &ago_style);
        let (when, mut app) = top.take_right((ago_w + f.px(4.0)).ceil(), f.px(6.0));
        if let Some(more_count) = under {
            let badge_text = format!("+{more_count}");
            let badge_style = f.font(TextRole::Caption);
            let (bw, _) = f.text.measure(&badge_text, &badge_style);
            let badge_w = (bw + f.px(12.0)).max(f.px(18.0)).round();
            let (badge_rect, left) = app.take_right(badge_w, f.px(6.0));
            let mid_y = badge_rect.top + badge_rect.height() / 2.0;
            f.badge(badge_rect.left, mid_y, &badge_text, None);
            app = left;
        }
        let app_rect = Rect {
            left: icon_rect.right + f.px(6.0),
            ..app
        };
        let group = &self.groups[g];
        f.text_in(app_rect, &group.app, TextRole::Footnote, c.secondary, Align::Start);
        f.text_in(when, &ago_text, TextRole::Footnote, c.tertiary, Align::End);
        let (title, rest) = rest.take_top(f.line(TextRole::Headline), 0.0);
        f.text_in(title, &item.title, TextRole::Headline, c.label, Align::Start);
        if !item.body.trim().is_empty() {
            f.paragraph(
                rest.left,
                rest.top,
                rest.width(),
                &item.body,
                TextRole::Callout,
                c.secondary,
                3,
            );
        }
        f.focus_ring(id, body, radius);
        let label = match under {
            Some(more) => format!("{}: {}, {more} more", item.title, item.body),
            None => format!("{}: {}", item.title, item.body),
        };
        f.hit(id, body, Role::Button, &label, true, None);
        // Secondary actions (mute app) and dismiss × sit above the card's hit.
        let d = f.px(20.0);
        let more_btn = Rect::new(
            more.right - d,
            more.top + (more.height() - d) / 2.0,
            d,
            d,
        );
        header_button(
            f,
            id + 2,
            more_btn,
            Icon::More,
            20.0,
            &format!("{} options", group.app),
            false,
            true,
        );
        let dismiss_btn = Rect::new(
            dismiss.right - d,
            dismiss.top + (dismiss.height() - d) / 2.0,
            d,
            d,
        );
        header_button(f, id + 1, dismiss_btn, Icon::Close, 20.0, "Dismiss", false, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flyouts::look::Look;
    use crate::flyouts::build;

    fn many() -> Center {
        let now = 1_793_869_260_000;
        let apps = ["Mail", "Messages", "Calendar", "Photos", "Teams", "Settings"];
        let notifications = (0..12u32)
            .map(|i| Notification {
                id: i + 1,
                app: apps[i as usize % apps.len()].into(),
                aumid: Some(format!("app{}", i as usize % apps.len())),
                package_family_name: None,
                icon: None,
                title: format!("Notification {i}"),
                body: "A body long enough to wrap onto a second line of the card in the list."
                    .into(),
                at: now - u64::from(i) * 7 * 60_000,
                offer: None,
            })
            .collect();
        let mut center = Center::fixture(Data::Notifications(Default::default()));
        center.list = None;
        center.groups.clear();
        let list = NotificationList {
            notifications,
            error: None,
        };
        center.groups = by_app(&list.notifications);
        center.icons = vec![None; center.groups.len()];
        center.list = Some(list);
        center.now = now;
        center
    }

    #[test]
    fn clearing_notifications_shrinks_the_open_glass_panel_to_its_empty_size() {
        use crate::flyouts::{Kind, build_at_least, retained_height};
        let mut ui = glaze_ui::Ui::new().unwrap();
        let look = Look::default();
        let mut height = |center: &Center, previous| {
            let keep = retained_height(Kind::Notifications, true, previous);
            let (_, size) = build_at_least(
                center,
                &mut ui.text,
                &look,
                1.0,
                900.0,
                (None, None, None),
                true,
                keep,
            );
            size.1
        };
        let full = height(&many(), 0);
        let empty = Center::fixture(Data::Notifications(Default::default()));
        let cleared = height(&empty, full);
        assert_eq!(cleared, height(&empty, 0));
        assert!(cleared < full);
    }

    #[test]
    fn a_cards_menu_has_what_its_app_offers() {
        let mut center = many();
        let labels = |center: &Center| -> Vec<String> {
            let label = |entry| match entry {
                Entry::Action { label, .. } => label,
                _ => "-".into(),
            };
            center.options(0, 0).into_iter().map(label).collect()
        };
        let [mute] = &labels(&center)[..] else { panic!("only muting its app") };
        let mute = mute.clone();
        let offer = Offer::read(
            r#"<toast><actions><input id="t" type="text"/><action content="Send" arguments="1" hint-inputId="t"/><action content="Like" arguments="2"/></actions></toast>"#,
        );
        center.offers.insert(center.groups[0].items[0].id, offer.expect("read"));
        assert_eq!(labels(&center), ["Reply", "Like", "-", &mute]);
    }

    /// The scroll bug: wheel over the list scrolled whole cards, resized the flyout, and the
    /// scrollbar ran down beside the month. Now only the list's viewport moves.
    #[test]
    fn only_the_list_scrolls_and_the_flyout_keeps_its_size() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let look = Look::default();
        let mut center = many();
        let draw = |ui: &mut glaze_ui::Ui, center: &Center| {
            build(center, &mut ui.text, &look, 1.0, 900.0, (None, None, None), false)
        };
        let (before, size) = draw(&mut ui, &center);
        let fixed = |list: &glaze_ui::DisplayList| -> Vec<(HitId, Rect)> {
            list.hits
                .iter()
                .filter(|h| h.id < CARD && !(GROUP..CARD).contains(&h.id))
                .map(|h| (h.id, h.rect))
                .collect()
        };
        let viewport = |list: &glaze_ui::DisplayList| {
            list.ops
                .iter()
                .find_map(|op| match op {
                    Op::Clipped { rect, .. } => Some(*rect),
                    _ => None,
                })
                .expect("the list is a scroll view")
        };
        let port = viewport(&before);
        assert!(center.scroll.max() > 0.0, "twelve cards overflow 900 px");
        for delta in [-30, -90, -120] {
            center.scroll.wheel(delta, 1.0, Instant::now());
        }
        let (after, size_after) = draw(&mut ui, &center);
        assert_eq!(size, size_after, "scrolling never resizes the flyout");
        assert_eq!(viewport(&after), port, "nor moves the viewport");
        assert_eq!(fixed(&before), fixed(&after), "header and month stay put");
        for hit in after.hits.iter().filter(|h| h.id >= CARD) {
            assert!(
                hit.rect.top >= port.top && hit.rect.bottom <= port.bottom,
                "card hits stay inside the viewport: {:?}",
                hit.rect
            );
        }
        let first = |list: &glaze_ui::DisplayList| {
            list.hits.iter().find(|h| h.id == CARD).map(|h| h.rect.bottom)
        };
        assert_ne!(first(&before), first(&after), "the list moved");
        if std::env::var_os("GLAZE_SHOT").is_some() {
            let dir = std::env::temp_dir().join("glaze-golden");
            for (name, list) in [("notifications-top", &before), ("notifications-scrolled", &after)] {
                let image = glaze_ui::render(&mut ui, list, size.0, size.1).unwrap();
                glaze_ui::golden::write(&image, &dir.join(format!("{name}.png"))).unwrap();
            }
        }
    }
}
