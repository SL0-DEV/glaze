//! The calendar: today in full, the time, and a month you can page through
//! (`glaze_ui::calendar::MonthGrid`, shared with the calendar widget). Names come from
//! Windows' regional settings. The time redraws once a minute while it is open.

use std::time::{Duration, Instant};

use crate::agenda;
use crate::widgets::time;
use glaze_bars::clock;
use glaze_bars::config::ClockConfig;
use glaze_bars::system;
use glaze_config::time::{Hijri, TimeConfig};
use glaze_ui::calendar::Date;
use glaze_ui::icons::Icon;
use glaze_ui::layout::{Align, Stack};
use glaze_ui::{ButtonKind, Frame, HitId, Rect, Role, TextRole};
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::SystemInformation::GetLocalTime;

use super::kit::{Kit, footer, header_button, link, row_separator};
use super::plans::{self, Plans};
use super::{Cx, Effect, Panel};

const PREVIOUS: HitId = 1;
const NEXT: HitId = 2;
const TODAY: HitId = 3;
const SETTINGS: HitId = 4;
const OUTLOOK: HitId = 5;
const EARLIER: HitId = 6;
const LATER: HitId = 7;
/// Plans listed at a time, and the height of one.
const PAGE: usize = 3;
const LINE: f32 = 24.0;
/// The buttons of listed plans that take place on a page.
const GO: HitId = 20;
/// Day cells use the one-based day in the displayed calendar.
const DAYS: HitId = 100;

pub struct Calendar {
    now: SYSTEMTIME,
    /// An actual date in the page, so changing calendars keeps the day in view.
    shown: Date,
    /// Optional day selected by clicking a date cell.
    selected: Option<Date>,
    first_day: Option<u32>,
    prefs: TimeConfig,
    plans: Plans,
    event_page: usize,
    zones: Vec<glaze_bars::config::Zone>,
    utc_ms: i64,
}

impl Calendar {
    pub fn new(cx: &mut Cx) -> Self {
        // SAFETY: a read-only clock query.
        let mut calendar = Self::at(unsafe { GetLocalTime() }, cx.look.first_day);
        calendar.zones = cx.bars.config().calendar.zones.clone();
        calendar
    }

    /// The calendar at `now` (tests use a fixed day).
    pub fn at(now: SYSTEMTIME, first_day: Option<u32>) -> Self {
        let today = today(&now);
        Self {
            now,
            shown: today,
            selected: None,
            first_day,
            prefs: clock::preferences(),
            plans: Plans::default(),
            event_page: 0,
            zones: vec![],
            utc_ms: glaze_bars::flyouts::index::epoch_ms() as i64,
        }
    }

    #[cfg(test)]
    pub fn with_zones(now: SYSTEMTIME, utc_ms: i64, zones: Vec<glaze_bars::config::Zone>) -> Self {
        let mut calendar = Self::at(now, Some(1));
        calendar.utc_ms = utc_ms;
        calendar.zones = zones;
        calendar
    }

    /// A connected calendar is only asked while a day is selected.
    pub fn refresh_calendar(&mut self, first_day: Option<u32>) -> bool {
        let prefs = clock::preferences();
        let mut changed = prefs != self.prefs || first_day != self.first_day;
        self.prefs = prefs;
        self.first_day = first_day;
        changed |= self.plans.sync(self.selected.is_some());
        changed
    }

    pub fn band_height(&self) -> f32 {
        let dual = self.prefs.hijri != Hijri::Off;
        let month = if dual { 342.0 } else { 276.0 };
        if self.selected.is_some() { month + 36.0 + LINE * PAGE as f32 } else { month }
    }

    /// `date` and its plans. As tall with none as with a page of them.
    fn agenda(&self, f: &mut Frame, area: Rect, date: Date) -> f32 {
        let c = f.theme.color;
        let key = date.key();
        let plans = self.plans.on(date);
        let first = self.event_page.min(plans.len().saturating_sub(1) / PAGE) * PAGE;
        let mut rows = Stack::column(area, 0.0);
        let mut title = rows.next(f.px(32.0));
        if plans.len() > PAGE {
            for (id, icon, label, enabled) in [
                (LATER, Icon::ChevronRight, "Later plans", first + PAGE < plans.len()),
                (EARLIER, Icon::ChevronLeft, "Earlier plans", first > 0),
            ] {
                let (button, rest) = title.take_right(f.px(26.0), f.px(2.0));
                header_button(f, id, button, icon, 24.0, label, false, enabled);
                title = rest;
            }
        }
        let mut label = time::date_label(date, false);
        if let Some(h) = clock::hijri_text(&self.prefs, date.year, date.month, date.day) {
            label.push_str(&format!(" · {h}"));
        }
        if self.prefs.hijri != Hijri::Off
            && f.text.measure(&label, &f.font(TextRole::Subheadline)).0 > title.width()
        {
            let h = clock::hijri_date(&self.prefs, date);
            label = format!("{key} · {}/{}/{}", h.day, h.month, h.year);
        }
        f.text_in(title, &label, TextRole::Subheadline, c.label, Align::Start);
        let mut lines = Stack::column(rows.next(f.px(LINE) * PAGE as f32), 0.0);
        if plans.is_empty() {
            f.text_in(lines.next(f.px(LINE)), self.plans.none(), TextRole::Callout, c.secondary, Align::Start);
        }
        for (plan, go) in plans.iter().skip(first).take(PAGE).zip(GO..) {
            plans::line(f, lines.next(f.px(LINE)), plan, &self.prefs, true, go);
        }
        area.top + rows.used()
    }

    /// The month grid and its title from the top of `area`, as the calendar and the
    /// notification center show it. The bottom of what it drew.
    pub fn month(&self, f: &mut Frame, area: Rect, buttons: bool) -> f32 {
        let c = f.theme.color;
        // The setting for every calendar wins over this flyout's older one in bars.json.
        let start = match (self.prefs.first_day, self.first_day) {
            (glaze_config::time::FirstDay::Auto, Some(day)) => day,
            _ => time::week_start_with(&self.prefs),
        };
        let grid = time::month_grid(&self.prefs, self.shown, start);
        let (name, year, subtitle) = time::month_titles(&self.prefs, self.shown);
        let title = if self.prefs.hijri == Hijri::Primary {
            format!("{name} {year}")
        } else {
            clock::format(
                &ClockConfig {
                    seconds: false,
                    format: Some("MMMM yyyy".into()),
                },
                &SYSTEMTIME {
                    wYear: self.shown.year as u16,
                    wMonth: self.shown.month as u16,
                    wDay: 1,
                    ..self.now
                },
            )
        };
        let (head, rest) = area.take_top(f.px(30.0), f.px(6.0));
        let mut label = head;
        if buttons {
            for (id, icon, name) in [
                (NEXT, Icon::ChevronRight, "Next month"),
                (PREVIOUS, Icon::ChevronLeft, "Previous month"),
            ] {
                let (button, left) = label.take_right(f.px(28.0), f.px(2.0));
                header_button(f, id, button, icon, 26.0, name, false, true);
                label = left;
            }
            if grid.month != time::month_start(&self.prefs, today(&self.now), 0) {
                let (w, _) = f.button_size("Today", false);
                let (button, left) = label.take_right(w, f.px(4.0));
                let button = button.place(w, f.px(26.0), Align::End, Align::Center);
                f.button(TODAY, button, "Today", None, ButtonKind::Plain, true);
                label = left;
            }
        }
        let role = if f.text.measure(&title, &f.font(TextRole::Title3)).0 <= label.width() {
            TextRole::Title3
        } else {
            TextRole::Callout
        };
        f.text_in(label, &title, role, c.label, Align::Start);
        let rest = if let Some(subtitle) = &subtitle {
            let (line, rest) = rest.take_top(f.px(18.0), f.px(2.0));
            f.text_in(line, subtitle, TextRole::Callout, c.secondary, Align::Start);
            rest
        } else {
            rest
        };

        // Centered weekday headers and circular day pills drawn directly on the kit.
        let today_date = today(&self.now);
        let weeks = self.prefs.week_numbers;
        let col_w = rest.width() / if weeks { 8.0 } else { 7.0 };
        let left = rest.left + if weeks { col_w } else { 0.0 };
        let head_h = f.px(24.0);
        let cell_h = f.px(if subtitle.is_some() { 40.0 } else { 32.0 });
        let weekdays: [String; 7] = std::array::from_fn(|i| {
            clock::format(
                &ClockConfig {
                    seconds: false,
                    format: Some("ddd".into()),
                },
                &SYSTEMTIME {
                    wYear: 2026,
                    wMonth: 2,
                    wDay: i as u16 + 1,
                    wDayOfWeek: i as u16,
                    ..Default::default()
                },
            )
        });
        for col in 0..7 {
            let cell = Rect::new(
                (left + col as f32 * col_w).round(),
                rest.top,
                col_w.round(),
                head_h,
            );
            f.text_in(
                cell,
                &weekdays[(col + start as usize) % 7],
                TextRole::Caption,
                c.tertiary,
                Align::Center,
            );
        }
        let days_top = rest.top + head_h;
        let rows = grid.cells.len() / 7;
        for (index, date) in grid.cells.iter().enumerate() {
            if weeks && index % 7 == 0 {
                let first = grid.cells[index..index + 7]
                    .iter()
                    .flatten()
                    .next()
                    .unwrap();
                let cell = Rect::new(
                    rest.left,
                    days_top + (index / 7) as f32 * cell_h,
                    col_w,
                    cell_h,
                );
                f.text_in(
                    cell,
                    &time::week_number(*first, start).to_string(),
                    TextRole::Caption,
                    c.tertiary,
                    Align::Center,
                );
            }
            let Some(date) = date else { continue };
            let col = index % 7;
            let row = index / 7;
            let cell = Rect::new(
                (left + col as f32 * col_w).round(),
                (days_top + row as f32 * cell_h).round(),
                col_w.round(),
                cell_h,
            );
            let (day, other) = time::day_numbers(&self.prefs, *date);
            let id = DAYS + day;
            let is_today = *date == today_date;
            let is_selected = self.selected == Some(*date) && !is_today;
            let d = (cell.width().min(cell.height()) - f.px(4.0)).max(f.px(22.0));
            let pill = if other.is_some() {
                cell.place(d, f.px(36.0), Align::Center, Align::Center)
            } else {
                cell.place(d, d, Align::Center, Align::Center)
            };
            let radius = f.control_radius(d);
            let bg = if is_today {
                c.accent
            } else if is_selected {
                c.accent_wash
            } else {
                glaze_ui::Rgba::TRANSPARENT
            };
            f.fill(pill, radius, bg);
            f.wash(id, pill, radius, true);
            let (role, ink) = if is_today {
                (TextRole::Headline, c.on_accent)
            } else if is_selected {
                (
                    TextRole::Headline,
                    if other.is_some() { c.label } else { c.accent },
                )
            } else {
                (TextRole::Callout, c.label)
            };
            if let Some(other) = other {
                let (top, bottom) = pill.take_top(f.px(18.0), 0.0);
                f.text_in(
                    top.offset(0.0, f.px(2.0)),
                    &day.to_string(),
                    role,
                    ink,
                    Align::Center,
                );
                f.text_in(
                    bottom.offset(0.0, -f.px(1.0)),
                    &other.to_string(),
                    TextRole::Caption,
                    if is_today { c.on_accent } else { c.secondary },
                    Align::Center,
                );
            } else {
                f.text_in(pill, &day.to_string(), role, ink, Align::Center);
            }
            let mut plans = self.plans.on(*date);
            let under = if other.is_some() {
                // The other calendar's number is there: one dot beside the day.
                plans.truncate(1);
                Rect::new(pill.right - f.px(9.0), pill.top + f.px(5.0), f.px(5.0), f.px(5.0))
            } else {
                Rect { top: pill.bottom - f.px(7.0), bottom: pill.bottom - f.px(2.0), ..pill }
            };
            plans::dots(f, under, &plans, is_today.then_some(c.on_accent));
            f.focus_ring(id, pill, radius);
            f.hit(
                id,
                cell,
                Role::Button,
                &date.key(),
                true,
                Some(is_today || is_selected),
            );
        }
        let bottom = days_top + rows as f32 * cell_h;
        if let Some(date) = self.selected {
            self.agenda(
                f,
                Rect {
                    top: bottom + f.px(4.0),
                    ..area
                },
                date,
            )
        } else {
            bottom
        }
    }

    /// Day ids follow the visible numbers. Events stay keyed by the real local date.
    pub fn page(&mut self, id: HitId) -> bool {
        if (DAYS + 1..=DAYS + 31).contains(&id) {
            let first = time::month_start(&self.prefs, self.shown, 0);
            let date = first.add_days(i64::from(id - DAYS - 1));
            if date >= time::month_start(&self.prefs, self.shown, 1) {
                return false;
            }
            self.selected = (self.selected != Some(date)).then_some(date);
            self.event_page = 0;
            return true;
        }
        match id {
            EARLIER => self.event_page = self.event_page.saturating_sub(1),
            LATER => self.event_page += 1,
            GO..DAYS => {
                let Some(date) = self.selected else { return false };
                let plans = self.plans.on(date);
                let first = self.event_page.min(plans.len().saturating_sub(1) / PAGE) * PAGE;
                let Some(plan) = plans.get(first + (id - GO) as usize) else { return false };
                agenda::go(plan.id, &date.key(), &plan.link);
            }
            PREVIOUS | NEXT | TODAY => {
                self.selected = None;
                self.shown = if id == TODAY {
                    today(&self.now)
                } else {
                    time::month_start(&self.prefs, self.shown, if id == NEXT { 1 } else { -1 })
                };
            }
            _ => return false,
        }
        true
    }

    pub fn wheel_page(&mut self, delta: i16) {
        self.page(if delta > 0 { PREVIOUS } else { NEXT });
    }

    /// Follows the clock: whether the minute changed, and the next minute's start.
    pub fn follow_clock(&mut self, now: Instant) -> (bool, Option<Instant>) {
        // SAFETY: a read-only clock query.
        let local = unsafe { GetLocalTime() };
        let changed = (local.wMinute, local.wHour, local.wDay)
            != (self.now.wMinute, self.now.wHour, self.now.wDay);
        self.now = local;
        self.utc_ms = glaze_bars::flyouts::index::epoch_ms() as i64;
        let left = 60_000 - (u64::from(local.wSecond) * 1000 + u64::from(local.wMilliseconds));
        (changed, Some(now + Duration::from_millis(left + 5)))
    }
}

impl Panel for Calendar {
    fn width(&self) -> f32 {
        if self.prefs.hijri != Hijri::Off || !clock::uses_24_hours_with(&self.prefs) {
            368.0
        } else {
            320.0
        }
    }

    fn refresh(&mut self, cx: &mut Cx) -> bool {
        self.refresh_calendar(cx.look.first_day)
    }

    fn view(&self, kit: &mut Kit) {
        let format = |pattern: &str| {
            clock::format(
                &ClockConfig {
                    seconds: false,
                    format: Some(pattern.into()),
                },
                &self.now,
            )
        };
        let weekday = format("dddd");
        let date = format("d MMMM yyyy");
        let time = clock::time_text(
            &self.prefs,
            self.now.wHour.into(),
            self.now.wMinute.into(),
            None,
        );
        let current = today(&self.now);
        let other = clock::hijri_text(&self.prefs, current.year, current.month, current.day);
        let zones: Vec<_> = self
            .zones
            .iter()
            .filter_map(|zone| {
                let label = zone.label.clone().unwrap_or_else(|| {
                    zone.zone
                        .rsplit('/')
                        .next()
                        .unwrap_or(&zone.zone)
                        .replace('_', " ")
                });
                let (time, detail) = zone_clock(&zone.zone, self.utc_ms, &self.now, &self.prefs)?;
                Some((label, time, detail))
            })
            .collect();
        kit.frame(|f, area| {
            let c = f.theme.color;
            let mut column = Stack::column(area, f.px(6.0));
            // Today: the weekday over the date, the time at the right.
            let head = column.next(f.line(TextRole::Callout) + f.line(TextRole::Title2));
            let role = if clock::uses_24_hours_with(&self.prefs) {
                TextRole::LargeTitle
            } else {
                TextRole::Title1
            };
            let style = f.font(role);
            let (w, _) = f.text.measure(&time, &style);
            let (clock, text) = head.take_right(w.ceil(), f.px(12.0));
            f.text_in(clock, &time, role, c.label, Align::End);
            let (top, bottom) = text.take_top(f.line(TextRole::Callout), 0.0);
            f.text_in(top, &weekday, TextRole::Callout, c.secondary, Align::Start);
            let date_role = if f.text.measure(&date, &f.font(TextRole::Title2)).0 > bottom.width() {
                TextRole::Headline
            } else {
                TextRole::Title2
            };
            f.text_in(bottom, &date, date_role, c.label, Align::Start);
            if let Some(other) = &other {
                f.text_in(
                    column.next(f.line(TextRole::Callout)),
                    other,
                    TextRole::Callout,
                    c.secondary,
                    Align::Start,
                );
            }
            let line = column.next(f.px(9.0));
            f.separator(line.left, line.right, line.top + f.px(4.0));
            let bottom = self.month(f, column.rest(), true);
            column.next(bottom - column.rest().top);
            // Other clocks, one card with subtle hairline dividers.
            if !zones.is_empty() {
                column.space(f.px(4.0));
                let row = f.px(f.theme.metrics.row);
                let pad = f.px(f.theme.metrics.pad);
                let card = column.next(zones.len() as f32 * row + pad);
                let inner = f.card(card).inflate(pad / 2.0);
                let mut rows = Stack::column(
                    Rect {
                        top: card.top + pad / 2.0,
                        ..inner
                    },
                    0.0,
                );
                for (idx, (label, time, detail)) in zones.iter().enumerate() {
                    let r = rows.next(row);
                    if idx > 0 {
                        row_separator(f, inner, r.top);
                    }
                    let style = f.font(TextRole::Title1);
                    let (w, _) = f.text.measure(time, &style);
                    let (clock, text) = r.take_right(w.ceil(), f.px(12.0));
                    f.text_in(clock, time, TextRole::Title1, c.label, Align::End);
                    let (top, bottom) = text
                        .inflate(-f.px(4.0))
                        .take_top(f.line(TextRole::Headline), 0.0);
                    f.text_in(top, label, TextRole::Headline, c.label, Align::Start);
                    f.text_in(
                        bottom,
                        detail,
                        TextRole::Footnote,
                        c.secondary,
                        Align::Start,
                    );
                }
            }
            footer(f, &mut column, OUTLOOK, "Calendar");
            link(f, &mut column, SETTINGS, "Date & time settings");
            area.top + column.used()
        });
    }

    fn activate(&mut self, id: HitId, _: &mut Cx) -> Effect {
        if self.page(id) {
            return Effect::Redraw;
        }
        if id == SETTINGS {
            system::open("ms-settings:dateandtime".into());
            return Effect::Close;
        }
        if id == OUTLOOK {
            system::open("outlookcal:".into());
            return Effect::Close;
        }
        Effect::None
    }

    fn wheel(&mut self, _: Option<HitId>, delta: i16, _: &mut Cx) -> Effect {
        self.wheel_page(delta);
        Effect::Redraw
    }

    fn tick(&mut self, now: Instant, _: &mut Cx) -> (bool, Option<Instant>) {
        self.follow_clock(now)
    }
}

pub fn today(now: &SYSTEMTIME) -> Date {
    Date::new(
        i32::from(now.wYear),
        u32::from(now.wMonth),
        u32::from(now.wDay),
    )
    .unwrap_or(Date {
        year: 2026,
        month: 1,
        day: 1,
    })
}

/// Converts one instant through Windows' IANA database, including DST and fractional offsets.
fn zone_clock(
    zone: &str,
    utc_ms: i64,
    local: &SYSTEMTIME,
    prefs: &TimeConfig,
) -> Option<(String, String)> {
    let stamp = crate::widgets::time::Stamp::at(utc_ms).zone(zone)?;
    let (date, hour, minute) = (stamp.date, stamp.hour, stamp.minute);
    let offset = (date.ordinal() - today(local).ordinal()) * 1440 + i64::from(hour * 60 + minute)
        - i64::from(local.wHour * 60 + local.wMinute);
    let time = clock::time_text(prefs, hour, minute, None);
    let sign = if offset < 0 { "−" } else { "+" };
    let detail = format!(
        "{} · {sign}{}:{:02}",
        ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][date.weekday() as usize],
        offset.abs() / 60,
        offset.abs() % 60
    );
    Some((time, detail))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn utc(year: u16, month: u16, day: u16, hour: u16, minute: u16) -> (SYSTEMTIME, i64) {
        let local = SYSTEMTIME {
            wYear: year,
            wMonth: month,
            wDay: day,
            wHour: hour,
            wMinute: minute,
            ..Default::default()
        };
        let ms = today(&local).ordinal() * 86_400_000 + i64::from(hour * 60 + minute) * 60_000;
        (local, ms)
    }
    #[test]
    fn extra_clocks_follow_dst_fractional_offsets_and_date_rollover() {
        let prefs = TimeConfig {
            hours: glaze_config::time::Hours::TwentyFour,
            ..Default::default()
        };
        let (local, ms) = utc(2026, 6, 1, 12, 0);
        assert_eq!(
            zone_clock("America/New_York", ms, &local, &prefs)
                .unwrap()
                .0,
            "08:00"
        );
        let (local, ms) = utc(2026, 11, 4, 9, 41);
        let (time, detail) = zone_clock("America/New_York", ms, &local, &prefs).unwrap();
        assert_eq!(time, "04:41");
        assert!(detail.ends_with("5:00"));
        let (time, detail) = zone_clock("Asia/Kathmandu", ms, &local, &prefs).unwrap();
        assert_eq!(time, "15:26");
        assert!(detail.ends_with("+5:45"));
        let (local, ms) = utc(2026, 11, 4, 23, 30);
        assert_eq!(
            zone_clock("Asia/Tokyo", ms, &local, &prefs).unwrap(),
            ("08:30".into(), "Thu · +9:00".into())
        );
        assert!(zone_clock("Not/AZone", ms, &local, &prefs).is_none());
    }

    #[test]
    fn dual_calendar_goldens() {
        use super::super::{
            build,
            look::{Look, fixed_system},
        };
        use glaze_bars::style::Scheme;
        let mut ui = glaze_ui::Ui::new().unwrap();
        let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/flyouts");
        for (mode, name, scale) in [
            (Hijri::Beside, "beside", 1.0),
            (Hijri::Primary, "primary", 1.5),
        ] {
            let (mut now, _) = utc(2026, 2, 18, 14, 5);
            now.wDayOfWeek = 3;
            let mut panel = Calendar::at(now, Some(1));
            panel.prefs = TimeConfig {
                hours: glaze_config::time::Hours::Twelve,
                hijri: mode,
                week_numbers: true,
                ..Default::default()
            };
            assert!(panel.page(DAYS + if mode == Hijri::Primary { 12 } else { 19 }));
            let key = panel.selected.unwrap().key();
            assert_eq!(
                key,
                if mode == Hijri::Primary {
                    "2026-03-01"
                } else {
                    "2026-02-19"
                }
            );
            let mut events = vec![serde_json::json!({"date": key, "title": "Design review", "time": "14:30"})];
            if mode == Hijri::Primary {
                for (title, time) in [
                    ("Afternoon walk", "16:00"),
                    ("Dinner with friends at the restaurant by the museum", "18:30"),
                    ("Call home", "21:00"),
                ] {
                    events.push(serde_json::json!({"date": key, "title": title, "time": time}));
                }
            }
            panel.plans = Plans::connected(events);
            for (scheme, suffix) in [(Scheme::Dark, "dark"), (Scheme::Light, "light")] {
                let look = Look::resolve(
                    &glaze_bars::style::Look {
                        scheme: Some(scheme),
                        ..Default::default()
                    },
                    &glaze_theme::Appearance::default(),
                    &fixed_system(),
                );
                let (list, size) = build(
                    &panel,
                    &mut ui.text,
                    &look,
                    scale,
                    1400.0,
                    (None, None, None),
                    false,
                );
                let image = glaze_ui::render(&mut ui, &list, size.0, size.1).unwrap();
                glaze_ui::golden::check(
                    &image,
                    &golden.join(format!("calendar-{name}-{suffix}.png")),
                )
                .unwrap();
            }
            panel.page(NEXT);
            assert!(panel.selected.is_none());
            panel.page(PREVIOUS);
            assert_eq!(
                time::month_start(&panel.prefs, panel.shown, 0),
                time::month_start(&panel.prefs, today(&now), 0)
            );
        }
    }
}
