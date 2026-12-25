//! The forecast behind the bar's weather module: now, the next hours and the coming days, from
//! the answers the module already has.
use glaze_bars::{clock, system};
use glaze_ui::calendar::{Date, WEEKDAYS};
use glaze_ui::layout::{Align, Stack};
use glaze_ui::{Frame, HitId, Rect, TextRole};
use serde_json::Value;

use super::kit::{Kit, footer, header, list_card};
use super::{Cx, Effect, Panel};
use crate::bars::readings;
use crate::widgets::views::weather::symbol;

/// Open-Meteo asks to be named where its data is shown.
const SOURCE: HitId = 1;
const HOURS: usize = 6;
/// Every second hour, so the strip covers half a day.
const STEP: usize = 2;

pub struct Weather {
    weather: Option<readings::Weather>,
    full_hours: bool,
}

impl Weather {
    pub fn new(cx: &mut Cx) -> Self {
        Self { weather: cx.bars.weather().cloned(), full_hours: clock::uses_24_hours() }
    }

    #[cfg(test)]
    pub fn with(weather: Option<readings::Weather>) -> Self {
        Self { weather, full_hours: true }
    }
}

fn degrees(value: &Value) -> String {
    format!("{:.0}°", value.as_f64().unwrap_or_default())
}

fn rain(value: &Value) -> Option<String> {
    value["precipitation_probability"].as_f64().filter(|p| *p >= 10.0).map(|p| format!("{p:.0}%"))
}

fn now(f: &mut Frame, column: &mut Stack, w: &readings::Weather) {
    let c = f.theme.color;
    let row = column.next(f.px(56.0));
    let art = f.px(48.0);
    let (left, rest) = row.take_left(art, f.px(10.0));
    symbol(f, left.place(art, art, Align::Center, Align::Center), &w.now);
    let temperature = format!("{:.0}°", w.temperature);
    let width = f.text.measure(&temperature, &f.font(TextRole::LargeTitle)).0.ceil();
    let (value, text) = rest.take_left(width, f.px(14.0));
    f.text_in(value, &temperature, TextRole::LargeTitle, c.label, Align::Start);
    let (head, line) = (f.line(TextRole::Headline), f.line(TextRole::Footnote));
    let mut lines = Stack::column(text.place(text.width(), head + 2.0 * line, Align::Start, Align::Center), 0.0);
    f.text_in(lines.next(head), &w.sky, TextRole::Headline, c.label, Align::Start);
    let feels = format!("Feels like {:.0}° · {}", w.feels, w.wind);
    f.text_in(lines.next(line), &feels, TextRole::Footnote, c.secondary, Align::Start);
    let mut damp = format!("Humidity {:.0}%", w.humidity);
    if let Some(chance) = w.rain {
        damp.push_str(&format!(" · Rain {chance:.0}%"));
    }
    f.text_in(lines.next(line), &damp, TextRole::Footnote, c.secondary, Align::Start);
}

fn hours(f: &mut Frame, column: &mut Stack, list: &[Value], full: bool) {
    let c = f.theme.color;
    let (cap, value, art, gap) = (f.line(TextRole::Caption), f.line(TextRole::Headline), f.px(24.0), f.px(4.0));
    list_card(f, column, 2.0 * cap + value + art + 3.0 * gap + f.px(8.0), |f, inner| {
        let w = inner.width() / HOURS as f32;
        for (i, hour) in list.iter().step_by(STEP).take(HOURS).enumerate() {
            let cell = Rect::new(inner.left + i as f32 * w, inner.top + gap, w, inner.height() - gap);
            let mut rows = Stack::column(cell, gap);
            let at = hour["time"].as_str().and_then(|t| t.get(11..13)).unwrap_or_default();
            let label = match at.parse::<u32>() {
                _ if i == 0 => "Now".to_owned(),
                Ok(h) if !full => format!("{} {}", (h + 11) % 12 + 1, clock::day_period(h)),
                _ => format!("{at}:00"),
            };
            f.text_in(rows.next(cap), &label, TextRole::Caption, c.secondary, Align::Center);
            let place = rows.next(art);
            symbol(f, place.place(art, art, Align::Center, Align::Center), hour);
            f.text_in(rows.next(value), &degrees(&hour["temperature"]), TextRole::Headline, c.label, Align::Center);
            if let Some(chance) = rain(hour) {
                f.text_in(rows.next(cap), &chance, TextRole::Caption, c.secondary, Align::Center);
            }
        }
    });
}

fn days(f: &mut Frame, column: &mut Stack, list: &[Value]) {
    let c = f.theme.color;
    let all = |key: &str, pick: fn(f64, f64) -> f64| list.iter().filter_map(|d| d[key].as_f64()).reduce(pick);
    let (low, high) = (all("min", f64::min).unwrap_or(0.0), all("max", f64::max).unwrap_or(1.0));
    let span = (high - low).max(1.0);
    let row = f.px(32.0);
    list_card(f, column, list.len() as f32 * row, |f, inner| {
        let mut rows = Stack::column(inner, 0.0);
        for (i, day) in list.iter().enumerate() {
            let line = rows.next(row);
            let line = Rect { left: line.left + f.px(8.0), right: line.right - f.px(8.0), ..line };
            let name = match day["date"].as_str().and_then(Date::parse) {
                Some(_) if i == 0 => "Today",
                Some(date) => WEEKDAYS[date.weekday() as usize],
                None => "",
            };
            let (at, rest) = line.take_left(f.px(48.0), f.px(4.0));
            f.text_in(at, name, TextRole::Body, c.label, Align::Start);
            let art = f.px(22.0);
            let (at, rest) = rest.take_left(art, f.px(6.0));
            symbol(f, at.place(art, art, Align::Center, Align::Center), day);
            let (at, rest) = rest.take_left(f.px(34.0), f.px(6.0));
            if let Some(chance) = rain(day) {
                f.text_in(at, &chance, TextRole::Caption, c.secondary, Align::Start);
            }
            let (at, rest) = rest.take_left(f.px(30.0), f.px(8.0));
            f.text_in(at, &degrees(&day["min"]), TextRole::Body, c.secondary, Align::End);
            let (at, bar) = rest.take_right(f.px(30.0), f.px(8.0));
            f.text_in(at, &degrees(&day["max"]), TextRole::Headline, c.label, Align::End);
            let h = f.px(4.0);
            let track = bar.place(bar.width(), h, Align::Start, Align::Center);
            f.fill(track, h / 2.0, c.fill);
            let part = |v: &Value| ((v.as_f64().unwrap_or(low) - low) / span) as f32 * track.width();
            let (from, to) = (part(&day["min"]), part(&day["max"]));
            f.fill(Rect::new((track.left + from).round(), track.top, (to - from).max(h).round(), h), h / 2.0, c.label);
        }
    });
}

impl Panel for Weather {
    fn width(&self) -> f32 {
        340.0
    }

    fn view(&self, kit: &mut Kit) {
        kit.frame(|f, area| {
            let mut column = Stack::column(area, f.px(10.0));
            let Some(w) = &self.weather else {
                header(f, &mut column, "Weather", false, &[]);
                let at = column.next(2.0 * f.line(TextRole::Callout));
                let text = "No forecast yet. It shows up here once the bar has read it.";
                f.paragraph(at.left, at.top, at.width(), text, TextRole::Callout, f.theme.color.secondary, 2);
                return area.top + column.used();
            };
            header(f, &mut column, if w.place.is_empty() { "Weather" } else { &w.place }, false, &[]);
            now(f, &mut column, w);
            let list = |key: &str| w.forecast[key].as_array().map_or(&[][..], Vec::as_slice);
            if !list("hourly").is_empty() {
                hours(f, &mut column, list("hourly"), self.full_hours);
            }
            if !list("days").is_empty() {
                days(f, &mut column, list("days"));
            }
            footer(f, &mut column, SOURCE, "Weather data by Open-Meteo");
            area.top + column.used()
        });
    }

    fn activate(&mut self, id: HitId, _: &mut Cx) -> Effect {
        if id != SOURCE {
            return Effect::None;
        }
        system::open("https://open-meteo.com".into());
        Effect::Close
    }

    fn refresh(&mut self, cx: &mut Cx) -> bool {
        let latest = cx.bars.weather();
        let changed = latest != self.weather.as_ref();
        if changed {
            self.weather = latest.cloned();
        }
        changed
    }
}
