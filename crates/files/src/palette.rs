//! Fuzzy command palette (Ctrl+Shift+P / Ctrl+K) over commands, open tabs, pins and recent folders.
//! With the assistant enabled, an unmatched sentence offers Ask, producing only a previewed search,
//! batch rename or move into new subfolders of the current folder.
use crate::{
    app::{App, Command, Field},
    batch_rename::AssistPlan,
    model::{Column, Entry},
    shell,
};
use anyhow::Result;
use glaze_ui::{icons::Icon, theme::Motion, *};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    time::Instant,
};

pub const BASE: u32 = 8400;

#[derive(Clone, Debug)]
pub enum EntryKind {
    Command(Command),
    Navigate(String),
    SwitchTab(usize),
    OpenBatchRename,
}

#[derive(Clone, Debug)]
pub struct PaletteItem {
    pub group: &'static str,
    pub label: String,
    pub subtitle: Option<String>,
    pub shortcut: Option<&'static str>,
    pub icon: Icon,
    pub kind: EntryKind,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    FocusInput,
    Run(usize),
    AskAssistant,
    ApplyProposal,
    DropProposal,
}

#[derive(Clone, Debug, Deserialize)]
pub struct MoveSpec {
    pub name: String,
    pub subfolder: String,
}

#[derive(Debug, Deserialize)]
pub struct AssistantReply {
    pub kind: String,
    pub summary: Option<String>,
    pub query: Option<String>,
    pub rename: Option<AssistPlan>,
    pub moves: Option<Vec<MoveSpec>>,
}

#[derive(Clone, Debug)]
pub enum Proposal {
    Search {
        summary: String,
        query: String,
    },
    Move {
        summary: String,
        folder: String,
        /// Validated `(source_path, display_name, relative_subfolder)` entries.
        moves: Vec<(String, String, String)>,
        skipped: usize,
    },
}

pub enum Update {
    Reply(AssistantReply),
    Error(String),
}

pub struct Palette {
    pub query: String,
    pub items: Vec<PaletteItem>,
    pub highlighted: usize,
    pub scroll: Scroll,
    pub provider: Option<&'static str>,
    pub asking: bool,
    pub error: Option<String>,
    pub proposal: Option<Proposal>,
    pub actions: Vec<Action>,
    pub input_rect: Rect,
}

/// Case-insensitive fuzzy subsequence score. Higher is better; `None` means no match.
pub fn fuzzy_score(haystack: &str, query: &str) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let h = haystack.to_lowercase();
    if let Some(pos) = h.find(&q) {
        let boundary = pos == 0
            || h[..pos]
                .chars()
                .next_back()
                .is_some_and(|c| !c.is_alphanumeric());
        return Some(
            10_000
                + if pos == 0 {
                    500
                } else if boundary {
                    250
                } else {
                    0
                }
                - pos as i32,
        );
    }
    let mut score = 0i32;
    let mut prev_idx: Option<usize> = None;
    let mut start = 0usize;
    for qc in q.chars() {
        let rest = &h[start..];
        let rel = rest.find(qc)?;
        let idx = start + rel;
        let boundary = idx == 0
            || h[..idx]
                .chars()
                .next_back()
                .is_some_and(|c| !c.is_alphanumeric());
        if prev_idx.is_some_and(|p| idx == p + 1) {
            score += 30;
        } else if boundary {
            score += 20;
        } else {
            score += 5;
        }
        prev_idx = Some(idx);
        start = idx + qc.len_utf8();
    }
    Some(score - (h.len() as i32).min(400))
}

/// Validate a proposed relative subfolder under the current folder. Rejects absolute paths,
/// drives, `..`, and illegal Windows filename characters.
pub fn validate_subfolder(raw: &str) -> Option<String> {
    let cleaned = raw.trim().replace('/', "\\");
    let cleaned = cleaned.trim_matches('\\');
    if cleaned.is_empty() || cleaned.contains(':') {
        return None;
    }
    let mut parts = Vec::new();
    for part in cleaned.split('\\') {
        if part.is_empty() || part == "." || part == ".." || shell::validate_name(part).is_err() {
            return None;
        }
        parts.push(part);
    }
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    Some(parts.join("\\"))
}

/// Convert raw assistant moves into validated `(source_path, name, subfolder)` rows scoped strictly
/// to the current folder's existing entries.
pub fn validate_moves(
    folder: &str,
    entries: &[Entry],
    raw: &[MoveSpec],
) -> (Vec<(String, String, String)>, usize) {
    let by_name: HashMap<String, &Entry> =
        entries.iter().map(|e| (e.name.to_lowercase(), e)).collect();
    let mut used = HashSet::new();
    let mut out = Vec::new();
    let mut skipped = 0;
    for spec in raw {
        let Some(sub) = validate_subfolder(&spec.subfolder) else {
            skipped += 1;
            continue;
        };
        let key = spec.name.trim().to_lowercase();
        let Some(entry) = by_name.get(&key) else {
            skipped += 1;
            continue;
        };
        if !used.insert(key) || shell::drive_root(&entry.path) {
            skipped += 1;
            continue;
        }
        // Refuse moving a folder into itself or a conflicting non-directory top component.
        let top = sub.split('\\').next().unwrap_or("");
        if entry.directory && top.eq_ignore_ascii_case(&entry.name) {
            skipped += 1;
            continue;
        }
        if by_name
            .get(&top.to_lowercase())
            .is_some_and(|existing| !existing.directory)
        {
            skipped += 1;
            continue;
        }
        if !shell::same_parent(&entry.path, folder) {
            skipped += 1;
            continue;
        }
        out.push((entry.path.clone(), entry.name.clone(), sub));
    }
    (out, skipped)
}

pub fn assist_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "kind": { "type": "string", "enum": ["search", "batch_rename", "move"] },
            "summary": { "type": ["string", "null"] },
            "query": { "type": ["string", "null"] },
            "rename": {
                "type": ["object", "null"],
                "properties": {
                    "find": { "type": ["string", "null"] },
                    "replace": { "type": ["string", "null"] },
                    "regex": { "type": ["boolean", "null"] },
                    "prefix": { "type": ["string", "null"] },
                    "suffix": { "type": ["string", "null"] },
                    "number": { "type": ["boolean", "null"] },
                    "start": { "type": ["integer", "null"] },
                    "pad": { "type": ["integer", "null"] },
                    "date": { "type": ["string", "null"], "enum": ["none", "prefix", "suffix", null] },
                    "case": { "type": ["string", "null"], "enum": ["keep", "lower", "upper", "title", null] },
                    "extension": { "type": ["string", "null"] },
                    "names": { "type": ["array", "null"], "items": { "type": "string" } }
                },
                "required": ["find", "replace", "regex", "prefix", "suffix", "number", "start", "pad", "date", "case", "extension", "names"],
                "additionalProperties": false
            },
            "moves": {
                "type": ["array", "null"],
                "items": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "subfolder": { "type": "string" }
                    },
                    "required": ["name", "subfolder"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["kind", "summary", "query", "rename", "moves"],
        "additionalProperties": false
    })
}

impl Palette {
    pub fn new(items: Vec<PaletteItem>, motion: &Motion) -> Self {
        Self {
            query: String::new(),
            items,
            highlighted: 0,
            scroll: Scroll::new(motion),
            provider: glaze_assist::ready(),
            asking: false,
            error: None,
            proposal: None,
            actions: Vec::new(),
            input_rect: Rect::default(),
        }
    }

    pub fn filtered(&self) -> Vec<usize> {
        let mut scored: Vec<(i32, usize)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                let mut best = fuzzy_score(&item.label, &self.query);
                if let Some(sub) = &item.subtitle
                    && let Some(s) = fuzzy_score(sub, &self.query)
                {
                    best = Some(best.map_or(s - 50, |b| b.max(s - 50)));
                }
                if let Some(s) = fuzzy_score(item.group, &self.query) {
                    best = Some(best.map_or(s - 100, |b| b.max(s - 100)));
                }
                best.map(|s| (s, i))
            })
            .collect();
        if !self.query.trim().is_empty() {
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        }
        scored.into_iter().map(|(_, i)| i).collect()
    }

    pub fn action(&self, id: u32) -> Option<Action> {
        self.actions.get(id.checked_sub(BASE)? as usize).copied()
    }
}

fn push_id(actions: &mut Vec<Action>, a: Action) -> u32 {
    let n = actions.len();
    actions.push(a);
    BASE + n as u32
}

pub fn draw(f: &mut Frame<'_>, pal: &mut Palette, editor: &TextField, bounds: Rect) {
    let s = f.s;
    let px = |v: f32| (v * s).round();
    let c = f.theme.color;
    let mut actions = Vec::new();

    f.fill(bounds, 0.0, c.shadow.with_alpha(0.32));
    let pw = px(560.0).min(bounds.width() - px(32.0));
    let matches_preview = pal.filtered();
    let wanted_h = if let Some(prop) = &pal.proposal {
        match prop {
            Proposal::Search { .. } => px(220.0),
            Proposal::Move { moves, .. } => px(160.0 + (moves.len().min(8) as f32) * 34.0),
        }
    } else if matches_preview.is_empty() {
        px(164.0)
    } else {
        px(470.0)
    };
    let ph = wanted_h.min(bounds.height() - px(56.0));
    let top =
        (bounds.top + px(68.0)).min((bounds.bottom - ph - px(16.0)).max(bounds.top + px(12.0)));
    let panel = Rect::new(
        (bounds.left + (bounds.width() - pw) / 2.0).round(),
        top.round(),
        pw,
        ph,
    );
    f.push(Op::Shadow {
        rect: panel,
        radius: px(14.0),
        spread: px(16.0),
        drop: px(8.0),
        color: c.shadow.with_alpha(c.shadow.a * 0.36),
    });
    f.fill(panel, px(14.0), c.elevated.with_alpha(1.0));
    f.list.hits.clear();

    let inner = panel.inset(Insets::all(px(14.0)));
    if let Some(proposal) = pal.proposal.clone() {
        draw_proposal(f, pal, &proposal, inner, &mut actions);
        pal.actions = actions;
        pal.input_rect = Rect::default();
        return;
    }

    let (search_r, rest) = inner.take_top(px(38.0), px(10.0));
    let input_id = push_id(&mut actions, Action::FocusInput);
    let inner_field = f.field_frame(
        search_r,
        if pal.provider.is_some() {
            "Type a command, folder, tab, or ask…"
        } else {
            "Type a command, folder or tab…"
        },
        pal.query.is_empty(),
        true,
        Some(Icon::Search),
    );
    let line = f.line(TextRole::Body).min(inner_field.height());
    let box_r = Rect::new(
        inner_field.left,
        (inner_field.top + (inner_field.height() - line) / 2.0).round(),
        inner_field.width(),
        line,
    );
    editor.set_rect(box_r);
    f.push(Op::TextField {
        rect: box_r,
        field: editor.clone(),
        revision: editor.revision(),
    });
    f.hit(
        input_id,
        search_r,
        Role::TextInput,
        "Command palette search",
        true,
        None,
    );
    pal.input_rect = box_r;

    let (foot, list_area) = rest.take_bottom(px(24.0), px(6.0));
    f.separator(inner.left, inner.right, foot.top - px(3.0));
    if let Some(err) = &pal.error {
        f.text_in(foot, err, TextRole::Footnote, c.destructive, Align::Start);
    } else if pal.asking {
        f.text_in(
            foot,
            "Asking…",
            TextRole::Footnote,
            c.secondary,
            Align::Start,
        );
    } else {
        f.text_in(
            foot,
            "↑↓ Move   ·   Enter Run   ·   Esc Close",
            TextRole::Footnote,
            c.tertiary,
            Align::Start,
        );
    }

    let matches = pal.filtered();
    if matches.is_empty() {
        if let Some(provider) = pal.provider
            && !pal.query.trim().is_empty()
        {
            let row = list_area.take_top(px(58.0), 0.0).0;
            let ask_id = push_id(&mut actions, Action::AskAssistant);
            f.fill(row, px(8.0), c.accent_wash);
            f.wash(ask_id, row, px(8.0), !pal.asking);
            let row_in = row.inset(Insets::xy(px(12.0), px(6.0)));
            let (sym, text_r) = row_in.take_left(px(24.0), px(10.0));
            f.icon(sym, Icon::Sparkles, 18.0, c.accent);
            let (top_r, bot_r) = text_r.take_top(px(24.0), 0.0);
            f.text_in(
                top_r,
                &format!(
                    "{}: \"{}\"",
                    if pal.asking { "Asking" } else { "Ask" },
                    pal.query.trim()
                ),
                TextRole::Headline,
                c.label,
                Align::Start,
            );
            f.text_in(
                bot_r,
                &format!("Send this folder’s file names to {provider} · preview before applying"),
                TextRole::Footnote,
                c.secondary,
                Align::Start,
            );
            f.hit(
                ask_id,
                row,
                Role::Button,
                &format!("Ask {provider} to search, rename or sort this folder"),
                !pal.asking,
                None,
            );
        } else {
            let center = list_area.place(list_area.width(), px(92.0), Align::Center, Align::Center);
            f.empty(
                center,
                Some(Icon::Search),
                "No matching commands",
                Some("Try another keyword, folder or tab name."),
            );
        }
        pal.actions = actions;
        return;
    }

    pal.highlighted = pal.highlighted.min(matches.len().saturating_sub(1));
    let now = Instant::now();
    let show_groups = pal.query.trim().is_empty();
    f.scroll(list_area, &pal.scroll, now, |f, origin| {
        let mut y = origin.y;
        let mut last_group = "";
        for (pos, &item_idx) in matches.iter().enumerate() {
            let item = &pal.items[item_idx];
            if show_groups && item.group != last_group {
                last_group = item.group;
                let hdr = Rect::new(
                    origin.x + px(8.0),
                    y + px(4.0),
                    list_area.width() - px(16.0),
                    px(22.0),
                );
                if hdr.intersects(&list_area) {
                    f.text_in(
                        hdr,
                        item.group,
                        TextRole::Footnote,
                        c.tertiary,
                        Align::Start,
                    );
                }
                y += px(26.0);
            }
            let h = if item.subtitle.is_some() {
                px(48.0)
            } else {
                px(36.0)
            };
            let r = Rect::new(origin.x, y, list_area.width(), h);
            y += h + px(2.0);
            if !r.intersects(&list_area) {
                continue;
            }
            let hit = push_id(&mut actions, Action::Run(item_idx));
            let selected = pos == pal.highlighted;
            if selected {
                f.fill(r, px(7.0), c.accent_wash);
            }
            f.wash(hit, r, px(7.0), true);
            let mut row_in = r.inset(Insets::xy(px(10.0), 0.0));
            if let Some(shortcut) = item.shortcut {
                let sw = f.text.measure(shortcut, &f.font(TextRole::Footnote)).0 + px(12.0);
                let (key_r, rest) = row_in.take_right(sw, px(8.0));
                row_in = rest;
                let pill = key_r.place(sw, px(22.0), Align::End, Align::Center);
                f.fill(pill, px(5.0), c.well);
                f.text_in(
                    pill,
                    shortcut,
                    TextRole::Footnote,
                    c.secondary,
                    Align::Center,
                );
            } else if !show_groups {
                let gw = f.text.measure(item.group, &f.font(TextRole::Footnote)).0 + px(6.0);
                let (grp_r, rest) = row_in.take_right(gw, px(8.0));
                row_in = rest;
                f.text_in(
                    grp_r,
                    item.group,
                    TextRole::Footnote,
                    c.tertiary,
                    Align::End,
                );
            }
            let (sym, text_r) = row_in.take_left(px(22.0), px(10.0));
            f.icon(
                sym,
                item.icon,
                16.0,
                if selected { c.accent } else { c.secondary },
            );
            if let Some(sub) = &item.subtitle {
                let (t_r, s_r) = text_r
                    .inset(Insets::xy(0.0, px(5.0)))
                    .take_top(px(20.0), 0.0);
                f.text_in(t_r, &item.label, TextRole::Body, c.label, Align::Start);
                f.text_in(s_r, sub, TextRole::Footnote, c.tertiary, Align::Start);
            } else {
                f.text_in(text_r, &item.label, TextRole::Body, c.label, Align::Start);
            }
            f.hit(
                hit,
                r,
                Role::ListBoxOption,
                &item.label,
                true,
                Some(selected),
            );
        }
        y - origin.y
    });
    pal.actions = actions;
}

fn draw_proposal(
    f: &mut Frame<'_>,
    pal: &Palette,
    proposal: &Proposal,
    inner: Rect,
    actions: &mut Vec<Action>,
) {
    let s = f.s;
    let px = |v: f32| (v * s).round();
    let c = f.theme.color;
    let (head, body) = inner.take_top(px(34.0), px(10.0));
    let (close, title) = head.take_right(px(34.0), px(8.0));
    let close_id = push_id(actions, Action::DropProposal);
    f.quiet_icon_button(close_id, close, Icon::Close, "Back (Esc)", true, false);
    let heading = match proposal {
        Proposal::Search { .. } => "Preview search",
        Proposal::Move { .. } => "Preview folder organization",
    };
    f.text_in(title, heading, TextRole::Title3, c.label, Align::Start);

    let (foot, body) = body.take_bottom(px(36.0), px(10.0));
    f.separator(inner.left, inner.right, foot.top - px(5.0));
    let apply_label = match proposal {
        Proposal::Search { .. } => "Run search",
        Proposal::Move { .. } => "Move files",
    };
    let apply_w = f.button_size(apply_label, false).0.max(px(108.0));
    let drop_w = f.button_size("Drop", false).0.max(px(78.0));
    let (apply_r, foot_rest) = foot.take_right(apply_w, px(8.0));
    let (drop_r, note_r) = foot_rest.take_right(drop_w, px(12.0));
    let apply_id = push_id(actions, Action::ApplyProposal);
    let drop_id = push_id(actions, Action::DropProposal);
    let can_apply = match proposal {
        Proposal::Search { query, .. } => !query.trim().is_empty(),
        Proposal::Move { moves, .. } => !moves.is_empty(),
    };
    f.button(
        apply_id,
        apply_r,
        apply_label,
        None,
        ButtonKind::Filled,
        can_apply,
    );
    f.button(drop_id, drop_r, "Drop", None, ButtonKind::Gray, true);

    match proposal {
        Proposal::Search { summary, query } => {
            f.text_in(
                note_r,
                "Opens in the search box",
                TextRole::Footnote,
                c.secondary,
                Align::Start,
            );
            let (s_r, q_r) = body.take_top(px(28.0), px(10.0));
            f.text_in(s_r, summary, TextRole::Body, c.secondary, Align::Start);
            let card = q_r.take_top(px(44.0), 0.0).0;
            f.fill(card, px(8.0), c.well);
            f.text_in(
                card.inset(Insets::xy(px(12.0), 0.0)),
                query,
                TextRole::Headline,
                c.label,
                Align::Start,
            );
        }
        Proposal::Move {
            summary,
            moves,
            skipped,
            ..
        } => {
            let mut folders = BTreeMap::<&str, usize>::new();
            for (_, _, sub) in moves {
                *folders.entry(sub.as_str()).or_default() += 1;
            }
            let note = if *skipped > 0 {
                format!(
                    "{} moves into {} folders · {} skipped · one undo",
                    moves.len(),
                    folders.len(),
                    skipped
                )
            } else {
                format!(
                    "{} moves into {} folders · one undo",
                    moves.len(),
                    folders.len()
                )
            };
            f.text_in(note_r, &note, TextRole::Footnote, c.secondary, Align::Start);
            let (sum_r, list_r) = body.take_top(px(26.0), px(8.0));
            f.text_in(sum_r, summary, TextRole::Callout, c.secondary, Align::Start);
            let row_h = px(34.0);
            f.scroll(list_r, &pal.scroll, Instant::now(), |f, origin| {
                let mut y = origin.y;
                for (i, (_, name, sub)) in moves.iter().enumerate() {
                    let r = Rect::new(origin.x, y, list_r.width(), row_h);
                    y += row_h;
                    if !r.intersects(&list_r) {
                        continue;
                    }
                    if i > 0 {
                        f.separator(r.left + px(4.0), r.right - px(4.0), r.top);
                    }
                    let (dst_r, src_r) = r
                        .inset(Insets::xy(px(6.0), 0.0))
                        .take_right(r.width() * 0.45, px(12.0));
                    f.text_in(src_r, name, TextRole::Callout, c.label, Align::Start);
                    f.text_in(
                        dst_r,
                        &format!("→  {sub}\\"),
                        TextRole::Callout,
                        c.accent,
                        Align::End,
                    );
                }
                y - origin.y
            });
        }
    }
}

impl App {
    pub fn build_palette_items(&self) -> Vec<PaletteItem> {
        let mut items = Vec::new();
        items.push(PaletteItem {
            group: "Commands",
            label: "Storage · Show what takes space".into(),
            subtitle: None,
            shortcut: None,
            icon: crate::storage::SYMBOL,
            kind: EntryKind::Command(Command::Storage),
        });
        if self.selection.items.len() > 1 && self.can_modify_selection() {
            items.push(PaletteItem {
                group: "Commands",
                label: "Batch rename selected items…".into(),
                subtitle: Some(format!("{} items selected", self.selection.items.len())),
                shortcut: Some("F2"),
                icon: Icon::Edit,
                kind: EntryKind::OpenBatchRename,
            });
        } else if self.entries.len() > 1 && self.location.as_ref().is_some_and(|l| l.filesystem) {
            items.push(PaletteItem {
                group: "Commands",
                label: "Batch rename items in this folder…".into(),
                subtitle: Some("Select items or rename all files here".into()),
                shortcut: Some("F2"),
                icon: Icon::Edit,
                kind: EntryKind::OpenBatchRename,
            });
        }
        items.push(PaletteItem {
            group: "Commands",
            label: "Open the Recycle Bin".into(),
            subtitle: Some("Restore what was deleted".into()),
            shortcut: None,
            icon: Icon::Delete,
            kind: EntryKind::Navigate(crate::trash::PATH.into()),
        });
        let mut cmd =
            |label: &str, shortcut: Option<&'static str>, icon: Icon, command: Command| {
                items.push(PaletteItem {
                    group: "Commands",
                    label: label.into(),
                    subtitle: None,
                    shortcut,
                    icon,
                    kind: EntryKind::Command(command),
                });
            };
        cmd(
            "New folder…",
            Some("Ctrl+Shift+N"),
            Icon::Add,
            Command::NewFolder,
        );
        cmd("New text file…", None, Icon::File, Command::NewFile);
        cmd("Full screen", Some("F11"), Icon::Window, Command::Fullscreen);
        cmd("New tab", Some("Ctrl+T"), Icon::Add, Command::OpenTab);
        cmd(
            "Duplicate tab",
            Some("Ctrl+Shift+K"),
            Icon::Copy,
            Command::DuplicateTab(self.active_tab),
        );
        cmd(
            "Close tab",
            Some("Ctrl+W"),
            Icon::Close,
            Command::CloseTab(self.active_tab),
        );
        cmd(
            "Reopen closed tab",
            Some("Ctrl+Shift+T"),
            Icon::Undo,
            Command::ReopenTab,
        );
        cmd(
            "New window",
            Some("Ctrl+N"),
            Icon::Window,
            Command::NewWindow,
        );
        cmd(
            "View: Details",
            Some("Ctrl+Shift+6"),
            Icon::Layers,
            Command::Details,
        );
        cmd(
            "View: Icons",
            Some("Ctrl+Shift+2"),
            Icon::Grid,
            Command::Icons,
        );
        cmd(
            "View: Columns",
            Some("Ctrl+Shift+3"),
            crate::pane::SPLIT_ICON,
            Command::Columns,
        );
        cmd(
            "Icons: Larger",
            Some("Ctrl++"),
            Icon::Add,
            Command::IconZoom(1),
        );
        cmd(
            "Icons: Smaller",
            Some("Ctrl+-"),
            Icon::Remove,
            Command::IconZoom(-1),
        );
        cmd(
            "Icons: Default size",
            Some("Ctrl+0"),
            Icon::Refresh,
            Command::IconZoom(0),
        );
        cmd(
            "Details: Compact rows",
            None,
            Icon::Controls,
            Command::Density(crate::model::Density::Compact),
        );
        cmd(
            "Details: Comfortable rows",
            None,
            Icon::Controls,
            Command::Density(crate::model::Density::Comfortable),
        );
        cmd(
            "Toggle second pane",
            Some("F6"),
            crate::pane::SPLIT_ICON,
            Command::Split,
        );
        if self.split.is_some() {
            cmd(
                "Copy to other pane",
                Some("Shift+F5"),
                Icon::Copy,
                Command::CopyOther,
            );
            cmd(
                "Move to other pane",
                Some("Shift+F6"),
                Icon::Move,
                Command::MoveOther,
            );
        }
        cmd(
            "Toggle preview pane",
            Some("Alt+P"),
            Icon::Eye,
            Command::Preview,
        );
        cmd(
            "Show or hide hidden items",
            Some("Ctrl+H"),
            Icon::Eye,
            Command::HiddenItems,
        );
        cmd(
            "Sort by Name",
            None,
            Icon::ArrowDown,
            Command::SortBy(Column::Name),
        );
        cmd(
            "Sort by Date modified",
            None,
            Icon::Clock,
            Command::SortBy(Column::Modified),
        );
        cmd(
            "Sort by Type",
            None,
            Icon::File,
            Command::SortBy(Column::Type),
        );
        cmd(
            "Sort by Size",
            None,
            Icon::Gauge,
            Command::SortBy(Column::Size),
        );
        for (label, group) in [
            ("Group by Name", Some(Column::Name)),
            ("Group by Date modified", Some(Column::Modified)),
            ("Group by Type", Some(Column::Type)),
            ("Group by Size", Some(Column::Size)),
            ("Group by None", None),
        ] {
            cmd(label, None, Icon::Grid, Command::GroupBy(group));
        }
        cmd(
            "Reset column widths",
            None,
            Icon::Refresh,
            Command::ResetColumns,
        );
        cmd(
            "Refresh folder",
            Some("F5"),
            Icon::Refresh,
            Command::Refresh,
        );
        cmd("Copy", Some("Ctrl+C"), Icon::Copy, Command::Copy);
        cmd("Cut", Some("Ctrl+X"), Icon::Edit, Command::Cut);
        cmd("Paste", Some("Ctrl+V"), Icon::Clipboard, Command::Paste);
        cmd(
            "Copy path",
            Some("Ctrl+Shift+C"),
            Icon::Copy,
            Command::CopyPath,
        );
        cmd("Keep on the shelf", None, Icon::Layers, Command::Shelve);
        cmd("Rename…", Some("F2"), Icon::Edit, Command::Rename);
        cmd(
            "Move to Recycle Bin",
            Some("Delete"),
            Icon::Delete,
            Command::Delete,
        );
        cmd(
            "Undo the last deletion",
            Some("Ctrl+Z"),
            Icon::Undo,
            Command::Undo,
        );
        cmd("Redo deletion", Some("Ctrl+Y"), Icon::Redo, Command::Redo);
        if self.in_bin() {
            cmd("Restore", None, Icon::Undo, Command::Restore);
            cmd("Restore all items", None, Icon::Undo, Command::RestoreAll);
            cmd("Empty Recycle Bin…", None, Icon::Delete, Command::EmptyBin);
        }
        cmd("Compress to ZIP", None, Icon::Package, Command::Compress);
        cmd(
            "Extract to new folder",
            None,
            Icon::Folder,
            Command::Extract,
        );
        cmd("Pin or unpin current folder", None, Icon::Pin, Command::Pin);
        cmd("Open in Terminal", None, Icon::Terminal, Command::Terminal);
        cmd(
            "Open in File Explorer",
            None,
            Icon::External,
            Command::Explorer,
        );
        cmd(
            "Properties",
            Some("Alt+Enter"),
            Icon::Info,
            Command::Properties,
        );

        // Open tabs
        for (i, tab) in self.tabs.iter().enumerate() {
            let (icon, name) = tab.presentation(&self.sidebar);
            items.push(PaletteItem {
                group: "Tabs",
                label: name.to_owned(),
                subtitle: Some(tab.path.clone()),
                shortcut: None,
                icon,
                kind: EntryKind::SwitchTab(i),
            });
        }
        // Pinned folders
        for pin in &self.preferences.pins {
            let name = Path::new(pin)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(pin)
                .to_owned();
            items.push(PaletteItem {
                group: "Pins",
                label: name,
                subtitle: Some(pin.clone()),
                shortcut: None,
                icon: Icon::Pin,
                kind: EntryKind::Navigate(pin.clone()),
            });
        }
        // Recent folders
        for path in &self.preferences.recent {
            let name = Path::new(path)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(path)
                .to_owned();
            items.push(PaletteItem {
                group: "Recent",
                label: name,
                subtitle: Some(path.clone()),
                shortcut: None,
                icon: Icon::Clock,
                kind: EntryKind::Navigate(path.clone()),
            });
        }
        items
    }

    pub fn open_palette(&mut self) -> Result<()> {
        self.focus(Field::None)?;
        self.batch_rename = None;
        self.menu.close();
        let items = self.build_palette_items();
        self.palette = Some(Palette::new(items, &self.theme.motion));
        self.editor.set_text("")?;
        self.surface.set_text_field(Some(self.editor.clone()));
        crate::native::field(true);
        self.editor.request_redraw();
        self.editor.focus();
        Ok(())
    }

    pub fn close_palette(&mut self) -> Result<()> {
        self.palette = None;
        self.editor.blur();
        self.surface.set_text_field(None);
        crate::native::field(false);
        Ok(())
    }

    pub fn palette_sync_text(&mut self) -> Result<()> {
        let Some(pal) = &mut self.palette else {
            return Ok(());
        };
        if pal.proposal.is_some() {
            return Ok(());
        }
        let text = self.editor.text()?;
        if pal.query != text {
            pal.query = text;
            pal.highlighted = 0;
            pal.error = None;
            pal.scroll.reset();
        }
        Ok(())
    }

    pub fn palette_action(&mut self, action: Action) -> Result<()> {
        use Action::*;
        match action {
            FocusInput => {
                self.editor.focus();
            }
            DropProposal => {
                if let Some(pal) = &mut self.palette {
                    pal.proposal = None;
                    pal.error = None;
                    self.editor.set_text(&pal.query)?;
                    self.surface.set_text_field(Some(self.editor.clone()));
                    crate::native::field(true);
                    self.editor.focus();
                }
            }
            Run(idx) => {
                let kind = self
                    .palette
                    .as_ref()
                    .and_then(|p| p.items.get(idx))
                    .map(|i| i.kind.clone());
                self.close_palette()?;
                if let Some(kind) = kind {
                    match kind {
                        EntryKind::Command(Command::OpenTab) => {
                            let here = self
                                .location
                                .as_ref()
                                .map_or_else(|| "shell:profile".into(), |l| l.path.clone());
                            self.new_tab(here)?;
                        }
                        EntryKind::Command(c) => self.command(c)?,
                        EntryKind::Navigate(path) => self.navigate(path, true)?,
                        EntryKind::SwitchTab(i) => self.switch_tab(i)?,
                        EntryKind::OpenBatchRename => {
                            if self.selection.items.len() < 2 {
                                self.selection.items = (0..self.shown.len()).collect();
                            }
                            self.open_batch_rename()?;
                        }
                    }
                }
            }
            AskAssistant => {
                let Some(pal) = &mut self.palette else {
                    return Ok(());
                };
                if pal.provider.is_none() || pal.asking || pal.query.trim().is_empty() {
                    return Ok(());
                }
                pal.asking = true;
                pal.error = None;
                let request = pal.query.trim().to_owned();
                let folder = self
                    .location
                    .as_ref()
                    .filter(|l| l.filesystem)
                    .map(|l| l.path.clone())
                    .unwrap_or_default();
                let entries: Vec<(String, bool, String)> = self
                    .entries
                    .iter()
                    .take(200)
                    .map(|e| {
                        (
                            e.name.clone(),
                            e.directory,
                            crate::batch_rename::file_date(e.modified),
                        )
                    })
                    .collect();
                self.backend.palette_assist(request, folder, entries)?;
            }
            ApplyProposal => {
                let proposal = self.palette.as_mut().and_then(|p| p.proposal.take());
                self.close_palette()?;
                match proposal {
                    Some(Proposal::Search { query, .. }) => {
                        self.focus(Field::Search)?;
                        self.search.set_text(&query)?;
                        self.run_search_now();
                    }
                    Some(Proposal::Move { folder, moves, .. }) => {
                        let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
                        for (src, _, sub) in moves {
                            let dest = Path::new(&folder).join(&sub).to_string_lossy().into_owned();
                            grouped.entry(dest).or_default().push(src);
                        }
                        let groups: Vec<(String, Vec<String>)> = grouped.into_iter().collect();
                        if !groups.is_empty() {
                            self.run_operation(shell::Operation::MoveGroups(groups))?;
                        }
                    }
                    None => {}
                }
            }
        }
        Ok(())
    }

    pub fn palette_receive(&mut self, update: Update) -> Result<()> {
        let Some(pal) = &mut self.palette else {
            return Ok(());
        };
        pal.asking = false;
        match update {
            Update::Error(err) => {
                pal.error = Some(err);
            }
            Update::Reply(reply) => match reply.kind.as_str() {
                "search" => {
                    let query = reply.query.unwrap_or_default().trim().to_owned();
                    if query.is_empty() {
                        pal.error = Some("The assistant returned an empty search.".into());
                    } else {
                        pal.proposal = Some(Proposal::Search {
                            summary: reply
                                .summary
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or_else(|| "Search query".into()),
                            query,
                        });
                    }
                }
                "batch_rename" => {
                    let Some(plan) = reply.rename else {
                        pal.error = Some("The assistant returned no rename rules.".into());
                        return Ok(());
                    };
                    self.close_palette()?;
                    if self.selection.items.len() < 2 {
                        self.selection.items = (0..self.shown.len()).collect();
                    }
                    self.open_batch_rename()?;
                    if let Some(br) = &mut self.batch_rename {
                        br.apply_plan(plan);
                        let active = br.active;
                        self.focus_batch_field(active)?;
                    }
                }
                "move" => {
                    let Some(folder) = self
                        .location
                        .as_ref()
                        .filter(|l| l.filesystem)
                        .map(|l| l.path.clone())
                    else {
                        pal.error = Some("Open a local folder before organizing files.".into());
                        return Ok(());
                    };
                    let raw = reply.moves.unwrap_or_default();
                    let (moves, skipped) = validate_moves(&folder, &self.entries, &raw);
                    if moves.is_empty() {
                        pal.error = Some("No matching files in this folder to move.".into());
                    } else {
                        pal.proposal = Some(Proposal::Move {
                            summary: reply
                                .summary
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or_else(|| "Move into new subfolders".into()),
                            folder,
                            moves,
                            skipped,
                        });
                        pal.scroll.reset();
                    }
                }
                _ => {
                    pal.error = Some("The assistant returned an unsupported action.".into());
                }
            },
        }
        Ok(())
    }

    pub fn palette_key(&mut self, key: u16) -> Result<bool> {
        let Some(pal) = &mut self.palette else {
            return Ok(false);
        };
        if pal.proposal.is_some() {
            match key {
                0x1b => self.palette_action(Action::DropProposal)?,
                0x0d => self.palette_action(Action::ApplyProposal)?,
                _ => {}
            }
            return Ok(true);
        }
        match key {
            0x1b => self.close_palette()?,
            0x26 | 0x28 => {
                let matches = pal.filtered();
                if !matches.is_empty() {
                    pal.highlighted = if key == 0x28 {
                        (pal.highlighted + 1) % matches.len()
                    } else {
                        (pal.highlighted + matches.len() - 1) % matches.len()
                    };
                    let top = pal.highlighted as f32 * 40.0 * self.surface.scale();
                    pal.scroll
                        .reveal(top, top + 48.0 * self.surface.scale(), Instant::now());
                }
            }
            0x0d => {
                let matches = pal.filtered();
                if let Some(&idx) = matches.get(pal.highlighted) {
                    self.palette_action(Action::Run(idx))?;
                } else if pal.provider.is_some() && !pal.query.trim().is_empty() {
                    self.palette_action(Action::AskAssistant)?;
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_matcher_ranks_prefix_and_word_boundaries_above_loose_subsequences() {
        let exact = fuzzy_score("Batch rename", "batch").unwrap();
        let subseq = fuzzy_score("Show what takes space", "swts").unwrap();
        assert!(exact > subseq);
        assert!(fuzzy_score("Preview pane", "pp").is_some());
        assert!(fuzzy_score("Preview pane", "xyz").is_none());
    }

    #[test]
    fn move_validator_confines_targets_to_subfolders_of_current_folder() {
        let entries = vec![
            Entry {
                path: r"C:\Work\photo1.jpg".into(),
                name: "photo1.jpg".into(),
                directory: false,
                size: None,
                modified: 0,
                kind: "JPEG".into(),
                hidden: false,
                from: None,
            },
            Entry {
                path: r"C:\Work\notes.txt".into(),
                name: "notes.txt".into(),
                directory: false,
                size: None,
                modified: 0,
                kind: "TXT".into(),
                hidden: false,
                from: None,
            },
        ];
        let raw = vec![
            MoveSpec {
                name: "photo1.jpg".into(),
                subfolder: "2026-06".into(),
            },
            MoveSpec {
                name: "notes.txt".into(),
                subfolder: "../escape".into(),
            },
            MoveSpec {
                name: "notes.txt".into(),
                subfolder: "D:\\Other".into(),
            },
            MoveSpec {
                name: "missing.txt".into(),
                subfolder: "2026-06".into(),
            },
        ];
        let (ok, skipped) = validate_moves(r"C:\Work", &entries, &raw);
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].1, "photo1.jpg");
        assert_eq!(ok[0].2, "2026-06");
        assert_eq!(skipped, 3);
    }

    #[test]
    fn move_groups_executes_in_scratch_creating_subfolders_and_moving_files() -> Result<()> {
        let _sta = shell::Apartment::new()?;
        let root = std::env::temp_dir().join(format!("glaze-move-groups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root)?;
        let a = root.join("jan.txt");
        let b = root.join("feb.txt");
        std::fs::write(&a, b"jan")?;
        std::fs::write(&b, b"feb")?;
        shell::operate(
            shell::Operation::MoveGroups(vec![
                (
                    root.join("2026-01").to_string_lossy().into_owned(),
                    vec![a.to_string_lossy().into_owned()],
                ),
                (
                    root.join("2026-02").to_string_lossy().into_owned(),
                    vec![b.to_string_lossy().into_owned()],
                ),
            ]),
            windows::Win32::Foundation::HWND::default(),
        )?;
        assert_eq!(std::fs::read(root.join("2026-01/jan.txt"))?, b"jan");
        assert_eq!(std::fs::read(root.join("2026-02/feb.txt"))?, b"feb");
        assert!(!a.exists() && !b.exists());
        std::fs::remove_dir_all(&root)?;
        Ok(())
    }
}
