//! What is used up of the AI subscriptions' limits (`glaze_config::limits`), one card each with a
//! ring per limit, behind the bar's `limits` module and the launcher's "AI limits".
use std::path::PathBuf;

use glaze_bars::config::Module;
use glaze_bars::modules::about;
use glaze_config::limits::{self, Account, Limit};
use glaze_ui::calendar::{MONTHS, WEEKDAYS};
use glaze_ui::layout::{Align, Stack};
use glaze_ui::{Frame, HitId, Rect, Rgba, TextRole, Theme};

use super::kit::{Kit, header, link, list_card, note};
use super::{Cx, Effect, Panel, Reply};
use crate::bars::tone;
use crate::widgets::time::{self, Stamp};
use crate::widgets::views::plugin::brands;

const COPY: HitId = 1;
/// Design px.
const LINE: f32 = 20.0;
const RING: f32 = 58.0;
/// Older numbers say since when they stand.
const FRESH: i64 = 15 * 60;

pub struct Limits {
    accounts: Vec<Account>,
    now: i64,
    /// Claude Code is on this PC, but nothing says what it has left.
    silent: bool,
    said: Option<String>,
}

impl Limits {
    pub fn new(cx: &mut Cx) -> Self {
        cx.lanes.devices(|| Reply::Limits(limits::read()));
        Self::with(cx.bars.limits().to_vec(), limits::now())
    }

    pub fn with(accounts: Vec<Account>, now: i64) -> Self {
        Self { accounts, now, silent: false, said: None }
    }
}

/// Such as `19:00`, `tomorrow 9:00`, `Wed 15:00` or `4 Jan`.
pub(crate) fn when(at: i64, now: i64) -> String {
    let (at, now) = (Stamp::at(at * 1000), Stamp::at(now * 1000));
    let clock = time::display_event_time(&format!("{:02}:{:02}", at.hour, at.minute));
    match at.date.ordinal() - now.date.ordinal() {
        0 => clock,
        1 => format!("tomorrow {clock}"),
        2..=6 => format!("{} {clock}", WEEKDAYS[at.date.weekday() as usize]),
        _ => format!("{} {}", at.date.day, &MONTHS[at.date.month as usize - 1][..3]),
    }
}

/// `91% of the week is used · starts over tomorrow 9:00`.
pub(crate) fn short(limit: &Limit, now: i64) -> String {
    let name = match limit.name.as_str() {
        "Week" => "the week",
        "Month" => "the month",
        other => other,
    };
    let over = limit.resets.map(|at| format!(" · starts over {}", when(at, now))).unwrap_or_default();
    format!("{:.0}% of {name} is used{over}", limit.used)
}

/// The account in one line, for pointing at its ring.
pub(crate) fn says(account: &Account, now: i64) -> String {
    let limits = account.limits.iter().map(|l| {
        let until = l.resets.map(|at| format!(" until {}", when(at, now))).unwrap_or_default();
        format!("{} {:.0}%{until}", l.name.to_lowercase(), l.used)
    });
    format!("{}: {}", account.name, limits.collect::<Vec<_>>().join(" · "))
}

fn ink(limit: &Limit, theme: &Theme) -> Option<Rgba> {
    tone(&about(Module::Limits).level?, limit.used, None).color(theme)
}

/// Its ring or rings, the first limit's around the second's, with its mark in the middle.
fn rings(f: &mut Frame, place: Rect, account: &Account) {
    let center = place.center();
    let width = f.px(5.0);
    let mut radius = place.width() / 2.0;
    for limit in account.limits.iter().take(2) {
        let tone = ink(limit, &f.theme).unwrap_or(f.theme.color.accent);
        f.ring(center, radius, width, limit.used as f32 / 100.0, Some(tone));
        radius -= width + f.px(2.0);
    }
    brands::draw_icon(f, place, &account.id, 18.0);
}

fn card(f: &mut Frame, column: &mut Stack, account: &Account, now: i64) {
    let c = f.theme.color;
    let (line, title) = (f.px(LINE), f.line(TextRole::Headline) + f.px(2.0));
    let out = account.limits.iter().filter_map(|l| l.runs_out(now)).min();
    let rows = account.limits.len() + usize::from(out.is_some());
    let height = (title + rows as f32 * line).max(f.px(RING)) + f.px(12.0);
    list_card(f, column, height, |f, inner| {
        let inner = inner.inflate(-f.px(6.0));
        let (left, text) = inner.take_left(f.px(RING), f.px(14.0));
        rings(f, left.place(f.px(RING), f.px(RING), Align::Center, Align::Center), account);
        let mut lines = Stack::column(text.place(text.width(), title + rows as f32 * line, Align::Start, Align::Center), 0.0);
        let head = lines.next(title);
        f.text_in(head, &account.name, TextRole::Headline, c.label, Align::Start);
        if now - account.checked > FRESH {
            f.text_in(head, &format!("as of {}", when(account.checked, now)), TextRole::Caption, c.tertiary, Align::End);
        }
        for limit in &account.limits {
            let at = lines.next(line);
            let (used, rest) = at.take_right(f.px(36.0), f.px(8.0));
            f.text_in(used, &format!("{:.0}%", limit.used), TextRole::Subheadline, ink(limit, &f.theme).unwrap_or(c.label), Align::End);
            let until = limit.resets.map(|at| format!("until {}", when(at, now))).unwrap_or_default();
            let width = f.text.measure(&until, &f.font(TextRole::Footnote)).0.ceil();
            let (until_at, name) = rest.take_right(width, f.px(8.0));
            f.text_in(until_at, &until, TextRole::Footnote, c.tertiary, Align::End);
            f.text_in(name, &limit.name, TextRole::Footnote, c.secondary, Align::Start);
        }
        if let Some(out) = out {
            f.text_in(lines.next(line), &format!("At this pace, used up {}", when(out, now)), TextRole::Footnote, c.warning, Align::Start);
        }
    });
}

/// What Claude Code's settings need so that it tells Glaze its limits.
fn status_line() -> Option<String> {
    let ctl = std::env::current_exe().ok()?.with_file_name("glaze-ctl.exe").display().to_string().replace('\\', "/");
    // Git Bash and PowerShell both run a bare path; only Git Bash a quoted one.
    let ctl = if ctl.contains(' ') { format!("\"{ctl}\"") } else { ctl };
    let command = serde_json::json!({"type": "command", "command": format!("{ctl} claude-status")});
    Some(format!("\"statusLine\": {command},"))
}

fn claude_folder() -> Option<PathBuf> {
    let own = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
    Some(own.or_else(|| Some(std::env::home_dir()?.join(".claude")))?).filter(|dir| dir.is_dir())
}

impl Panel for Limits {
    fn width(&self) -> f32 {
        320.0
    }

    fn view(&self, kit: &mut Kit) {
        kit.frame(|f, area| {
            let mut column = Stack::column(area, f.px(8.0));
            header(f, &mut column, "AI limits", false, &[]);
            for account in &self.accounts {
                card(f, &mut column, account, self.now);
            }
            if self.accounts.is_empty() {
                let text = "Nothing here yet. Codex and T3 Code write down on this PC what is used, and it shows up here with the first answer.";
                note(f, &mut column, text, f.theme.color.secondary);
            }
            if self.silent {
                link(f, &mut column, COPY, "Copy the line that adds Claude Code");
            }
            if let Some(said) = &self.said {
                note(f, &mut column, said, f.theme.color.secondary);
            }
            area.top + column.used()
        });
    }

    fn activate(&mut self, id: HitId, _: &mut Cx) -> Effect {
        if id == COPY
            && let Some(line) = status_line()
        {
            self.said = Some(if super::launcher::actions::copy(&line) {
                let file = claude_folder().unwrap_or_default().join("settings.json");
                format!("Copied. Paste it into {}, after the first {{.", file.display())
            } else {
                "The clipboard is busy. Try again.".into()
            });
            return Effect::Redraw;
        }
        Effect::None
    }

    fn reply(&mut self, reply: &Reply, _: &mut Cx) -> bool {
        let Reply::Limits(accounts) = reply else { return false };
        let silent = claude_folder().is_some() && !accounts.iter().any(|a| a.id == "claude");
        let changed = self.accounts != *accounts || self.silent != silent;
        self.accounts.clone_from(accounts);
        (self.silent, self.now) = (silent, limits::now());
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_limits_read_as_people_say_them() {
        let at = |day: u32, hour: u32| {
            let date = glaze_ui::calendar::Date { year: 2026, month: 12, day };
            time::local_epoch(date, hour, 0).unwrap() / 1000
        };
        let now = at(25, 17);
        let clock = |hour: u32| time::display_event_time(&format!("{hour:02}:00"));
        assert_eq!(when(at(25, 19), now), clock(19));
        assert_eq!(when(at(26, 9), now), format!("tomorrow {}", clock(9)));
        assert_eq!(when(at(30, 15), now), format!("Wed {}", clock(15)));
        let limit = Limit { name: "Week".into(), used: 91.4, resets: Some(at(26, 9)), lasts: None };
        assert_eq!(short(&limit, now), format!("91% of the week is used · starts over tomorrow {}", clock(9)));
        let account = Account { id: "codex".into(), name: "Codex".into(), checked: now, limits: vec![limit] };
        assert_eq!(says(&account, now), format!("Codex: week 91% until tomorrow {}", clock(9)));
    }

    #[test]
    fn claude_codes_line_is_valid_json() {
        let line = status_line().unwrap();
        let settings: serde_json::Value = serde_json::from_str(&format!("{{{} \"x\": 1}}", line)).unwrap();
        assert!(settings["statusLine"]["command"].as_str().unwrap().ends_with("claude-status"));
    }
}
