//! The calendar. By its box, as the web calendar picked its mode: a **tile** (the weekday, the
//! date large, the next event), a **week strip**, the **month** with the selected day's events
//! under it when tall, or the **agenda** of what is coming. Today is the one filled disc.
use super::{
    CANCEL, Ctx, DAY_CLOSE, DELETE_TASK, EDIT_TASK, EVENT_COLOR, EVENT_COLORS, EVENT_DATE, EVENT_DAY_BACK, EVENT_DELETE,
    EVENT_DAY_ON, EVENT_EARLIER, EVENT_LATER, EVENT_TIME, EVENT_TITLE, ITEM, NEXT, PREVIOUS, PRIMARY, TODAY,
    field_before,
};
use crate::widgets::model::{EventDraft, EventPart, Model};
use crate::widgets::time;
use glaze_bars::clock;
use glaze_config::time::Hijri;
use glaze_ui::calendar::{Date, MONTHS, WEEKDAYS};
use glaze_ui::icons::Icon;
use glaze_ui::{Align, ButtonKind, Rect, Rgba, Role, TextRole};
use serde_json::Value;

pub fn event_color(index: usize) -> Rgba {
    Rgba::rgb8(EVENT_COLORS[index % EVENT_COLORS.len()], 1.0)
}

/// Imported calendars keep their provider colour; local events use the picker palette.
pub fn source_color(event: &Value) -> Rgba {
    if let Some(rgb) = event["calendarColor"].as_array().filter(|v| v.len() == 3)
        && let (Some(r), Some(g), Some(b)) = (rgb[0].as_u64(), rgb[1].as_u64(), rgb[2].as_u64()) {
        return Rgba::rgb8([r.min(255) as u8, g.min(255) as u8, b.min(255) as u8], 1.0);
    }
    event_color(event["color"].as_u64().unwrap_or(0) as usize)
}

/// Events on `date`, with their indices.
fn on(m: &Model, date: Date) -> Vec<(usize, &Value)> {
    let key = date.key();
    crate::integrations::calendar::events(m)
        .filter(|(_, e)| e["date"].as_str() == Some(key.as_str()))
        .collect()
}

pub fn draw(c: &mut Ctx, r: Rect) {
    if c.m.event_draft.is_some() {
        editor(c, r);
        return;
    }
    if c.m.day_open {
        return one_day(c, r);
    }
    c.m.day_listed.set(true);
    let s = c.s();
    let (w, h) = (c.rect.width() / s, c.rect.height() / s);
    let variant = c.m.str("variant", "month");
    let dual = clock::preferences().hijri != Hijri::Off;
    if dual && (r.height() < c.px(50.0) || r.width() < c.px(148.0)) {
        return tile(c, r);
    }
    if w < 130.0 || h < 70.0 {
        return tile(c, r);
    }
    match variant.as_str() {
        "agenda" if h < 130.0 => tile(c, r),
        "agenda" => agenda(c, r),
        "strip" => strip(c, r),
        _ if dual && r.height() < c.px(224.0) => strip(c, r),
        _ if h < 170.0 && w < 240.0 => tile(c, r),
        _ if h < 170.0 => strip(c, r),
        _ => month(c, r),
    }
}

/// Month and year, paging controls and the other calendar’s month span. Returns the height.
fn header(c: &mut Ctx, r: Rect, title_month: Date, strip: bool) -> f32 {
    let color = c.color();
    let s = c.s();
    let size = (c.rect.width().min(c.rect.height()) / s * 0.064).clamp(13.0, 19.0);
    let button = (size * 1.8 * s).round();
    let row = Rect::new(r.left, r.top, r.width(), button);
    let (controls, title) = row.take_right(button * 3.0, c.px(4.0));
    for (i, (id, icon, label)) in [
        (PRIMARY, Icon::Add, "Add event for selected day"),
        (if strip { time::PREVIOUS_WEEK } else { PREVIOUS }, Icon::ChevronLeft, "Previous"),
        (if strip { time::NEXT_WEEK } else { NEXT }, Icon::ChevronRight, "Next"),
    ]
    .into_iter()
    .enumerate()
    {
        let at = Rect::new(controls.left + i as f32 * button, row.top, button, button);
        c.f.icon_button(id, at, icon, button / s, label, false);
    }
    let prefs = clock::preferences();
    let (name, year, subtitle) = time::month_titles(&prefs, title_month);
    let strong = c.display(size, 650);
    let plain = c.display(size, 400);
    let room = title.width();
    let full = c.f.text.measure(name, &strong).0;
    let year = year.to_string();
    let year_w = c.f.text.measure(&year, &plain).0;
    let compact = if prefs.hijri == Hijri::Primary {
        format!("{}/{}", clock::hijri_date(&prefs, title_month).month, year)
    } else { name[..3].to_owned() };
    let name = if full <= room { name } else { &compact };
    let name_w = c.f.text.measure(name, &strong).0;
    c.f.wash(TODAY, Rect::new(title.left - c.px(6.0), title.top, name_w + c.px(12.0), title.height()), button / 2.0, true);
    c.styled(title, name, &strong, color.label, Align::Start, Align::Center);
    let gap = c.px(6.0);
    if !name.contains('/') && name_w + gap + year_w <= room && c.rect.width() > c.px(170.0) {
        let at = Rect { left: title.left + name_w + gap, ..title };
        c.styled(at, &year, &plain, color.secondary, Align::Start, Align::Center);
    }
    c.hit(TODAY, Rect { right: title.left + name_w + gap, ..title }, Role::Button, "Return to today");
    if let Some(subtitle) = subtitle {
        let line = c.f.line(TextRole::Caption);
        let at = Rect::new(r.left, row.bottom, r.width(), line);
        if c.measure(&subtitle, TextRole::Caption).0 <= at.width() {
            c.text(at, &subtitle, TextRole::Caption, color.secondary, Align::Start);
        } else {
            let first = time::month_start(&prefs, title_month, 0);
            let last = time::month_start(&prefs, title_month, 1).add_days(-1);
            let month = |d: Date| if prefs.hijri == Hijri::Primary { d.month } else { clock::hijri_date(&prefs, d).month };
            let span = format!("Months {} – {}", month(first), month(last));
            c.text(at, &span, TextRole::Caption, color.secondary, Align::Start);
        }
        return button + line;
    }
    button
}

/// A day: its number on the disc (filled today, a card when selected), a dot per event colour
/// under the number. The cell is the click target; the wash is the disc.
fn day(c: &mut Ctx, cell: Rect, date: Date, size: f32, muted: bool, id: u32) {
    let color = c.color();
    let s = c.s();
    let is_today = date == c.now.date;
    let d = (size * 1.95 * s).min(cell.width()).min(cell.height()).floor();
    let (day, other) = time::day_numbers(&clock::preferences(), date);
    let disc = if other.is_some() {
        cell.place(cell.width().min(c.px(38.0)) - s, cell.height().min(c.px(44.0)) - s, Align::Center, Align::Center)
    } else { cell.place(d, d, Align::Center, Align::Center) };
    if is_today {
        c.f.fill(disc, d / 2.0, color.accent);
    } else if date == c.m.selected {
        c.f.fill(disc, d / 2.0, color.fill);
    }
    c.f.wash(id, disc, d / 2.0, true);
    c.f.focus_ring(id, disc, d / 2.0);
    c.f.hit(id, cell, Role::Button, &date.key(), true, Some(date == c.m.selected));
    let dots: Vec<_> = on(c.m, date)
        .iter()
        .map(|(_, e)| source_color(e))
        .take(3)
        .collect();
    let weekend = matches!(date.weekday(), 0 | 6);
    let ink = if is_today {
        color.on_accent
    } else if muted {
        color.tertiary
    } else if weekend {
        color.secondary
    } else {
        color.label
    };
    if let Some(other) = other {
        // Six-row months need the full height for the two lines. Keep event dots
        // in the side margin where they cannot touch either date.
        let (a, b) = disc.take_top((disc.height() * 0.54).round(), 0.0);
        let large = c.display((a.height() / s * 0.84).clamp(11.0, 16.0), 650);
        let small = c.display((b.height() / s * 0.82).clamp(10.0, 12.0), 500);
        c.styled(a.offset(0.0, s), &day.to_string(), &large, ink, Align::Center, Align::Center);
        c.styled(b.offset(0.0, -s), &other.to_string(), &small, if is_today { color.on_accent } else { color.secondary }, Align::Center, Align::Center);
        let dot = c.px(3.0);
        let count = if disc.width() < c.px(24.0) { dots.len().min(1) } else { dots.len() };
        for (i, tint) in dots.iter().take(count).enumerate() {
            let y = disc.center().y + (i as f32 - (count as f32 - 1.0) / 2.0) * c.px(5.0);
            let at = Rect::new(disc.right - dot - s, y - dot / 2.0, dot, dot);
            c.f.fill(at, dot / 2.0, if is_today { color.on_accent } else { *tint });
        }
        return;
    }
    let style = c.display(size, if is_today { 700 } else { 500 });
    let lift = if dots.is_empty() { 0.0 } else { (size * 0.1 * s).round() };
    c.styled(disc.offset(0.0, -lift), &date.day.to_string(), &style, ink, Align::Center, Align::Center);
    let dot = (size * 0.28 * s).max(c.px(3.0)).round();
    let step = dot + (size * 0.2 * s).round();
    let y = (disc.bottom - dot - (d * 0.14)).round();
    for (i, tint) in dots.iter().enumerate() {
        let x = disc.center().x + (i as f32 - (dots.len() as f32 - 1.0) / 2.0) * step - dot / 2.0;
        let ink = if is_today { color.on_accent } else { *tint };
        c.f.fill(Rect::new(x.round(), y, dot, dot), dot / 2.0, ink);
    }
}

/// Weekday initials (or short names when wide) along a row.
fn weekday_name(d: u32, wide: bool) -> String {
    let name = WEEKDAYS[d as usize % 7];
    if wide {
        name.to_uppercase()
    } else {
        name[..1].to_owned()
    }
}

fn month(c: &mut Ctx, r: Rect) {
    let color = c.color();
    let s = c.s();
    let head = header(c, r, c.m.month, false);
    let (_, rest) = r.take_top(head, c.px(6.0));
    let start = crate::widgets::calendar_start(c.m);
    // The selected day's events under the grid when the widget is tall.
    let events = on(c.m, c.m.selected);
    let prefs = clock::preferences();
    let month = time::month_grid(&prefs, c.m.month, start);
    let rows = month.cells.len() / 7;
    let detail = if prefs.hijri != Hijri::Off {
        let room = rest.height() - (rows as f32 + 0.75) * c.px(30.0) - c.px(8.0);
        let content = c.px(30.0) * events.len().clamp(1, 3) as f32;
        if room >= c.px(32.0) { room.min(content) } else { 0.0 }
    } else if c.rect.height() >= c.px(340.0) {
        c.px(112.0)
    } else {
        0.0
    };
    let (grid, list) = if detail > 0.0 {
        let (list, grid) = rest.take_bottom(detail, c.px(8.0));
        (grid, Some(list))
    } else {
        (rest, None)
    };
    let weeks = prefs.week_numbers || c.m.flag("weekNumbers", false);
    let cols = if weeks { 8 } else { 7 };
    let col_w = grid.width() / cols as f32;
    let row_h = grid.height() / (rows as f32 + 0.75);
    let size = (col_w * 0.36).min(row_h * 0.5) / s;
    let size = size.clamp(10.0, 19.0);
    let wide = col_w / s > 34.0;
    let head_h = (row_h * 0.75).round();
    let left = grid.left + if weeks { col_w } else { 0.0 };
    let caps = c.display((size * 0.62).max(9.0), 600);
    for col in 0..7u32 {
        let at = Rect::new(left + col as f32 * col_w, grid.top, col_w, head_h);
        c.styled(at, &weekday_name(col + start, wide), &caps, color.tertiary, Align::Center, Align::Center);
    }
    for (index, date) in month.cells.iter().enumerate() {
        let row = index / 7;
        let top = grid.top + head_h + row as f32 * row_h;
        if weeks && index % 7 == 0 {
            let first = month.cells[index..index + 7].iter().flatten().next();
            if let Some(first) = first {
                let at = Rect::new(grid.left, top, col_w, row_h);
                let style = c.display((size * 0.62).max(9.0), 500);
                c.styled(at, &time::week_number(*first, start).to_string(), &style, color.tertiary, Align::Center, Align::Center);
            }
        }
        let Some(date) = date else { continue };
        let cell = Rect::new(left + (index % 7) as f32 * col_w, top, col_w, row_h);
        let id = ITEM + (date.ordinal() - month.month.ordinal()) as u32 + 1;
        day(c, cell, *date, size, false, id);
    }
    c.m.day_listed.set(list.is_some());
    if let Some(list) = list {
        day_events(c, list, &events);
    }
}

/// The chosen day's events, where the month leaves them no room.
fn one_day(c: &mut Ctx, r: Rect) {
    let color = c.color();
    let button = c.px(28.0);
    let (row, list) = r.take_top(button, c.px(6.0));
    let (back, rest) = row.take_left(button, c.px(6.0));
    let (add, title) = rest.take_right(button, c.px(6.0));
    c.f.icon_button(DAY_CLOSE, back, Icon::ChevronLeft, 28.0, "Back to the month", false);
    c.f.icon_button(PRIMARY, add, Icon::Add, 28.0, "Add event for selected day", false);
    let style = c.f.font(TextRole::Headline);
    let day = c.m.selected;
    let label = if clock::preferences().hijri == Hijri::Off { time::day_label(day) } else { dual_label(c, day, title.width(), &style) };
    c.styled(title, &label, &style, color.label, Align::Start, Align::Center);
    let events = on(c.m, day);
    day_events(c, list, &events);
}

/// A week: the weekday over each day's number; the selected day's events under it when tall.
fn strip(c: &mut Ctx, r: Rect) {
    let color = c.color();
    let s = c.s();
    let prefs = clock::preferences();
    let dual = prefs.hijri != Hijri::Off;
    let show_header = if dual { r.height() >= c.px(108.0) } else { c.rect.height() > c.px(100.0) };
    let rest = if show_header {
        let head = header(c, r, c.m.selected, true);
        r.take_top(head, c.px(4.0)).1
    } else {
        r
    };
    let start = crate::widgets::calendar_start(c.m);
    let first = c
        .m
        .selected
        .add_days(-i64::from((c.m.selected.weekday() + 7 - start) % 7));
    let weeks = prefs.week_numbers || c.m.flag("weekNumbers", false);
    let col_w = rest.width() / if weeks { 8.0 } else { 7.0 };
    let size = (col_w * 0.4 / s).clamp(14.0, 30.0);
    let caps = c.display((size * 0.42).max(9.0), 600);
    let cap_h = (caps.size * 1.5).round();
    let row_h = if dual { c.px(44.0) } else { (size * 2.1 * s).round() }.min(rest.height() - cap_h);
    let detail = c.rect.height() >= c.px(160.0) && rest.height() - cap_h - row_h > c.px(30.0);
    let top = if detail {
        rest.top
    } else {
        rest.top + ((rest.height() - cap_h - row_h) / 2.0).max(0.0).round()
    };
    if weeks {
        let cell = Rect::new(rest.left, top + cap_h, col_w, row_h);
        c.styled(cell, &time::week_number(first, start).to_string(), &caps, color.tertiary, Align::Center, Align::Center);
    }
    for i in 0..7 {
        let date = first.add_days(i);
        let x = rest.left + (i + i64::from(weeks)) as f32 * col_w;
        c.styled(
            Rect::new(x, top, col_w, cap_h),
            &weekday_name(date.weekday(), col_w / s > 30.0),
            &caps,
            color.tertiary,
            Align::Center,
            Align::Center,
        );
        let muted = time::month_start(&prefs, date, 0) != time::month_start(&prefs, c.m.selected, 0);
        day(c, Rect::new(x, top + cap_h, col_w, row_h), date, size, muted, time::WEEK_DAY + i as u32);
    }
    c.m.day_listed.set(detail);
    if detail {
        let list = Rect {
            top: top + cap_h + row_h + c.px(8.0),
            ..rest
        };
        let events = on(c.m, c.m.selected);
        day_events(c, list, &events);
    }
}

/// The selected day's events (or a quiet line), scrolling when there are many.
fn day_events(c: &mut Ctx, r: Rect, events: &[(usize, &Value)]) {
    let color = c.color();
    if events.is_empty() {
        c.text(
            Rect::new(r.left, r.top, r.width(), c.f.line(TextRole::Callout)),
            "Nothing planned",
            TextRole::Callout,
            color.tertiary,
            Align::Start,
        );
        return;
    }
    let row = c.px(30.0);
    c.scroll(r, events.len() as f32 * row, |c, top| {
        for (i, (index, event)) in events.iter().enumerate() {
            event_row(c, Rect::new(r.left, top + i as f32 * row, r.width(), row), *index, event, None);
        }
    });
}

/// An event: its colour dot, time, title, and a delete button that shows on hover.
fn event_row(c: &mut Ctx, row: Rect, index: usize, event: &Value, date: Option<&str>) {
    let color = c.color();
    let read_only=event["readOnly"]==true;
    let edit = EDIT_TASK + index as u32;
    let delete = DELETE_TASK + index as u32;
    let radius = c.px(8.0);
    let hovered = matches!(c.m.hover, Some(h) if h == edit || h == delete);
    let (del, main) = if read_only{(Rect::default(),row)}else{row.take_right(row.height(), 0.0)};
    if !read_only{c.control(edit, main, radius, Role::Button, "Edit event", None);}
    let inner = main.inset(glaze_ui::Insets::xy(c.px(6.0), 0.0));
    let (dot, rest) = inner.take_left(c.px(7.0), c.px(8.0));
    let tint = source_color(event);
    let d = c.px(7.0);
    c.f.fill(dot.place(d, d, Align::Center, Align::Center), d / 2.0, tint);
    let formatted = event["time"].as_str().filter(|t| !t.is_empty()).map(time::display_event_time);
    let time = formatted.as_deref();
    let when = match (date, time) {
        (Some(date), Some(time)) => format!("{date} {time}"),
        (Some(date), None) => date.to_owned(),
        (None, Some(time)) => time.to_owned(),
        (None, None) => "All day".to_owned(),
    };
    let when_w = c.measure(&when, TextRole::Footnote).0.max(c.px(38.0));
    let (when_box, title) = rest.take_left(when_w, c.px(8.0));
    c.text(when_box, &when, TextRole::Footnote, if time.is_some() { color.secondary } else { color.tertiary }, Align::Start);
    crate::integrations::calendar::event_title(&mut c.f, title, event);
    if read_only{return;}
    // The delete button is always in the list; its glyph shows only while the row is hovered.
    let d = row.height() - c.px(6.0);
    let at = del.place(d, d, Align::Center, Align::Center);
    c.control(delete, at, d / 2.0, Role::Button, "Delete event", None);
    c.icon(at, Icon::Close, 12.0, if hovered { color.secondary } else { Rgba::TRANSPARENT });
}

fn dual_label(c: &mut Ctx, date: Date, width: f32, style: &glaze_ui::TextStyle) -> String {
    let prefs = clock::preferences();
    let gregorian = format!("{} {}", date.day, MONTHS[date.month as usize - 1]);
    let Some(h) = clock::hijri_text(&prefs, date.year, date.month, date.day) else { return gregorian };
    let both = if prefs.hijri == Hijri::Primary { format!("{h} · {gregorian}") } else { format!("{gregorian} · {h}") };
    if c.f.text.measure(&both, style).0 <= width { return both; }
    let h = clock::hijri_date(&prefs, date);
    if prefs.hijri == Hijri::Primary { format!("{}/{} · {}/{}", h.day, h.month, date.day, date.month) }
    else { format!("{}/{} · {}/{}", date.day, date.month, h.day, h.month) }
}

/// Upcoming events grouped by day, under today's weekday and date and an add button.
fn agenda(c: &mut Ctx, r: Rect) {
    let color = c.color();
    let s = c.s();
    let now = c.now;
    let size = (c.rect.width().min(c.rect.height()) / s * 0.064).clamp(13.0, 19.0);
    let big = c.display(size * 1.3, 650);
    let small = c.display(size * 0.82, 400);
    let (a, b) = ((big.size * 1.2).round(), (small.size * 1.35).round());
    let (head, rest) = r.take_top(a + b, c.px(10.0));
    let add = (size * 2.0 * s).round();
    let (button, title) = head.take_right(add, c.px(8.0));
    c.f.icon_button(PRIMARY, button.place(add, add, Align::Center, Align::Center), Icon::Add, add / s, "Add event", true);
    c.styled(Rect::new(title.left, title.top, title.width(), a), super::clock::long_weekday(now.date), &big, color.label, Align::Start, Align::Center);
    let date = dual_label(c, now.date, title.width(), &small);
    c.styled(Rect::new(title.left, title.top + a, title.width(), b), &date, &small, color.secondary, Align::Start, Align::Center);
    c.hit(TODAY, title, Role::Button, "Return to today");
    let today = now.date.key();
    let mut events: Vec<_> = crate::integrations::calendar::events(c.m)
        .filter(|(_, e)| e["date"].as_str().is_some_and(|d| d >= today.as_str()))
        .collect();
    events.sort_by_key(|(_, e)| format!("{} {}", e["date"], e["time"]));
    if events.is_empty() {
        c.empty(rest, Some(Icon::Calendar), "Nothing planned", Some("Add an event with the plus."));
        return;
    }
    let row = c.px(30.0);
    let heading = c.f.line(TextRole::Caption) + c.px(8.0);
    let mut height = 0.0;
    let mut last = "";
    for (_, e) in &events {
        let d = e["date"].as_str().unwrap_or("");
        if d != last {
            height += heading;
            last = d;
        }
        height += row;
    }
    c.scroll(rest, height, |c, top| {
        let mut y = top;
        let mut last = "";
        for (index, e) in &events {
            let d = e["date"].as_str().unwrap_or("");
            if d != last {
                let label = match Date::parse(d).map(|d| d.ordinal() - now.date.ordinal()) {
                    Some(0) => "TODAY".to_owned(),
                    Some(1) => "TOMORROW".to_owned(),
                    _ => Date::parse(d)
                        .map(|d| if clock::preferences().hijri == Hijri::Off {
                            time::date_label(d, false).to_uppercase()
                        } else {
                            let style = c.f.font(TextRole::Caption);
                            dual_label(c, d, rest.width() - c.px(6.0), &style)
                        })
                        .unwrap_or_default(),
                };
                c.text(
                    Rect::new(rest.left + c.px(6.0), y + c.px(4.0), rest.width(), heading - c.px(4.0)),
                    &label,
                    TextRole::Caption,
                    color.tertiary,
                    Align::Start,
                );
                y += heading;
                last = d;
            }
            event_row(c, Rect::new(rest.left, y, rest.width(), row), *index, e, None);
            y += row;
        }
    });
}

/// The small calendar: the weekday in the accent over today's date, large; the month and the
/// next event under it (or beside it in a wide tile).
fn tile(c: &mut Ctx, r: Rect) {
    let color = c.color();
    let s = c.s();
    let now = c.now;
    let (w, h) = (c.rect.width() / s, c.rect.height() / s);
    let prefs = clock::preferences();
    if let (day, Some(other)) = time::day_numbers(&prefs, now.date) {
        let number = c.display((r.height() / s * 0.72).min(r.width() / s * 0.3).clamp(14.0, 54.0), 600);
        let width = c.f.text.measure(&day.to_string(), &number).0.ceil();
        let (at, text) = r.take_left(width, c.px(8.0));
        c.styled(at, &day.to_string(), &number, color.label, Align::Start, Align::Center);
        let style = c.f.font(TextRole::Caption);
        let h = clock::hijri_date(&prefs, now.date);
        let (primary, secondary, month) = if prefs.hijri == Hijri::Primary {
            (clock::month_name(h), MONTHS[now.date.month as usize - 1], now.date.month)
        } else {
            (MONTHS[now.date.month as usize - 1], clock::month_name(h), h.month)
        };
        let label = format!("{other} {secondary}");
        let label = if c.f.text.measure(&label, &style).0 <= text.width() {
            label
        } else { format!("{other}/{month}") };
        let top_label = if c.f.text.measure(primary, &style).0 <= text.width() {
            primary
        } else { WEEKDAYS[now.date.weekday() as usize] };
        let (top, bottom) = text.take_top(text.height() / 2.0, 0.0);
        c.styled(top, top_label, &style, color.accent, Align::Start, Align::End);
        c.styled(bottom, &label, &style, color.secondary, Align::Start, Align::Start);
        c.hit(TODAY, r, Role::Button, "Return to today");
        return;
    }
    let wide = w >= h * 1.5;
    let weekday = if w <= 170.0 {
        WEEKDAYS[now.date.weekday() as usize].to_uppercase()
    } else {
        super::clock::long_weekday(now.date).to_uppercase()
    };
    let size = if wide {
        (h * 0.7).min(w * 0.24).clamp(40.0, 80.0)
    } else {
        (h * 0.46).min(w * 0.4).clamp(34.0, 72.0)
    }
    // The numeral's line always fits the body (short wide tiles on a fine grid).
    .min(r.height() / s * 0.78)
    .max(20.0);
    let number = c.display(size, 500);
    let number = glaze_ui::TextStyle {
        tracking: -0.04 * number.size,
        ..number
    };
    let caps = c.f.font(TextRole::Subheadline);
    let next = crate::integrations::calendar::events(c.m).map(|(_,event)|event)
        .filter(|e| e["date"].as_str().is_some_and(|d| d >= now.date.key().as_str()))
        .min_by_key(|e| format!("{} {}", e["date"], e["time"]));
    c.hit(TODAY, r, Role::Button, "Return to today");
    let month = MONTHS[now.date.month as usize - 1];
    let day = now.date.day.to_string();
    if wide {
        let num_w = c.f.text.measure(&day, &number).0;
        let (num_box, words) = r.take_left(num_w + 2.0, c.px(14.0));
        c.styled(num_box, &day, &number, color.label, Align::Start, Align::Center);
        let lines = [c.f.line(TextRole::Subheadline), c.f.line(TextRole::Headline), c.f.line(TextRole::Footnote)];
        let shown = if next.is_some() && h >= 80.0 { 3 } else { 2 };
        let total: f32 = lines[..shown].iter().sum();
        let mut y = words.top + ((words.height() - total) / 2.0).round();
        c.styled(Rect::new(words.left, y, words.width(), lines[0]), &weekday, &caps, color.accent, Align::Start, Align::Center);
        y += lines[0];
        c.text(Rect::new(words.left, y, words.width(), lines[1]), month, TextRole::Headline, color.secondary, Align::Start);
        y += lines[1];
        if shown == 3 && let Some(e) = next {
            next_event(c, Rect::new(words.left, y, words.width(), lines[2]), e);
        }
        return;
    }
    let cap_h = c.f.line(TextRole::Subheadline);
    let num_h = (number.size * 1.05).round();
    let month_h = c.f.line(TextRole::Headline);
    c.styled(Rect::new(r.left, r.top, r.width(), cap_h), &weekday, &caps, color.accent, Align::Start, Align::Center);
    c.styled(Rect::new(r.left, r.top + cap_h, r.width(), num_h), &day, &number, color.label, Align::Start, Align::Center);
    let below = r.top + cap_h + num_h;
    if below + month_h <= r.bottom + c.px(2.0) {
        c.text(Rect::new(r.left, below, r.width(), month_h), month, TextRole::Headline, color.secondary, Align::Start);
    }
    let foot = c.f.line(TextRole::Footnote);
    if let Some(e) = next
        && below + month_h + foot <= r.bottom
    {
        next_event(c, Rect::new(r.left, r.bottom - foot, r.width(), foot), e);
    }
}

/// "● 09:30 Dentist" in a line.
fn next_event(c: &mut Ctx, r: Rect, e: &Value) {
    let color = c.color();
    let d = c.px(7.0);
    let (dot, rest) = r.take_left(d, c.px(6.0));
    c.f.fill(dot.place(d, d, Align::Center, Align::Center), d / 2.0, source_color(e));
    let label = match e["time"].as_str().filter(|t| !t.is_empty()) {
        Some(t) => format!("{} {}", time::display_event_time(t), e["title"].as_str().unwrap_or("Event")),
        None => e["title"].as_str().unwrap_or("Event").to_owned(),
    };
    c.text(rest, &label, TextRole::Footnote, color.secondary, Align::Start);
}

/// Adding or editing an event: its title, day and time to type or step through, a colour, Save
/// and Cancel.
fn editor(c: &mut Ctx, r: Rect) {
    let Some(draft) = &c.m.event_draft else { return };
    let gap = c.px(8.0);
    let control = c.px(c.f.theme.metrics.control);
    // Day and time share a row where both have room, or where a second row has none.
    let together = r.width() >= c.px(300.0) || r.height() < 4.0 * control + 3.0 * gap;
    let (row, rest) = r.take_top(control, gap);
    part(c, row, draft, EventPart::Title, None);
    let (row, rest) = rest.take_top(control, gap);
    let days = Some([(EVENT_DAY_BACK, "Day before"), (EVENT_DAY_ON, "Day after")]);
    let times = Some([(EVENT_EARLIER, "Earlier"), (EVENT_LATER, "Later")]);
    let rest = if together {
        let (time, day) = row.take_right((row.width() * 0.45).round(), gap);
        part(c, day, draft, EventPart::Date, days);
        part(c, time, draft, EventPart::Time, times);
        rest
    } else {
        part(c, row, draft, EventPart::Date, days);
        let (row, rest) = rest.take_top(control, gap);
        part(c, row, draft, EventPart::Time, times);
        rest
    };
    let d = c.px(20.0);
    let step = d + c.px(8.0);
    let swatches = EVENT_COLORS.len() as f32 * step - c.px(8.0);
    // The colours stand beside the buttons, over them, or give way.
    let two = c.px(160.0);
    if rest.width() >= swatches + gap + two {
        let (row, _) = rest.take_top(control, 0.0);
        let (row, colors) = row.take_right(two, gap);
        swatch_row(c, colors, draft, d, step);
        end_buttons(c, row, gap);
        return;
    }
    let rest = if rest.height() >= d + gap + control && rest.width() >= swatches {
        let (row, rest) = rest.take_top(d, gap);
        swatch_row(c, row, draft, d, step);
        rest
    } else {
        rest
    };
    let (row, _) = rest.take_top(control, 0.0);
    end_buttons(c, row, gap);
}

fn end_buttons(c: &mut Ctx, row: Rect, gap: f32) {
    // An event that was there before can also go.
    let row = if c.m.task_edit.is_some() {
        let (delete, rest) = row.take_left(row.height(), gap);
        c.f.icon_button(EVENT_DELETE, delete, Icon::Delete, row.height() / c.s(), "Delete event", false);
        rest
    } else {
        row
    };
    let (cancel, save) = row.take_left(((row.width() - gap) / 2.0).floor(), gap);
    c.f.button(CANCEL, cancel, "Cancel", None, ButtonKind::Gray, true);
    c.f.button(PRIMARY, save, "Save", None, ButtonKind::Filled, true);
}

fn swatch_row(c: &mut Ctx, row: Rect, draft: &EventDraft, d: f32, step: f32) {
    for i in 0..EVENT_COLORS.len() {
        let at = Rect::new(row.left + i as f32 * step, (row.center().y - d / 2.0).round(), d, d);
        let id = EVENT_COLOR + i as u32;
        c.f.fill(at, d / 2.0, event_color(i));
        c.f.wash(id, at, d / 2.0, true);
        c.f.focus_ring(id, at, d / 2.0);
        if draft.color == i {
            c.icon(at, Icon::Check, 12.0, Rgba::rgb8([255; 3], 1.0));
        }
        c.f.hit(id, at, Role::RadioButton, &format!("Event color {}", i + 1), true, Some(draft.color == i));
    }
}

/// One part of an event in its well: the open field while it is typed, else what it says, with
/// steps back and on at its end.
fn part(c: &mut Ctx, rect: Rect, draft: &EventDraft, part: EventPart, steps: Option<[(u32, &str); 2]>) {
    let (id, hint, icon) = match part {
        EventPart::Title => (EVENT_TITLE, "Event title", Icon::Edit),
        EventPart::Date => (EVENT_DATE, "Day", Icon::Calendar),
        EventPart::Time => (EVENT_TIME, "All day", Icon::Clock),
    };
    let b = c.px(22.0);
    let roomy = rect.width() >= c.px(if part == EventPart::Date { 170.0 } else { 130.0 });
    let icon = (part == EventPart::Title || roomy).then_some(icon);
    let steps = steps.filter(|_| rect.width() >= c.px(104.0));
    let after = steps.map_or(0.0, |_| 2.0 * b);
    if draft.part == part && c.m.field.is_some() {
        field_before(c, rect, hint, icon, after);
    } else {
        let text = draft.shown(part);
        let mut inner = c.f.field_frame(rect, hint, text.is_empty(), false, icon);
        inner.right -= after;
        let radius = c.f.control_radius(rect.height());
        c.f.wash(id, rect, radius, true);
        let ink = c.color().label;
        c.text(inner, &text, TextRole::Body, ink, Align::Start);
        c.hit(id, rect, Role::TextInput, hint);
    }
    for (i, (id, label)) in steps.into_iter().flatten().enumerate() {
        let left = rect.right - c.px(4.0) - (2 - i) as f32 * b;
        let at = Rect::new(left, (rect.center().y - b / 2.0).round(), b, b);
        c.f.icon_button(id, at, [Icon::ChevronLeft, Icon::ChevronRight][i], 22.0, label, false);
    }
}
