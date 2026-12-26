//! The home panel, which grows out of the live pill: the time, what plays, a running timer, the
//! week with its plans, what is to do and the latest messages, with one line at the bottom that
//! takes a new plan, to-do, note or timer as it is typed (`launcher::plan`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use glaze_bars::clock;
use glaze_bars::flyouts::notifications::Notification;
use glaze_bars::system;
use glaze_config::time::TimeConfig;
use glaze_integrations::{Data, Lease, Provider};
use glaze_ui::calendar::Date;
use glaze_ui::icons::Icon;
use glaze_ui::interact::State;
use glaze_ui::layout::{Align, Stack};
use glaze_ui::{Accessory, Entry, Frame, HitId, Image, Lead, ListRow, Op, Rect, Role, Scroll, TextField, TextRole};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_NEXT, VK_PRIOR};

use super::kit::{CARD_INSET, Kit, PAGE, header_button, list_card, note, row_separator};
use super::launcher::plan::{self, Plan};
use super::notifications::{ago, app_key, card, load_muted_apps};
use super::plans::{self, Plans};
use super::player::Player;
use super::{Cx, Effect, Kind, Panel, PanelCommand, Reply};
use crate::agenda;
use crate::bars::{Timer, TimerDo};
use crate::widgets::time::{self, Stamp};

const EARLIER: HitId = 1;
const LATER: HitId = 2;
const CALENDAR: HitId = 3;
const PAUSE: HitId = 4;
const MORE: HitId = 5;
const STOP: HitId = 6;
const ALL_TODOS: HitId = 7;
const ALL_MESSAGES: HitId = 8;
const ADD: HitId = 9;
/// Days of the shown week, and the rows of the lists by their place.
const DAYS: HitId = 100;
const PLANS: HitId = 200;
const PLAN_AWAY: HitId = 300;
const PLAN_GO: HitId = 400;
const TODOS: HitId = 1000;
const TODO_AWAY: HitId = 3000;
const MESSAGES: HitId = 5000;

/// How many to-dos and messages are listed at first.
const FEW: usize = 5;
const LATEST: usize = 2;
/// Row heights, design px.
const LINE: f32 = 28.0;
const TODO: f32 = 32.0;

/// The bar's timer as the panel shows it.
#[derive(Debug, Clone, PartialEq)]
struct Running {
    name: String,
    left: String,
    /// From 1 to 0.
    level: f32,
    paused: bool,
    over: bool,
}

impl Running {
    fn of(timer: &Timer, now: Instant) -> Self {
        Self {
            name: timer.name.clone(),
            left: crate::bars::time_left(timer, now),
            level: 1.0 - timer.passed(now) as f32 / 100.0,
            paused: timer.paused(),
            over: timer.over(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Todo {
    id: u64,
    text: String,
    done: bool,
}

pub struct Home {
    now: Stamp,
    prefs: TimeConfig,
    /// The day whose plans are listed; the week around it is shown.
    day: Date,
    weather: Option<String>,
    player: Player,
    timer: Option<Running>,
    plans: Plans,
    todos: Vec<Todo>,
    all: bool,
    messages: Vec<Notification>,
    pictures: Vec<Option<Arc<Image>>>,
    /// Held only while the panel is open.
    lease: Option<Lease>,
    revision: Option<u64>,
    logos: HashMap<String, Option<String>>,
    field: Option<TextField>,
    typed: String,
    /// What came of the last line.
    said: Option<String>,
    menu: Vec<Entry<PanelCommand>>,
    scroll: Scroll,
}

impl Home {
    pub fn new(cx: &mut Cx) -> Self {
        let mut home = Self::at(Stamp::now(), Player::follow(cx));
        home.lease = crate::integrations::acquire(Provider::Notifications).ok();
        home.scroll = Scroll::new(&cx.look.theme().motion);
        home.refresh(cx);
        home
    }

    fn at(now: Stamp, player: Player) -> Self {
        Self {
            now,
            prefs: clock::preferences(),
            day: now.date,
            weather: None,
            player,
            timer: None,
            plans: Plans::default(),
            todos: Vec::new(),
            all: false,
            messages: Vec::new(),
            pictures: Vec::new(),
            lease: None,
            revision: None,
            logos: HashMap::new(),
            field: None,
            typed: String::new(),
            said: None,
            menu: Vec::new(),
            scroll: Scroll::default(),
        }
    }

    /// One at `now` with these messages and this in its field (tests); the rest comes from the
    /// shared list.
    #[cfg(test)]
    pub fn with(now: Stamp, player: Player, timer: Option<&Timer>, messages: Vec<Notification>, typed: &str) -> Self {
        let mut home = Self::at(now, player);
        home.prefs = TimeConfig::default();
        home.weather = Some("18°, partly cloudy".into());
        home.timer = timer.map(|timer| Running::of(timer, Instant::now()));
        home.pictures = vec![None; messages.len()];
        home.messages = messages;
        home.typed = typed.into();
        home.take_todos();
        home
    }

    fn week(&self) -> Date {
        let start = time::week_start_with(&self.prefs);
        self.day.add_days(-i64::from((self.day.weekday() + 7 - start) % 7))
    }

    /// Takes the to-dos from the shared list: what is open first, then what was done today.
    fn take_todos(&mut self) -> bool {
        let today = self.now.date.key();
        let mut todos: Vec<_> = agenda::with(|agenda| {
            let kept = agenda.todos.iter().filter(|t| t.done.as_ref().is_none_or(|day| *day == today));
            kept.map(|t| Todo { id: t.id, text: t.text.clone(), done: t.done.is_some() }).collect()
        });
        todos.sort_by_key(|t| t.done);
        let changed = self.todos != todos;
        self.todos = todos;
        changed
    }

    /// Follows the notifications while they can be read.
    fn take_messages(&mut self, cx: &mut Cx) -> bool {
        let Some(state) = self.lease.as_ref().map(Lease::snapshot) else { return false };
        if self.revision == Some(state.revision) {
            return false;
        }
        self.revision = Some(state.revision);
        let Some(Data::Notifications(state)) = state.data else { return false };
        let muted = load_muted_apps();
        let mut notes: Vec<_> = state.cards.into_iter().map(card).filter(|n| !muted.contains(&app_key(n))).collect();
        notes.sort_by_key(|n| std::cmp::Reverse(n.at));
        notes.truncate(LATEST);
        self.messages = notes;
        let unknown: Vec<_> = self.messages.iter().filter_map(|n| n.aumid.clone()).filter(|id| !self.logos.contains_key(id)).collect();
        if !unknown.is_empty() {
            self.logos.extend(unknown.iter().map(|id| (id.clone(), None)));
            cx.lanes.notification_icons(unknown);
        }
        self.take_pictures(cx);
        true
    }

    fn take_pictures(&mut self, cx: &mut Cx) {
        let logo = |n: &Notification| self.logos.get(n.aumid.as_ref()?)?.clone();
        self.pictures = self.messages.iter().map(|n| cx.image(logo(n).as_deref())).collect();
    }

    /// What the field's text would become.
    fn draft(&self) -> Option<Plan> {
        let text = self.typed.trim();
        (!text.is_empty()).then(|| plan::read(text, self.now).map_or_else(|| Plan::todo(text), |(plan, _)| plan))
    }

    fn add(&mut self, cx: &mut Cx) -> Effect {
        let Some(plan) = self.draft() else { return Effect::None };
        self.said = match plan::keep(&plan, cx) {
            Ok(said) => {
                if let Some(field) = &self.field {
                    let _ = field.set_text("");
                }
                self.typed.clear();
                if let Plan::Event { date, .. } = plan {
                    self.day = date;
                }
                said
            }
            Err(why) => Some(why),
        };
        self.refresh(cx);
        Effect::Redraw
    }

    fn remove(&mut self, id: u64, cx: &mut Cx) -> Effect {
        self.said = agenda::change(|a| a.remove(id)).err();
        self.refresh(cx);
        Effect::Redraw
    }

    fn listed(&self, id: HitId) -> Option<&Todo> {
        self.todos.get(id.checked_sub(TODOS)? as usize)
    }

    fn removable(&self, id: HitId) -> Option<u64> {
        match id {
            PLANS..PLAN_AWAY => self.plans.on(self.day).get((id - PLANS) as usize)?.id,
            TODOS..TODO_AWAY => self.listed(id).map(|t| t.id),
            _ => None,
        }
    }

    fn head(&self, f: &mut Frame, column: &mut Stack) {
        let c = f.theme.color;
        let head = column.next(f.line(TextRole::Callout) + f.line(TextRole::Title2));
        let clock = time::display_event_time_with(&self.prefs, &format!("{:02}:{:02}", self.now.hour, self.now.minute));
        let role = if clock::uses_24_hours_with(&self.prefs) { TextRole::LargeTitle } else { TextRole::Title1 };
        let width = f.text.measure(&clock, &f.font(role)).0.ceil();
        let (at, text) = head.take_right(width, f.px(12.0));
        f.text_in(at, &clock, role, c.label, Align::End);
        let (top, bottom) = text.take_top(f.line(TextRole::Callout), 0.0);
        let mut hello = time::greeting(self.now.hour).to_owned();
        if let Some(weather) = &self.weather {
            hello = format!("{hello} · {weather}");
        }
        f.text_in(top, &hello, TextRole::Callout, c.secondary, Align::Start);
        let date = time::day_label_from(self.now.date, self.now.date);
        let role = [TextRole::Title2, TextRole::Title3].into_iter().find(|role| f.text.measure(&date, &f.font(*role)).0 <= bottom.width());
        f.text_in(bottom, &date, role.unwrap_or(TextRole::Headline), c.label, Align::Start);
    }

    fn draw_timer(&self, f: &mut Frame, column: &mut Stack) {
        let Some(timer) = &self.timer else { return };
        let c = f.theme.color;
        let card = column.next(f.px(56.0));
        f.fill(card, f.px(f.theme.radius.card), c.card);
        let inner = Rect { left: card.left + f.px(12.0), right: card.right - f.px(8.0), ..card };
        let (slot, mut rest) = inner.take_left(f.px(32.0), f.px(12.0));
        let tone = if timer.over { c.warning } else { c.accent };
        let center = slot.center();
        if timer.over {
            f.icon(slot, Icon::Bell, 18.0, tone);
        } else {
            f.ring(center, f.px(14.0), f.px(3.0), timer.level, Some(tone));
        }
        let pause = if timer.paused { (Icon::Play, "Go on") } else { (Icon::Pause, "Pause") };
        let buttons = [(STOP, (Icon::Close, "Stop the timer"), true), (PAUSE, pause, !timer.over), (MORE, (Icon::Add, "5 more minutes"), !timer.over)];
        for (id, (icon, label), _) in buttons.into_iter().filter(|(.., shown)| *shown) {
            let (button, left) = rest.take_right(f.px(30.0), f.px(2.0));
            header_button(f, id, button, icon, 28.0, label, false, true);
            rest = left;
        }
        let name = match (timer.name.as_str(), timer.paused) {
            ("", true) => "Paused".into(),
            ("", false) => "Timer".into(),
            (name, true) => format!("{name}, paused"),
            (name, false) => name.into(),
        };
        let (title, sub) = (f.line(TextRole::Title3), f.line(TextRole::Footnote));
        let text = rest.place(rest.width(), title + sub, Align::Start, Align::Center);
        let (top, bottom) = text.take_top(title, 0.0);
        f.text_in(top, &timer.left, TextRole::Title3, if timer.over { tone } else { c.label }, Align::Start);
        f.text_in(bottom, &name, TextRole::Footnote, c.secondary, Align::Start);
    }

    /// Small, over a card: what it is, with buttons at its right.
    fn section(f: &mut Frame, column: &mut Stack, title: &str, buttons: &[(HitId, Icon, &str)]) {
        let mut rest = column.next(f.px(24.0));
        for &(id, icon, label) in buttons.iter().rev() {
            let (button, left) = rest.take_right(f.px(26.0), f.px(2.0));
            header_button(f, id, button, icon, 24.0, label, false, true);
            rest = left;
        }
        f.text_in(rest, title, TextRole::Subheadline, f.theme.color.secondary, Align::Start);
    }

    fn draw_week(&self, f: &mut Frame, column: &mut Stack) {
        let c = f.theme.color;
        let (first, today) = (self.week(), self.now.date);
        let title = match first.ordinal() - today.ordinal() {
            -6..=0 => "This week".into(),
            1..=7 => "Next week".into(),
            -13..=-7 => "Last week".into(),
            _ => {
                let (name, year, _) = time::month_titles(&self.prefs, first);
                format!("{name} {year}")
            }
        };
        let buttons = [(EARLIER, Icon::ChevronLeft, "The week before"), (LATER, Icon::ChevronRight, "The week after"), (CALENDAR, Icon::Calendar, "The whole calendar")];
        Self::section(f, column, &title, &buttons);
        let plans = self.plans.on(self.day);
        let line = f.px(LINE);
        let strip = f.px(62.0);
        let rows = plans.len().max(1) as f32 * line;
        let pad = f.px(8.0);
        let card = column.next(strip + rows + 2.0 * pad);
        f.fill(card, f.px(f.theme.radius.card), c.card);
        let inner = card.inflate(-pad);
        let wide = inner.width() / 7.0;
        for at in 0..7 {
            let date = first.add_days(at);
            let cell = Rect::new((inner.left + at as f32 * wide).round(), inner.top, wide.round(), strip - f.px(6.0));
            let id = DAYS + at as HitId;
            let (letter, rest) = cell.take_top(f.px(16.0), f.px(2.0));
            let (number, under) = rest.take_top(f.px(28.0), f.px(2.0));
            let name = glaze_ui::calendar::WEEKDAYS[date.weekday() as usize];
            f.text_in(letter, &name[..1], TextRole::Caption, c.tertiary, Align::Center);
            let pill = number.place(number.height(), number.height(), Align::Center, Align::Center);
            let radius = f.control_radius(pill.height());
            let (fill, role, ink) = match (date == today, date == self.day) {
                (true, _) => (c.accent, TextRole::Headline, c.on_accent),
                (_, true) => (c.accent_wash, TextRole::Headline, c.accent),
                _ => (glaze_ui::Rgba::TRANSPARENT, TextRole::Callout, c.label),
            };
            f.fill(pill, radius, fill);
            f.wash(id, pill, radius, true);
            f.text_in(pill, &time::day_numbers(&self.prefs, date).0.to_string(), role, ink, Align::Center);
            plans::dots(f, under, &self.plans.on(date), None);
            f.focus_ring(id, pill, radius);
            f.hit(id, cell, Role::Button, &time::day_label_from(date, today), true, Some(date == self.day));
        }
        let mut lines = Stack::column(Rect { top: inner.top + strip, left: inner.left + f.px(4.0), right: inner.right - f.px(4.0), ..inner }, 0.0);
        if plans.is_empty() {
            let none = self.plans.none();
            let text = if self.day == today { none.to_owned() } else { format!("{}: {}", time::day_label_from(self.day, today), none.to_lowercase()) };
            f.text_in(lines.next(line), &text, TextRole::Callout, c.tertiary, Align::Center);
        }
        for (i, plan) in plans.iter().enumerate() {
            let (id, away, go) = (PLANS + i as HitId, PLAN_AWAY + i as HitId, PLAN_GO + i as HitId);
            let row = lines.next(line);
            let near = plan.id.is_some() && pointed(f, id, away);
            f.hit(id, row, Role::ListItem, &plan.title, true, None);
            plans::line(f, row, plan, &self.prefs, !near, go);
            if near {
                let (slot, _) = row.take_right(f.px(24.0), 0.0);
                header_button(f, away, slot, Icon::Close, 22.0, "Remove", false, true);
            }
        }
    }

    fn draw_todos(&self, f: &mut Frame, column: &mut Stack) {
        if self.todos.is_empty() {
            return;
        }
        let c = f.theme.color;
        let more = self.todos.len() > FEW;
        let label = if self.all { "Show less".into() } else { format!("Show all {}", self.todos.len()) };
        let head = column.next(f.px(24.0));
        f.section_header(head, "To do", more.then_some((ALL_TODOS, label.as_str())));
        let shown = &self.todos[..if self.all { self.todos.len() } else { self.todos.len().min(FEW) }];
        let height = f.px(TODO);
        let radius = (f.px(f.theme.radius.card) - f.px(CARD_INSET)).max(0.0);
        list_card(f, column, shown.len() as f32 * height, |f, inner| {
            let mut rows = Stack::column(inner, 0.0);
            for (i, todo) in shown.iter().enumerate() {
                let row = rows.next(height);
                let (id, away) = (TODOS + i as HitId, TODO_AWAY + i as HitId);
                if i > 0 {
                    row_separator(f, inner, row.top);
                }
                f.wash(id, row, radius, true);
                let (slot, rest) = Rect { left: row.left + f.px(8.0), right: row.right - f.px(4.0), ..row }.take_left(f.px(20.0), f.px(10.0));
                let d = f.px(18.0);
                let circle = slot.place(d, d, Align::Center, Align::Center);
                if todo.done {
                    f.fill(circle, d / 2.0, c.accent);
                    f.icon(circle, Icon::Check, 11.0, c.on_accent);
                } else {
                    let width = f.px(1.5).max(1.0);
                    f.push(Op::Stroke { rect: circle.inflate(-width / 2.0), radius: (d - width) / 2.0, width, color: c.tertiary });
                }
                let near = pointed(f, id, away);
                let (slot, text) = rest.take_right(f.px(24.0), f.px(6.0));
                let text = if near { text } else { rest };
                f.text_in(text, &todo.text, TextRole::Callout, if todo.done { c.tertiary } else { c.label }, Align::Start);
                if todo.done {
                    let width = f.text.measure(&todo.text, &f.font(TextRole::Callout)).0.min(text.width());
                    let middle = (row.top + row.height() / 2.0).round();
                    f.fill(Rect::new(text.left, middle, width, f.px(1.0).max(1.0)), 0.0, c.tertiary);
                }
                f.focus_ring(id, row, radius);
                f.hit(id, row, Role::CheckBox, &todo.text, true, Some(todo.done));
                if near {
                    header_button(f, away, slot, Icon::Close, 22.0, "Remove", false, true);
                }
            }
        });
    }

    fn draw_messages(&self, f: &mut Frame, column: &mut Stack) {
        if self.messages.is_empty() {
            return;
        }
        let head = column.next(f.px(24.0));
        f.section_header(head, "Messages", Some((ALL_MESSAGES, "Show all")));
        let height = f.px(f.theme.metrics.row);
        list_card(f, column, self.messages.len() as f32 * height, |f, inner| {
            let mut rows = Stack::column(inner, 0.0);
            for (i, message) in self.messages.iter().enumerate() {
                let rect = rows.next(height);
                if i > 0 {
                    row_separator(f, inner, rect.top);
                }
                let body = message.body.split_whitespace().collect::<Vec<_>>().join(" ");
                let title = if message.title.is_empty() { &message.app } else { &message.title };
                let lead = match self.pictures.get(i).cloned().flatten() {
                    Some(picture) => Lead::Image(picture),
                    None => Lead::Monogram(message.app.chars().next().unwrap_or('•').to_ascii_uppercase()),
                };
                f.row(
                    &ListRow {
                        id: MESSAGES + i as HitId,
                        lead,
                        title,
                        subtitle: Some(if body.is_empty() { &message.app } else { &body }),
                        accessory: Accessory::Text(&ago(message.at, self.now.ms.max(0) as u64)),
                        selected: false,
                        enabled: true,
                    },
                    rect,
                );
            }
        });
    }

    /// Everything between the head and the field, and how far down it went.
    fn body(&self, f: &mut Frame, area: Rect) -> f32 {
        let mut column = Stack::column(area, f.px(8.0));
        self.player.draw(f, &mut column);
        self.draw_timer(f, &mut column);
        self.draw_week(f, &mut column);
        self.draw_todos(f, &mut column);
        self.draw_messages(f, &mut column);
        column.used()
    }

    /// The field, and under it what its text becomes.
    fn draw_field(&self, f: &mut Frame, column: &mut Stack) {
        let c = f.theme.color;
        let row = column.next(f.px(36.0));
        let inner = f.field_frame(row, "Add a plan, a to-do or a timer", self.typed.is_empty(), true, None);
        let (add, room) = inner.take_right(f.px(24.0), f.px(8.0));
        let style = f.font(TextRole::Body);
        let height = f.text.measure("Ag", &style).1.ceil();
        let text = room.place(room.width(), height, Align::Start, Align::Center);
        if let Some(field) = &self.field {
            field.set_rect(text);
            field.set_style(&style, c.label);
            f.push(Op::TextField { rect: text, field: field.clone(), revision: field.revision() });
        } else {
            f.text_in(text, &self.typed, TextRole::Body, c.label, Align::Start);
        }
        if let Some(plan) = self.draft() {
            f.icon_button(ADD, add.place(add.width(), add.width(), Align::End, Align::Center), Icon::Add, 24.0, "Add it", true);
            let (what, when) = plan.says(self.now.date);
            note(f, column, &if when.is_empty() { what } else { format!("{what} · {when}") }, c.secondary);
        } else if let Some(said) = &self.said {
            note(f, column, said, c.secondary);
        }
    }
}

/// Whether the pointer or the keyboard is at a row or at the button on it.
fn pointed(f: &Frame, row: HitId, button: HitId) -> bool {
    [row, button].into_iter().any(|id| f.state(id, true) != State::Rest || f.input.focus == Some(id))
}

/// `18°, partly cloudy`
fn weather(cx: &Cx) -> Option<String> {
    let weather = cx.bars.weather()?;
    Some(format!("{:.0}°, {}", weather.temperature, weather.sky.to_lowercase()))
}

impl Panel for Home {
    fn width(&self) -> f32 {
        PAGE
    }

    fn view(&self, kit: &mut Kit) {
        kit.frame(|f, area| {
            let mut column = Stack::column(area, f.px(10.0));
            self.head(f, &mut column);
            let noted = !self.typed.trim().is_empty() || self.said.is_some();
            let below = f.px(10.0 + 36.0) + if noted { f.px(10.0) + 2.0 * f.line(TextRole::Footnote) } else { 0.0 };
            let rest = column.rest();
            let room = Rect { bottom: rest.bottom - below, ..rest };
            let (ops, hits) = (f.list.ops.len(), f.list.hits.len());
            let height = self.body(f, room);
            if height <= room.height() {
                column.next(height);
            } else {
                // Too much for this screen: the middle scrolls.
                f.list.ops.truncate(ops);
                f.list.hits.truncate(hits);
                let view = column.next(room.height());
                f.scroll(view, &self.scroll, Instant::now(), |f, at| self.body(f, Rect::new(at.x, at.y, view.width(), f32::MAX / 4.0)));
            }
            self.draw_field(f, &mut column);
            area.top + column.used()
        });
    }

    fn opened(&mut self, cx: &mut Cx) -> bool {
        let color = cx.look.theme().color.label;
        self.field = TextField::new(cx.window, Rect::default(), false, 13.0 * cx.scale, color)
            .inspect_err(|e| log::warn!("the home panel's field: {e:#}"))
            .ok();
        true
    }

    fn activate(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        if self.player.activate(id) {
            return Effect::None;
        }
        match id {
            EARLIER | LATER => self.day = self.day.add_days(if id == LATER { 7 } else { -7 }),
            CALENDAR => return Effect::Switch(Kind::Calendar),
            ALL_MESSAGES => return Effect::Switch(Kind::Notifications),
            PAUSE => cx.bars.time(TimerDo::Pause),
            MORE => cx.bars.time(TimerDo::Add(5)),
            STOP => cx.bars.time(TimerDo::Stop),
            ALL_TODOS => self.all = !self.all,
            ADD => return self.add(cx),
            DAYS..PLANS => self.day = self.week().add_days(i64::from(id - DAYS)),
            PLAN_GO..TODOS => {
                let plans = self.plans.on(self.day);
                let Some(plan) = plans.get((id - PLAN_GO) as usize) else { return Effect::None };
                agenda::go(plan.id, &self.day.key(), &plan.link);
                return Effect::Close;
            }
            PLAN_AWAY..PLAN_GO => {
                return self.removable(PLANS + id - PLAN_AWAY).map_or(Effect::None, |id| self.remove(id, cx));
            }
            TODOS..TODO_AWAY => {
                let Some(todo) = self.listed(id).map(|t| t.id) else { return Effect::None };
                let today = self.now.date.key();
                self.said = agenda::change(|a| a.tick(todo, &today)).err();
            }
            TODO_AWAY..MESSAGES => {
                return self.removable(TODOS + id - TODO_AWAY).map_or(Effect::None, |id| self.remove(id, cx));
            }
            _ => {
                let message = id.checked_sub(MESSAGES).and_then(|i| self.messages.get(i as usize));
                let Some(app) = message.and_then(|m| m.aumid.as_ref()) else { return Effect::None };
                system::open(format!("shell:AppsFolder\\{app}"));
                return Effect::Close;
            }
        }
        self.refresh(cx);
        Effect::Redraw
    }

    fn context(&mut self, id: HitId, _: &mut Cx) -> Effect {
        let Some(id) = self.removable(id) else { return Effect::None };
        self.menu = vec![Entry::action("Remove", PanelCommand::Forget(id))];
        Effect::Menu
    }

    fn menu(&mut self) -> Vec<Entry<PanelCommand>> {
        std::mem::take(&mut self.menu)
    }

    fn command(&mut self, command: PanelCommand, cx: &mut Cx) -> Effect {
        match command {
            PanelCommand::Forget(id) => self.remove(id, cx),
            _ => Effect::None,
        }
    }

    fn wheel(&mut self, id: Option<HitId>, delta: i16, cx: &mut Cx) -> Effect {
        // Over the week it turns the weeks.
        if id.is_some_and(|id| (DAYS..PLANS).contains(&id)) {
            return self.activate(if delta > 0 { EARLIER } else { LATER }, cx);
        }
        if self.scroll.wheel(delta, cx.scale, Instant::now()) { Effect::Redraw } else { Effect::None }
    }

    fn key(&mut self, key: u16, _: &mut Cx) -> Option<Effect> {
        (key == VK_NEXT.0 || key == VK_PRIOR.0).then(|| {
            self.scroll.page(key == VK_NEXT.0, Instant::now());
            Effect::Redraw
        })
    }

    fn field(&self) -> Option<&TextField> {
        self.field.as_ref()
    }

    fn text_changed(&mut self, _: &mut Cx) -> Effect {
        let text = self.field.as_ref().and_then(|field| field.text().ok()).unwrap_or_default();
        let text = text.trim_end_matches(['\r', '\n']);
        if text == self.typed {
            return Effect::None;
        }
        text.clone_into(&mut self.typed);
        self.said = None;
        Effect::Redraw
    }

    fn submit(&mut self, cx: &mut Cx) -> Effect {
        self.add(cx)
    }

    fn reply(&mut self, reply: &Reply, cx: &mut Cx) -> bool {
        let Reply::NotificationIcons(icons) = reply else { return false };
        self.logos.extend(icons.iter().cloned());
        self.take_pictures(cx);
        true
    }

    fn refresh(&mut self, cx: &mut Cx) -> bool {
        let now = Instant::now();
        let timer = cx.bars.timer().map(|timer| Running::of(timer, now));
        let weather = weather(cx);
        let changed = [
            timer != self.timer,
            weather != self.weather,
            self.player.sync(cx),
            self.plans.sync(true),
            self.take_todos(),
            self.take_messages(cx),
        ];
        self.timer = timer;
        self.weather = weather;
        changed.contains(&true)
    }

    fn tick(&mut self, now: Instant, cx: &mut Cx) -> (bool, Option<Instant>) {
        let (scrolled, scrolling) = self.scroll.tick(now);
        let stamp = Stamp::now();
        let minute = (stamp.date, stamp.hour, stamp.minute) != (self.now.date, self.now.hour, self.now.minute);
        if minute {
            // A day that was only shown as today goes with it.
            if self.day == self.now.date {
                self.day = stamp.date;
            }
            self.now = stamp;
            self.prefs = clock::preferences();
        }
        let next = Duration::from_millis((60_000 - stamp.ms.rem_euclid(60_000)) as u64 + 5);
        let second = cx.bars.timer().and_then(|timer| timer.next(now));
        (minute || scrolled, [Some(now + next), scrolling, second].into_iter().flatten().min())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(key: &str) -> Date {
        Date::parse(key).unwrap()
    }

    fn at(key: &str) -> Stamp {
        Stamp { date: day(key), hour: 14, minute: 30, second: 0, ms: time::local_epoch(day(key), 14, 30).unwrap() }
    }

    #[test]
    fn one_line_becomes_a_plan_or_something_to_do() {
        let draft = |typed: &str| Home::with(at("2026-12-25"), Player::showing(None), None, vec![], typed).draft();
        assert_eq!(draft("  "), None);
        assert_eq!(draft("buy bread"), Some(Plan::Todo("Buy bread".into())));
        let birthday = Plan::Event { title: "Mum's birthday".into(), date: day("2027-03-03"), time: None };
        assert_eq!(draft("Mum's birthday 3 march"), Some(birthday));
        assert!(matches!(draft("timer 10 tea"), Some(Plan::Timer { .. })));
    }

    #[test]
    fn only_what_is_in_the_shared_list_can_be_removed() {
        let (lunch, milk, bread) = agenda::change(|a| {
            Ok((a.add_event("Lunch", "2026-12-25", "13:00")?, a.add_todo("Milk")?, a.add_todo("Bread")?))
        })
        .unwrap();
        agenda::change(|a| a.tick(milk, "2026-12-24")).unwrap();
        let mut home = Home::with(at("2026-12-25"), Player::showing(None), None, vec![], "");
        home.plans = Plans::connected(vec![serde_json::json!({ "title": "Standup", "date": "2026-12-25", "time": "09:00" })]);
        assert_eq!(home.removable(PLANS), None, "a connected calendar's");
        assert_eq!(home.removable(PLANS + 1), Some(lunch));
        // What was done yesterday is gone.
        assert_eq!((home.removable(TODOS), home.removable(TODOS + 1)), (Some(bread), None));
    }

    #[test]
    fn the_week_starts_where_the_calendar_does() {
        let mut home = Home::with(at("2026-12-25"), Player::showing(None), None, vec![], "");
        for (first, key) in [(glaze_config::time::FirstDay::Monday, "2026-12-21"), (glaze_config::time::FirstDay::Sunday, "2026-12-20")] {
            home.prefs.first_day = first;
            assert_eq!(home.week(), day(key));
        }
    }
}
