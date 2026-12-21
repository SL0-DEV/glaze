//! Per-environment streams keep independent sequence numbers. Only their display data is joined.
use crate::t3::{History, Limit, Snapshot};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Deserialize)]
pub struct Machine {
    pub id: String,
    pub label: String,
    pub url: String,
}

impl Machine {
    pub fn list(settings: &Value) -> Vec<Self> {
        let mut ids = BTreeSet::new();
        let machines: Vec<Self> = settings["machines"]
            .as_str()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        machines
            .into_iter()
            .filter(|m| {
                !m.id.is_empty()
                    && m.id.len() <= 96
                    && m.id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                    && m.url.strip_prefix("https://").is_some_and(|host| {
                        !host.is_empty()
                            && host
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b))
                    })
                    && ids.insert(m.id.clone())
            })
            .take(7)
            .collect()
    }

    pub fn token(&self, stored: &str) -> Option<String> {
        #[derive(Deserialize)]
        struct Grant {
            url: String,
            token: String,
        }
        let grant: Grant = serde_json::from_str(stored).ok()?;
        (self.url == grant.url
            && !grant.token.is_empty()
            && grant.token.bytes().all(|b| b.is_ascii_graphic()))
        .then_some(grant.token)
    }

    /// Preserve real ids in deep links. Namespacing also keeps two peers with the same
    /// thread id from sharing a parent, a link, or a local approval action.
    pub fn append(&self, dest: &mut Snapshot, src: &Snapshot, now: i64) {
        let key = |id: &str| format!("@{}/{id}", self.id);
        // Idle history can contain thousands of entries. Only copy rows the faces
        // can display, including parents kept active by their children.
        let groups = crate::faces::groups(src, now);
        for thread in groups.iter().flat_map(|(top, _, children)| {
            std::iter::once(*top).chain(children.iter().map(|(child, _)| *child))
        }) {
            let Some(link) = src.thread_link(&thread.id) else {
                continue;
            };
            let mut row = thread.clone();
            row.id = key(&thread.id);
            if let Some(detail) = src.details.get(&thread.id) {
                let mut detail = detail.clone();
                detail.parent_id = detail.parent_id.as_deref().map(key);
                dest.details.insert(row.id.clone(), detail);
            }
            dest.remote
                .insert(row.id.clone(), (self.label.clone(), link));
            dest.threads.push(row);
        }
        dest.limits.extend(src.limits.iter().cloned());
    }
}

/// Match by T3's account and workspace identity, never by plan, name or meter value.
/// A hub without a workspace can join a single known workspace, but not pick between two.
pub fn pool(limits: &mut Vec<Limit>) {
    let identity = |l: &Limit| {
        let key = l.email.as_deref().map(str::trim).filter(|e| !e.is_empty())
            .map(|e| format!("mail/{}", e.to_lowercase()))
            .or_else(|| l.fingerprint.as_ref().filter(|f| !f.is_empty()).map(|f| format!("id/{f}")))
            .unwrap_or_else(|| format!("instance/{}", l.instance));
        (l.driver.clone(), key)
    };
    let mut workspaces = BTreeMap::<_, BTreeSet<_>>::new();
    for row in limits.iter() {
        if let Some(workspace) = &row.workspace {
            workspaces.entry(identity(row)).or_default().insert(workspace.clone());
        }
    }
    let mut accounts = BTreeMap::new();
    let mut seen = BTreeMap::new();
    let mut out: Vec<Limit> = Vec::new();
    for mut row in limits.drain(..) {
        let mut key = identity(&row);
        if row.workspace.is_none() {
            if let Some(choices) = workspaces.get(&key) {
                if choices.len() == 1 {
                    row.workspace = choices.first().cloned();
                } else {
                    key.1 = format!("instance/{}", row.instance);
                }
            }
        }
        let window = if row.window_id.is_empty() { &row.window } else { &row.window_id };
        let next = accounts.len();
        row.account_index = *accounts.entry((key, row.workspace.clone())).or_insert(next);
        let index = (row.account_index, row.kind.clone(), window.clone());
        if let Some(&pos) = seen.get(&index) {
            let old: &mut Limit = &mut out[pos];
            let rank = |l: &Limit| (l.checked_ms, l.resets_at.as_deref()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()), l.used_permille);
            // A refreshed hub reading must not replace a user's local alias with an email.
            if old.account.is_empty() || old.account.contains('@') && !row.account.is_empty() && !row.account.contains('@') {
                old.account.clone_from(&row.account);
            }
            if old.accent_color.is_none() { old.accent_color.clone_from(&row.accent_color); }
            if old.plan.is_none() { old.plan.clone_from(&row.plan); }
            if rank(&row) > rank(old) {
                old.checked_ms = row.checked_ms;
                old.resets_at = row.resets_at;
                old.duration_mins = row.duration_mins;
                old.used_permille = row.used_permille;
                old.window = row.window;
            }
            continue;
        }
        seen.insert(index, out.len());
        out.push(row);
    }
    *limits = out;
}

#[derive(Default)]
pub struct Report {
    parts: Vec<Part>,
    pub partial: bool,
}

struct Part {
    fingerprint: String,
    rank: (u8, i64),
    history: History,
}

impl Report {
    /// Keep just the compact daily totals for each data source. Raw usage buckets can be
    /// very large and the guest shares one memory budget across all its connections.
    pub fn read(mut value: Value, days: &[String], environment: &str) -> Option<Self> {
        let mut report = Self::default();
        let read = value["readAt"]
            .as_str()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map_or(0, |d| d.timestamp_millis());
        let sources = value["sources"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut by_provider = BTreeMap::<String, Vec<(usize, String)>>::new();
        for (i, source) in sources.iter().enumerate() {
            let f = &source["fingerprint"];
            if let Some(provider) = f["provider"].as_str() {
                by_provider
                    .entry(provider.to_owned())
                    .or_default()
                    .push((i, f["resolvedHomePath"].as_str().unwrap_or_default().into()));
            }
            report.partial |= matches!(source["status"].as_str(), Some("failed" | "partial"))
                || source["refreshing"] == true;
        }
        let mut pieces = BTreeMap::<Option<usize>, Vec<Value>>::new();
        for bucket in value.get_mut("buckets")?.as_array_mut()?.drain(..) {
            let source = by_provider
                .get(bucket["provider"].as_str()?)
                .and_then(|list| {
                    match bucket["sourcePath"].as_str() {
                        Some(path) => list.iter().find(|(_, p)| p == path),
                        None if list.len() == 1 => list.first(),
                        None => None,
                    }
                    .map(|(i, _)| *i)
                });
            pieces.entry(source).or_default().push(bucket);
        }
        for (index, buckets) in pieces {
            let source = index.map(|i| &value["sources"][i]);
            let f = &source.unwrap_or(&Value::Null)["fingerprint"];
            let fingerprint = if ["hostId", "provider", "resolvedHomePath", "volumeId"]
                .iter()
                .all(|k| f[*k].is_string())
            {
                json!([
                    f["hostId"],
                    f["provider"],
                    f["resolvedHomePath"],
                    f["volumeId"]
                ])
                .to_string()
            } else {
                format!("{environment}/{index:?}")
            };
            let quality = match source.and_then(|s| s["status"].as_str()) {
                Some("missing") => continue,
                Some("failed") => 0,
                Some("partial") => 1,
                _ => 2,
            };
            let mut state = Snapshot::default();
            let mut part = json!({"sources":source.into_iter().collect::<Vec<_>>()});
            part["buckets"] = Value::Array(buckets);
            state.history(&part, days.to_vec(), days.last()?);
            report.parts.push(Part {
                fingerprint,
                rank: (quality, read),
                history: state.history?,
            });
        }
        Some(report)
    }
}

/// Prefer a complete scan, then the newest. Never combine different 30-day windows.
pub fn combined<'a>(reports: impl Iterator<Item = &'a Report>, days: &[String]) -> Option<History> {
    let mut chosen = BTreeMap::<&str, &Part>::new();
    let mut answered = false;
    for report in reports {
        answered = true;
        for part in &report.parts {
            if part.history.days == days {
                chosen
                    .entry(&part.fingerprint)
                    .and_modify(|old| {
                        if part.rank > old.rank {
                            *old = part;
                        }
                    })
                    .or_insert(part);
            }
        }
    }
    if !answered {
        return None;
    }
    let mut result = History {
        days: days.to_vec(),
        ..Default::default()
    };
    for part in chosen.into_values() {
        let h = &part.history;
        result.uncached += h.uncached;
        result.cached += h.cached;
        result.cache_write += h.cache_write;
        result.output += h.output;
        result.savings_microusd += h.savings_microusd;
        for (a, b) in result.cost_by_type.iter_mut().zip(h.cost_by_type) {
            *a += b;
        }
        for row in &h.providers {
            if let Some(sum) = result
                .providers
                .iter_mut()
                .find(|p| p.provider == row.provider)
            {
                for (a, b) in sum.cost.iter_mut().zip(&row.cost) {
                    *a += b;
                }
                for (a, b) in sum.tokens.iter_mut().zip(&row.tokens) {
                    *a += b;
                }
                sum.sessions += row.sessions;
                sum.sessions_distinct &= row.sessions_distinct;
            } else {
                result.providers.push(row.clone());
            }
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::t3::{Thread, ThreadDetail};

    #[test]
    fn reports_claim_sources_once_and_combine_other_machines_and_days() {
        let days = vec!["2026-12-20".to_owned(), "2026-12-21".to_owned()];
        let read = |host: &str, quality: &str, dollars: u32| {
            Report::read(json!({
            "sources":[{"fingerprint":{"provider":"codex","hostId":host,"volumeId":"1","resolvedHomePath":"/home"},
                "status":quality,"distinctSessions":2}],
            "buckets":[
                {"provider":"codex","sourcePath":"/home","day":days[0],"sessions":2,"costUsd":dollars,
                    "totals":{"outputTokens":100,"reasoningTokens":50}},
                {"provider":"codex","sourcePath":"/home","day":days[1],"sessions":2,"costUsd":1}]
        }), &days, "env").unwrap()
        };
        let reports = [
            read("one", "partial", 50),
            read("two", "ok", 3),
            read("one", "ok", 2),
        ];
        let history = combined(reports.iter(), &days).unwrap();
        assert_eq!(history.providers.len(), 1);
        let row = &history.providers[0];
        assert_eq!(row.cost, [5_000_000, 2_000_000]);
        assert_eq!(row.tokens, [200, 0]);
        assert_eq!(row.sessions, 4);
        assert!(row.sessions_distinct);
        assert!(combined([].iter(), &days).is_none());
    }

    #[test]
    fn account_matching_uses_identity_and_preserves_unrelated_windows() {
        let account = |email: &str, window: &str, used| Limit {
            driver: "codex".into(),
            email: Some(email.into()),
            window: window.into(),
            used_permille: used,
            ..Default::default()
        };
        let mut rows = vec![
            account("User@example.com", "Week", 300),
            account("user@example.com", "Week", 400),
            account("user@example.com", "Day", 500),
            account("another@example.com", "Week", 200),
        ];
        pool(&mut rows);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].used_permille, 400);
    }

    #[test]
    fn grants_bind_to_the_chosen_host_and_repeated_ids_do_not_create_sockets() {
        let settings = json!({"machines":json!([
            {"id":"laptop","label":"Laptop","url":"https://good.test"},
            {"id":"laptop","label":"Laptop","url":"https://other.test"},
            {"id":"bad","label":"Other","url":"http://other.test"}
        ]).to_string()});
        let list = Machine::list(&settings);
        assert_eq!(list.len(), 1);
        let grant = json!({"url":"https://other.test","token":"fixture"}).to_string();
        assert!(list[0].token(&grant).is_none());
    }

    #[test]
    fn remote_requests_are_open_only_even_when_local_approvals_are_allowed() {
        let peer = Machine {
            id: "b".into(),
            label: "Other".into(),
            url: "https://b.test".into(),
        };
        let mut local = Snapshot {
            environment_id: Some("here".into()),
            permissions: vec!["orchestration:operate".into()],
            ..Default::default()
        };
        let mut remote = Snapshot {
            environment_id: Some("b".into()),
            ..Default::default()
        };
        let thread: Thread = serde_json::from_value(json!({"id":"same","projectId":"p","title":"Other",
            "providerInstanceId":"codex","status":"waiting","pendingRuntimeRequest":{"id":"rq","kind":"command"},
            "updatedAt":"2026-12-20T10:00:00Z"})).unwrap();
        remote.threads.push(thread);
        remote
            .details
            .insert("same".into(), ThreadDetail::default());
        peer.append(&mut local, &remote, 0);
        assert_eq!(local.remote["@b/same"].1, "t3code://threads/b/same");
        let snapshot = crate::Snapshot {
            availability: crate::Availability::Live,
            data: Some(crate::Data::T3(local)),
        };
        let face = crate::faces::face(
            "attention",
            glaze_plugin_sdk::SizeClass::Large,
            &snapshot,
            &Default::default(),
            0,
        );
        let view = serde_json::to_string(&face).unwrap();
        assert!(view.contains("thread:@b/same"));
        assert!(!view.contains("approve:") && !view.contains("deny:"));
    }
}
