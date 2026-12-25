//! How much of their AI subscriptions' limits someone has used, as those programs wrote it down on
//! this PC: T3 Code for each of its agents, Codex in its sessions, and Claude Code through
//! `glaze-ctl claude-status`. Only the numbers are read, never a sign-in, and nothing goes online.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const DAY: i64 = 86_400;
const WEEK: i64 = 7 * DAY;
/// Numbers older than this say nothing about today.
const OLD: i64 = 8 * DAY;
/// Codex writes its limits after every answer, so they are near the end of a session's file.
const TAIL: u64 = 512 * 1024;
const SESSIONS: usize = 3;

/// What one subscription allows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Account {
    /// `claude`, `codex`…: what its mark is called too.
    pub id: String,
    pub name: String,
    /// When the numbers were true, in seconds since 1970.
    pub checked: i64,
    pub limits: Vec<Limit>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Limit {
    /// `5 hours`, `Week`, or what it is for.
    pub name: String,
    /// In percent.
    pub used: f64,
    /// When it starts over; not known before its first use.
    pub resets: Option<i64>,
    /// How long it runs, in seconds, where that is always the same.
    #[serde(skip)]
    pub lasts: Option<i64>,
}

impl Account {
    /// The one that ends first.
    pub fn tightest(&self) -> Option<&Limit> {
        self.limits.iter().max_by(|a, b| a.used.total_cmp(&b.used))
    }
}

impl Limit {
    /// When it is used up at the pace so far, if that is before it starts over. Nothing while it
    /// is too early to tell.
    pub fn runs_out(&self, now: i64) -> Option<i64> {
        let (resets, lasts) = (self.resets?, self.lasts?);
        let passed = lasts - (resets - now);
        if self.used < 10.0 || passed < lasts / 20 {
            return None;
        }
        let end = now + ((100.0 - self.used).max(0.0) / self.used * passed as f64) as i64;
        (end < resets).then_some(end)
    }
}

/// Seconds since 1970.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64
}

/// Everything known on this PC: Claude and Codex first.
pub fn read() -> Vec<Account> {
    let home = std::env::home_dir().unwrap_or_default();
    let codex = std::env::var_os("CODEX_HOME").filter(|v| !v.is_empty()).map_or_else(|| home.join(".codex"), PathBuf::from);
    let claude = claude_file().ok().and_then(|path| fs::read_to_string(path).ok()).and_then(|text| claude(&text));
    let found = t3(&home.join(".t3/caches")).into_iter().chain(codex_sessions(&codex.join("sessions"))).chain(claude);
    settle(found, now())
}

/// The newest of what was found for each account, as it stands at `now`.
fn settle(found: impl Iterator<Item = Account>, now: i64) -> Vec<Account> {
    let mut accounts: Vec<Account> = Vec::new();
    for mut account in found.filter(|a| !a.limits.is_empty() && now - a.checked < OLD) {
        for limit in &mut account.limits {
            limit.used = limit.used.clamp(0.0, 100.0);
            if limit.resets.is_some_and(|at| at <= now) {
                (limit.used, limit.resets) = (0.0, None);
            }
        }
        match accounts.iter_mut().find(|a| a.name == account.name) {
            Some(known) if known.checked < account.checked => *known = account,
            Some(_) => {}
            None => accounts.push(account),
        }
    }
    let place = |a: &Account| ["claude", "codex"].iter().position(|id| *id == a.id).unwrap_or(2);
    accounts.sort_by(|a, b| place(a).cmp(&place(b)).then_with(|| a.name.cmp(&b.name)));
    accounts
}

/// `5 hours`, `Week`, `3 days`.
fn length(seconds: i64) -> String {
    let some = |count: i64, unit: &str| if count == 1 { format!("1 {unit}") } else { format!("{count} {unit}s") };
    match seconds {
        WEEK => "Week".into(),
        DAY.. if seconds % DAY == 0 => some(seconds / DAY, "day"),
        _ => some(seconds / 3600, "hour"),
    }
}

// --- T3 Code ------------------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct T3 {
    driver: String,
    display_name: String,
    #[serde(default = "yes")]
    enabled: bool,
    usage_limits: Option<T3Limits>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct T3Limits {
    checked_at: String,
    windows: Vec<T3Window>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct T3Window {
    #[serde(default)]
    kind: String,
    label: String,
    used_percent: f64,
    resets_at: Option<String>,
    window_duration_mins: Option<i64>,
}

fn yes() -> bool {
    true
}

/// One file for each of its agents.
fn t3(caches: &Path) -> Vec<Account> {
    let files = fs::read_dir(caches).into_iter().flatten().flatten().map(|entry| entry.path());
    files
        .filter(|path| path.extension() == Some(OsStr::new("json")))
        .filter_map(|path| t3_account(&fs::read_to_string(path).ok()?))
        .collect()
}

fn t3_account(text: &str) -> Option<Account> {
    let agent: T3 = serde_json::from_str(text).ok()?;
    let limits = agent.usage_limits.filter(|_| agent.enabled)?;
    let limit = |w: T3Window| {
        // A month has no fixed length.
        let lasts = w.window_duration_mins.map(|m| m * 60).filter(|_| w.kind != "monthly");
        let name = match (w.label.as_str(), lasts) {
            ("Session" | "Weekly", Some(lasts)) => length(lasts),
            ("Weekly", None) => "Week".into(),
            ("Monthly", _) => "Month".into(),
            _ => w.label,
        };
        Limit { name, used: w.used_percent, resets: w.resets_at.as_deref().and_then(seconds), lasts }
    };
    Some(Account {
        id: if agent.driver == "claudeAgent" { "claude".into() } else { agent.driver },
        name: agent.display_name,
        checked: seconds(&limits.checked_at)?,
        limits: limits.windows.into_iter().map(limit).collect(),
    })
}

/// `2026-12-25T17:05:00.310Z` as seconds since 1970.
fn seconds(text: &str) -> Option<i64> {
    let part = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (part(0, 4)?, part(5, 7)?, part(8, 10)?);
    // Days since 1970, with years that begin in March (Howard Hinnant's algorithm).
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let of_era = year.rem_euclid(400);
    let days = year.div_euclid(400) * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + (153 * month + 2) / 5 + day - 1 - 719_468;
    Some(days * DAY + part(11, 13)? * 3600 + part(14, 16)? * 60 + part(17, 19)?)
}

// --- Codex ---------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct Rates {
    limit_id: Option<String>,
    primary: Option<Rate>,
    secondary: Option<Rate>,
}

#[derive(Deserialize)]
struct Rate {
    used_percent: f64,
    window_minutes: Option<i64>,
    resets_at: Option<i64>,
}

/// `<sessions>/2026/12/25/rollout-….jsonl`: the latest that says something about limits.
fn codex_sessions(sessions: &Path) -> Option<Account> {
    let inside = |dir: &Path| -> Vec<PathBuf> {
        let mut all: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
        all.sort_unstable_by(|a, b| b.cmp(a));
        all
    };
    let days = inside(sessions).into_iter().flat_map(|year| inside(&year)).flat_map(|month| inside(&month));
    let files = days.take(OLD as usize / DAY as usize).flat_map(|day| inside(&day));
    let mut files: Vec<_> = files.filter_map(|path| Some((fs::metadata(&path).ok()?.modified().ok()?, path))).collect();
    files.sort_unstable_by(|a, b| b.cmp(a));
    files.iter().take(SESSIONS).find_map(|(_, path)| codex_account(&tail(path)?))
}

fn tail(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let from = file.metadata().ok()?.len().saturating_sub(TAIL);
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut bytes = Vec::new();
    file.take(TAIL).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn codex_account(session: &str) -> Option<Account> {
    const KEY: &str = r#""rate_limits":"#;
    session.lines().rev().filter_map(|line| Some((line, line.find(KEY)?))).find_map(|(line, at)| {
        let rates = &line[at + KEY.len()..];
        let rates = serde_json::Deserializer::from_str(rates).into_iter::<Option<Rates>>().next()?.ok()??;
        // Some models have limits of their own.
        if rates.limit_id.is_some_and(|id| id != "codex") {
            return None;
        }
        let stamp = line.split_once(r#""timestamp":""#)?.1;
        let limit = |rate: Rate| {
            let lasts = rate.window_minutes.map(|m| m * 60);
            Limit { name: lasts.map_or_else(|| "Limit".into(), length), used: rate.used_percent, resets: rate.resets_at, lasts }
        };
        let limits: Vec<_> = [rates.primary, rates.secondary].into_iter().flatten().map(limit).collect();
        (!limits.is_empty()).then_some(Account { id: "codex".into(), name: "Codex".into(), checked: seconds(stamp)?, limits })
    })
}

// --- Claude Code ----------------------------------------------------------------------------------

/// What `glaze-ctl claude-status` keeps.
#[derive(Serialize, Deserialize)]
struct Claude {
    checked: i64,
    five_hour: Option<ClaudeLimit>,
    seven_day: Option<ClaudeLimit>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct ClaudeLimit {
    used_percentage: f64,
    resets_at: Option<i64>,
}

impl Claude {
    fn limits(&self) -> Vec<Limit> {
        let limit = |limit: Option<ClaudeLimit>, lasts: i64| {
            limit.map(|l| Limit { name: length(lasts), used: l.used_percentage, resets: l.resets_at, lasts: Some(lasts) })
        };
        [limit(self.five_hour, 5 * 3600), limit(self.seven_day, WEEK)].into_iter().flatten().collect()
    }
}

fn claude_file() -> Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
    Ok(Path::new(&local).join("glaze").join("claude-limits.json"))
}

fn claude(text: &str) -> Option<Account> {
    let kept: Claude = serde_json::from_str(text).ok()?;
    Some(Account { id: "claude".into(), name: "Claude".into(), checked: kept.checked, limits: kept.limits() })
}

/// Claude Code's status line: keeps the limits of what it gives such a program (`given`), and
/// answers with the line to show.
pub fn claude_status(given: &str) -> Result<String> {
    let given: Value = serde_json::from_str(given).context("Claude Code's status is not JSON")?;
    let limit = |name: &str| serde_json::from_value(given["rate_limits"][name].clone()).ok();
    let status = Claude { checked: now(), five_hour: limit("five_hour"), seven_day: limit("seven_day") };
    // They come with the first answer of a session; until then the last ones stay.
    if status.five_hour.is_some() || status.seven_day.is_some() {
        let path = claude_file()?;
        fs::create_dir_all(path.parent().context("no folder")?)?;
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&temp, serde_json::to_string(&status)?)?;
        fs::rename(&temp, &path)?;
    }
    let mut line: Vec<String> = given["model"]["display_name"].as_str().map(str::to_owned).into_iter().collect();
    line.extend(given["context_window"]["used_percentage"].as_f64().map(|used| format!("context {used:.0}%")));
    line.extend(status.limits().iter().map(|l| format!("{} {:.0}%", l.name.to_lowercase(), l.used)));
    Ok(line.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;

    const T3: &str = r#"{"driver": "claudeAgent", "displayName": "Claude", "auth": {"status": "authenticated"}, "usageLimits": {
        "checkedAt": "2026-12-25T17:05:43.966Z", "windows": [
        {"id": "five_hour", "kind": "session", "label": "Session", "windowDurationMins": 300, "usedPercent": 40, "resetsAt": "2026-12-25T19:00:00.000Z"},
        {"id": "seven_day", "kind": "weekly", "label": "Weekly", "windowDurationMins": 10080, "usedPercent": 25, "resetsAt": "2026-12-30T15:00:00.000Z"},
        {"id": "seven_day_fable", "kind": "weekly", "label": "Fable", "windowDurationMins": 10080, "usedPercent": 0}]}}"#;

    #[test]
    fn t3s_numbers_read_as_limits() {
        assert_eq!(seconds("1970-01-02T00:00:01Z"), Some(DAY + 1));
        assert_eq!(seconds("2026-12-25T17:05:43.966Z"), Some(1_798_218_343));
        let claude = t3_account(T3).unwrap();
        assert_eq!((claude.id.as_str(), claude.checked), ("claude", 1_798_218_343));
        assert_eq!(claude.limits.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["5 hours", "Week", "Fable"]);
        assert_eq!(claude.tightest().unwrap().name, "5 hours");
        assert_eq!(t3_account(&T3.replacen('{', r#"{"enabled": false, "#, 1)), None);
    }

    #[test]
    fn codexs_last_word_counts() {
        let line = |stamp: &str, id: &str, used: u8| {
            format!(r#"{{"timestamp":"{stamp}","payload":{{"rate_limits":{{"limit_id":"{id}","primary":{{"used_percent":{used}.0,"window_minutes":300,"resets_at":1798340505}},"secondary":null,"plan_type":"plus"}}}}}}"#)
        };
        let session = [
            line("2026-12-24T10:00:00Z", "codex", 10),
            line("2026-12-24T11:00:00Z", "codex", 51),
            line("2026-12-24T12:00:00Z", "codex_mini", 3),
            r#"{"timestamp":"2026-12-24T12:01:00Z","payload":{"rate_limits":null}}"#.into(),
        ];
        let codex = codex_account(&session.join("\n")).unwrap();
        assert_eq!(codex.checked, seconds("2026-12-24T11:00:00Z").unwrap());
        assert_eq!(codex.limits, [Limit { name: "5 hours".into(), used: 51.0, resets: Some(1_798_340_505), lasts: Some(5 * 3600) }]);
    }

    #[test]
    fn the_newest_numbers_win_and_a_new_window_starts_empty() {
        let now = 1_000_000_000;
        let account = |name: &str, age: i64, used: f64, resets: i64| Account {
            id: name.to_lowercase(),
            name: name.into(),
            checked: now - age,
            limits: vec![Limit { name: "Week".into(), used, resets: Some(now + resets), lasts: Some(WEEK) }],
        };
        let found = [account("Grok", 9 * DAY, 64.0, -DAY), account("Cursor", 0, 1.0, DAY), account("Codex", 60, 70.0, -1), account("Claude", 90, 20.0, DAY), account("Claude", 30, 25.0, DAY)];
        let all = settle(found.into_iter(), now);
        let said: Vec<_> = all.iter().map(|a| (a.name.as_str(), a.limits[0].used, a.limits[0].resets.is_some())).collect();
        assert_eq!(said, [("Claude", 25.0, true), ("Codex", 0.0, false), ("Cursor", 1.0, true)]);
    }

    #[test]
    fn the_pace_says_when_it_runs_out() {
        let now = 1_000_000_000;
        let limit = |used: f64, left: i64| Limit { name: String::new(), used, resets: Some(now + left), lasts: Some(5 * 3600) };
        // 80 % in the first three hours: the rest lasts 45 minutes more.
        assert_eq!(limit(80.0, 2 * 3600).runs_out(now), Some(now + 45 * 60));
        assert_eq!(limit(50.0, 2 * 3600).runs_out(now), None, "it lasts");
        assert_eq!(limit(12.0, 5 * 3600 - 60).runs_out(now), None, "a minute says nothing");
    }

    #[test]
    fn claudes_status_becomes_a_line() {
        let given = r#"{"model": {"display_name": "Opus"}, "context_window": {"used_percentage": 12.4}}"#;
        assert_eq!(claude_status(given).unwrap(), "Opus · context 12%");
        let kept = r#"{"checked": 5, "five_hour": {"used_percentage": 23.5, "resets_at": 7}, "seven_day": null}"#;
        assert_eq!(claude(kept).unwrap().limits[0].used, 23.5);
    }
}
