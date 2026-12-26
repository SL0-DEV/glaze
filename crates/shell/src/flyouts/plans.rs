//! A day's plans as the home panel and the calendar list them: those of the shared list
//! (`crate::agenda`) and those of a connected calendar.

use glaze_config::time::TimeConfig;
use glaze_integrations::{Availability, Data, Lease, Provider};
use glaze_ui::calendar::Date;
use glaze_ui::layout::Align;
use glaze_ui::{ButtonKind, Frame, HitId, Rect, Rgba, TextRole};
use serde_json::Value;

use crate::widgets::time;
use crate::widgets::views::calendar::{event_color, source_color};
use crate::{agenda, integrations};

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// In the shared list; a connected calendar's plans can only be looked at.
    pub id: Option<u64>,
    pub title: String,
    /// `13:00`; empty for the whole day.
    pub time: String,
    /// Without one, the accent.
    pub color: Option<Rgba>,
    /// The page it takes place on; empty without one, and when it was a call that is over.
    pub link: String,
}

#[derive(Default)]
pub struct Plans {
    lease: Option<Lease>,
    generation: Option<u64>,
    revision: Option<u64>,
    connected: Vec<Value>,
    /// The shared list's revision that was last shown.
    seen: Option<u64>,
}

impl Plans {
    /// With these from a connected calendar (tests).
    #[cfg(test)]
    pub fn connected(events: Vec<Value>) -> Self {
        Self { connected: events, ..Self::default() }
    }

    /// Takes in what changed; whether something did. A connected calendar is asked only while
    /// `follow`, and then tells by itself when it has something new.
    pub fn sync(&mut self, follow: bool) -> bool {
        let mut changed = self.seen.replace(agenda::revision()) != Some(agenda::revision());
        if !follow {
            changed |= !self.connected.is_empty();
            *self = Self { seen: self.seen, ..Self::default() };
            return changed;
        }
        let generation = integrations::generation();
        if self.generation.replace(generation) != Some(generation) {
            let enabled = integrations::config().calendar.enabled;
            self.lease = enabled.then(|| integrations::acquire(Provider::Calendar).ok()).flatten();
            self.revision = None;
            self.connected.clear();
            changed = true;
        }
        let news = self.lease.as_ref().and_then(|lease| {
            lease.with_snapshot(|s| (Some(s.revision) != self.revision).then(|| s.clone()))
        });
        if let Some(news) = news {
            self.revision = Some(news.revision);
            self.connected = match news.data {
                Some(Data::Calendar(data)) => glaze_integrations::calendar::view_events(&data),
                _ => Vec::new(),
            };
            changed = true;
        }
        changed
    }

    /// The plans of `date`: those for the whole day first, then by their time.
    pub fn on(&self, date: Date) -> Vec<Plan> {
        let key = date.key();
        let text = |event: &Value, name: &str| event[name].as_str().unwrap_or_default().to_owned();
        let connected = self.connected.iter().filter(|e| e["date"].as_str() == Some(&key));
        let mut plans: Vec<_> = agenda::with(|agenda| {
            let shared = agenda.events.iter().filter(|e| e.date == key).map(|e| Plan {
                id: Some(e.id),
                title: e.title.clone(),
                time: e.time.clone(),
                color: (e.color > 0).then(|| event_color(e.color.into())),
                link: e.link.clone(),
            });
            shared
                .chain(connected.map(|e| Plan {
                    id: None,
                    title: text(e, "title").split_whitespace().collect::<Vec<_>>().join(" "),
                    time: text(e, "time"),
                    color: Some(source_color(e)),
                    link: text(e, "link"),
                }))
                .collect()
        });
        let now = time::epoch_ms();
        for plan in &mut plans {
            if agenda::hung_up(date, &plan.time, &plan.link, now) {
                plan.link.clear();
            }
        }
        plans.sort_by(|a, b| a.time.cmp(&b.time));
        plans
    }

    /// What to say about a day without plans.
    pub fn none(&self) -> &'static str {
        let state = self.lease.as_ref().map(|lease| {
            lease.with_snapshot(|s| match s.availability {
                Availability::Connecting => "Loading plans…",
                Availability::Unavailable(_) => "Your calendar can’t be reached",
                _ => "Nothing planned",
            })
        });
        state.unwrap_or("Nothing planned")
    }
}

/// A plan in one line: its color, what it is, and when, with a button (`go`) for its page.
pub fn line(f: &mut Frame, rect: Rect, plan: &Plan, prefs: &TimeConfig, when: bool, go: HitId) {
    let c = f.theme.color;
    let (mark, rest) = rect.take_left(f.px(3.0), f.px(9.0));
    let mark = mark.place(mark.width(), f.px(14.0), Align::Center, Align::Center);
    f.fill(mark, mark.width() / 2.0, plan.color.unwrap_or(c.accent));
    let at = if plan.time.is_empty() { "All day".into() } else { time::display_event_time_with(prefs, &plan.time) };
    let width = if when { f.text.measure(&at, &f.font(TextRole::Footnote)).0.ceil() } else { f.px(24.0) };
    let (slot, title) = rest.take_right(width, f.px(10.0));
    if when {
        f.text_in(slot, &at, TextRole::Footnote, c.secondary, Align::End);
    }
    let mut title = title;
    if let Some(label) = agenda::way(&plan.link) {
        let width = f.button_size(label, false).0 - f.px(8.0);
        let (slot, rest) = title.take_right(width, f.px(8.0));
        f.button(go, slot.place(width, f.px(20.0), Align::Center, Align::Center), label, None, ButtonKind::Tinted, true);
        title = rest;
    }
    f.text_in(title, &plan.title, TextRole::Callout, c.label, Align::Start);
}

/// Up to three small dots centered in `rect`: a day has plans. In their colors, or all in `ink`.
pub fn dots(f: &mut Frame, rect: Rect, plans: &[Plan], ink: Option<Rgba>) {
    let d = f.px(4.0);
    let shown = plans.len().min(3);
    let step = d + f.px(2.0);
    let width = shown as f32 * step - f.px(2.0);
    let left = rect.left + (rect.width() - width) / 2.0;
    let top = rect.top + (rect.height() - d) / 2.0;
    for (i, plan) in plans.iter().take(shown).enumerate() {
        let color = ink.or(plan.color).unwrap_or(f.theme.color.accent);
        f.fill(Rect::new((left + i as f32 * step).round(), top.round(), d, d), d / 2.0, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_lists_both_kinds_by_their_time() {
        let day = Date::parse("2026-12-25").unwrap();
        agenda::change(|a| {
            a.add_event("Lunch", "2026-12-25", "13:00")?;
            a.add_event("Holiday", "2026-12-25", "")?;
            a.add_event("Dentist", "2026-12-28", "09:00")
        })
        .unwrap();
        let connected = |title: &str, date: &str, time: &str| serde_json::json!({ "title": title, "date": date, "time": time, "color": 1 });
        let plans = Plans::connected(vec![
            connected("Weekly\r\nplanning", "2026-12-25", "10:00"),
            connected("Review", "2026-12-26", "10:00"),
        ]);
        let on = plans.on(day);
        assert_eq!(on.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["Holiday", "Weekly planning", "Lunch"]);
        assert_eq!(on.iter().map(|p| p.id.is_some()).collect::<Vec<_>>(), [true, false, true]);
    }
}
