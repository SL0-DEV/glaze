//! Native panels for the integrations, on the kit: a header with its buttons, the state as a
//! line or a notice, lists in a scroll view (only the list scrolls), explicit controls. Cached
//! lists; nothing ticks except a scroll's glide.
use crate::flyouts::{
    Cx, Effect, Panel,
    kit::{Kit, link},
};
use glaze_integrations::{
    Action, Availability, Data, Lease, Provider, Snapshot, launcher::Recent,
};
use glaze_ui::icons::Icon;
use glaze_ui::layout::{Align, Stack};
use glaze_ui::{
    Accessory, Frame, HitId, Lead, ListRow, Rect, Scroll, TextRole,
};
use std::time::Instant;

const RETRY: HitId = 10;
const PRIMARY: HitId = 20;
const LIST: HitId = 1000;
pub struct Integration {
    provider: Provider,
    lease: Option<Lease>,
    state: Snapshot,
    error: Option<String>,
    /// The list's scroll position (only the list scrolls).
    scroll: Scroll,
    generation: u64,
}

/// A panel's header: its title, and icon buttons at the right.
fn header(f: &mut Frame, column: &mut Stack, title: &str, buttons: &[(HitId, Icon, &str)]) {
    let c = f.theme.color;
    let mut rest = column.next(f.px(32.0));
    for &(id, icon, label) in buttons.iter().rev() {
        let (button, left) = rest.take_right(f.px(30.0), f.px(2.0));
        f.icon_button(id, button, icon, 30.0, label, false);
        rest = left;
    }
    f.text_in(rest, title, TextRole::Title2, c.label, Align::Start);
}

/// Wrapped secondary text (a status, a hint), at most three lines.
fn line(f: &mut Frame, column: &mut Stack, text: &str) {
    let c = f.theme.color;
    let width = column.rect.width();
    let lines = f.line_count(text, TextRole::Callout, width, 3);
    let at = column.next(lines as f32 * f.line(TextRole::Callout));
    f.paragraph(at.left, at.top, width, text, TextRole::Callout, c.secondary, 3);
}

/// A centred notice where a list would be.
fn notice(f: &mut Frame, column: &mut Stack, icon: Icon, title: &str, detail: Option<&str>) {
    let h = f.empty(column.rest(), Some(icon), title, detail);
    column.next(h);
}

/// `rows` in a scroll view from `column`, as tall as they are up to the room left.
fn list(f: &mut Frame, column: &mut Stack, scroll: &Scroll, rows: &[ListRow]) {
    let heights: Vec<f32> = rows.iter().map(|r| f.row_height(r)).collect();
    let content: f32 = heights.iter().sum();
    let viewport = column.next(content.min(column.rest().height().max(f.px(46.0))));
    let width = viewport.width();
    f.scroll(viewport, scroll, Instant::now(), |f, at| {
        let mut stack = Stack::column(Rect::new(at.x, at.y, width, content), 0.0);
        for (row, h) in rows.iter().zip(&heights) {
            f.row(row, stack.next(*h));
        }
        content
    });
}
impl Integration {
    pub fn new(provider: Provider) -> Self {
        let lease = super::acquire(provider);
        let error = lease.as_ref().err().map(ToString::to_string);
        let lease = lease.ok();
        let state = lease.as_ref().map(Lease::snapshot).unwrap_or_default();
        Self {
            provider,
            lease,
            state,
            error,
            scroll: Scroll::default(),
            generation: super::generation(),
        }
    }
    #[cfg(test)]
    pub fn fixture(provider: Provider, data: Data) -> Self {
        Self {
            provider,
            lease: None,
            state: Snapshot {
                availability: Availability::Live,
                data: Some(data),
                ..Default::default()
            },
            error: None,
            scroll: Scroll::default(),
            generation: super::generation(),
        }
    }
    fn title(&self) -> &'static str {
        match self.provider {
            Provider::Notifications => "Notifications",
            Provider::Media => "Now playing",
            Provider::Calendar => "Calendar",
            Provider::Games => "Games",
        }
    }
    fn action(&mut self, action: Action) -> Effect {
        self.error = self
            .lease
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("integration disabled"))
            .and_then(|l| l.action(action))
            .err()
            .map(|e| e.to_string());
        Effect::Redraw
    }
}
impl Panel for Integration {
    fn width(&self) -> f32 {
        420.0
    }
    fn view(&self, kit: &mut Kit) {
        kit.frame(|f, area| {
            let mut column = Stack::column(area, f.px(8.0));
            let mut top = vec![(RETRY, Icon::Refresh, "Refresh / reconnect")];
            if matches!(&self.state.data, Some(Data::Notifications(s)) if !s.cards.is_empty()) {
                top.push((PRIMARY, Icon::Close, "Dismiss all retained notifications"));
            }
            header(f, &mut column, self.title(), &top);
            if let Some(error) = self.error.as_ref().or(self.state.action_error.as_ref()) {
                line(f, &mut column, error);
            }
            match &self.state.availability {
                Availability::Connecting if self.lease.is_some() => {
                    line(f, &mut column, "Connecting…")
                }
                Availability::Cached => line(f, &mut column, "Snapshot · refresh to update"),
                Availability::Stale(error) => line(f, &mut column, &format!("Stale · {error}")),
                Availability::Unavailable(error) => line(f, &mut column, error),
                _ => {}
            }
            let connected = matches!(
                self.state.availability,
                Availability::Live | Availability::Cached
            );
            let section = |f: &mut Frame, column: &mut Stack, title: &str| {
                f.section_header(column.next(f.px(24.0)), title, None);
            };
            match &self.state.data {
                Some(Data::Notifications(state)) => {
                    section(
                        f,
                        &mut column,
                        "Retained Windows notifications · not unread messages",
                    );
                    if state.cards.is_empty() {
                        notice(f, &mut column, Icon::Bell, "No retained notifications", None);
                    }
                    let subtitles: Vec<String> = state
                        .cards
                        .iter()
                        .map(|card| {
                            let count = state.counts.get(&card.app_id).copied().unwrap_or(0);
                            let plural = if count == 1 { "" } else { "s" };
                            format!("{} · {count} notification{plural} · {}", card.app, card.body)
                        })
                        .collect();
                    let rows: Vec<ListRow> = state
                        .cards
                        .iter()
                        .zip(&subtitles)
                        .enumerate()
                        .map(|(i, (card, subtitle))| ListRow {
                            id: LIST + i as u32 * 2,
                            lead: Lead::Icon(Icon::Bell),
                            title: &card.title,
                            subtitle: Some(subtitle),
                            accessory: Accessory::Button(
                                LIST + i as u32 * 2 + 1,
                                Icon::Close,
                                "Dismiss",
                            ),
                            selected: false,
                            enabled: connected && !card.app_id.is_empty(),
                        })
                        .collect();
                    list(f, &mut column, &self.scroll, &rows);
                }
                Some(Data::Media(state)) => {
                    let c = f.theme.color;
                    let mut rest =
                        column.next(f.line(TextRole::Headline) + f.line(TextRole::Callout));
                    if state.toggle {
                        let (button, left) = rest.take_right(f.px(40.0), f.px(10.0));
                        let (icon, label) = if state.playing {
                            (Icon::Pause, "Pause")
                        } else {
                            (Icon::Play, "Play")
                        };
                        f.icon_button(PRIMARY, button, icon, 40.0, label, true);
                        rest = left;
                    }
                    let (title, artist) = rest.take_top(f.line(TextRole::Headline), 0.0);
                    f.text_in(title, &state.title, TextRole::Headline, c.label, Align::Start);
                    f.text_in(artist, &state.artist, TextRole::Callout, c.secondary, Align::Start);
                }
                Some(Data::Calendar(_) | Data::Games(_)) | None => {}
            }
            area.top + column.used()
        });
    }
    fn activate(&mut self, id: HitId, _: &mut Cx) -> Effect {
        if id == RETRY {
            if let Some(lease) = &self.lease {
                lease.retry();
            } else {
                self.lease = super::acquire(self.provider).ok();
            }
            return Effect::Redraw;
        }
        let Some(data) = &self.state.data else {
            return Effect::None;
        };
        match data {
            Data::Notifications(s) if id == PRIMARY => {
                self.action(Action::Dismiss(s.cards.iter().map(|c| c.id).collect()))
            }
            Data::Notifications(s) if id >= LIST => {
                let Some(card) = s.cards.get(((id - LIST) / 2) as usize) else {
                    return Effect::None;
                };
                if (id - LIST) % 2 == 1 {
                    self.action(Action::Dismiss(vec![card.id]))
                } else {
                    glaze_bars::system::open(format!("shell:AppsFolder\\{}", card.app_id));
                    Effect::Close
                }
            }
            Data::Media(_) if id == PRIMARY => {
                self.action(Action::Media(glaze_integrations::media::Action::Toggle))
            }
            _ => Effect::None,
        }
    }
    fn refresh(&mut self, _: &mut Cx) -> bool {
        if self.generation != super::generation() {
            *self = Self::new(self.provider);
            return true;
        }
        let Some(lease) = &self.lease else {
            return false;
        };
        let next = lease.snapshot();
        if self.state == next {
            return false;
        }
        self.state = next;
        true
    }
    fn scrolls(&mut self) -> Option<&mut Scroll> {
        Some(&mut self.scroll)
    }

    fn wheel(&mut self, _: Option<HitId>, delta: i16, cx: &mut Cx) -> Effect {
        if self.scroll.wheel(delta, cx.scale, Instant::now()) {
            Effect::Redraw
        } else {
            Effect::None
        }
    }
    fn tick(&mut self, now: Instant, _: &mut Cx) -> (bool, Option<Instant>) {
        // Only a scroll's glide and fade; `None` at rest.
        self.scroll.tick(now)
    }
}

/// The grouped center shares its notification lease with badges and app actions.
pub type NotificationCenter = crate::flyouts::notifications::Center;

pub struct AppActions {
    app_id: String,
    name: String,
    recent: Vec<Recent>,
    task: Option<super::Task<Vec<Recent>>>,
    error: Option<String>,
    scroll: Scroll,
}
impl AppActions {
    #[cfg(test)]
    pub fn fixture() -> Self {
        Self {
            app_id: "discord".into(),
            name: "Discord".into(),
            recent: vec![Recent {
                title: "Project notes".into(),
                target: "C:/Projects/notes.md".into(),
                arguments: String::new(),
            }],
            task: None,
            error: None,
            scroll: Scroll::default(),
        }
    }
    pub fn new(app_id: String, name: String) -> Self {
        let task = if super::config().launcher.enabled && !app_id.is_empty() {
            let id = app_id.clone();
            Some(super::Task::spawn(move || {
                glaze_integrations::launcher::recent(&id, false)
            }))
        } else {
            None
        };
        Self {
            app_id,
            name,
            recent: Vec::new(),
            task,
            error: None,
            scroll: Scroll::default(),
        }
    }
}
impl Panel for AppActions {
    fn width(&self) -> f32 {
        420.0
    }
    fn view(&self, kit: &mut Kit) {
        kit.frame(|f, area| {
            let mut column = Stack::column(area, f.px(8.0));
            header(f, &mut column, &self.name, &[]);
            f.section_header(column.next(f.px(24.0)), "Automatic Recent destinations", None);
            if let Some(error) = &self.error {
                line(f, &mut column, error);
            }
            if self.task.is_some() {
                notice(f, &mut column, Icon::Clock, "Reading recent items…", None);
            }
            if self.recent.is_empty() && self.task.is_none() {
                notice(
                    f,
                    &mut column,
                    Icon::File,
                    "No automatic Recent items",
                    Some("Pinned and custom Jump List categories are not exposed by Windows."),
                );
            }
            let rows: Vec<ListRow> = self
                .recent
                .iter()
                .enumerate()
                .map(|(i, item)| ListRow {
                    id: LIST + i as u32,
                    lead: Lead::Icon(Icon::File),
                    title: &item.title,
                    subtitle: Some(&item.target),
                    accessory: Accessory::None,
                    selected: false,
                    enabled: true,
                })
                .collect();
            // The open-app row keeps its room under the list.
            let foot = if self.app_id.is_empty() {
                0.0
            } else {
                f.px(f.theme.metrics.row_single) + f.px(8.0)
            };
            let room = Rect {
                bottom: column.rest().bottom - foot,
                ..column.rest()
            };
            let mut inner = Stack::column(room, 0.0);
            list(f, &mut inner, &self.scroll, &rows);
            column.next(inner.used());
            if !self.app_id.is_empty() {
                link(f, &mut column, PRIMARY, "Open app");
            }
            area.top + column.used()
        });
    }
    fn scrolls(&mut self) -> Option<&mut Scroll> {
        Some(&mut self.scroll)
    }

    fn wheel(&mut self, _: Option<HitId>, delta: i16, cx: &mut Cx) -> Effect {
        if self.scroll.wheel(delta, cx.scale, Instant::now()) {
            Effect::Redraw
        } else {
            Effect::None
        }
    }
    fn tick(&mut self, now: Instant, _: &mut Cx) -> (bool, Option<Instant>) {
        self.scroll.tick(now)
    }
    fn activate(&mut self, id: HitId, _: &mut Cx) -> Effect {
        if id == PRIMARY && !self.app_id.is_empty() {
            glaze_bars::system::open(format!("shell:AppsFolder\\{}", self.app_id));
            return Effect::Close;
        }
        if let Some(item) = id
            .checked_sub(LIST)
            .and_then(|i| self.recent.get(i as usize))
        {
            // On a thread of its own: Windows can take seconds over a program it hasn't seen yet.
            let item = item.clone();
            std::thread::spawn(move || {
                if let Err(e) = glaze_integrations::launcher::open(&item) {
                    log::warn!("couldn't open {:?}: {e:#}", item.target);
                }
            });
            return Effect::Close;
        }
        Effect::None
    }
    fn refresh(&mut self, _: &mut Cx) -> bool {
        let Some(result) = self.task.as_ref().and_then(super::Task::take) else {
            return false;
        };
        self.task = None;
        match result {
            Ok(items) => self.recent = items,
            Err(error) => self.error = Some(error),
        }
        true
    }
}

