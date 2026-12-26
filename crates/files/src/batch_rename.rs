//! Live multi-file rename preview and rules. Execution runs through one IFileOperation
//! so Windows records a single undo entry for the whole batch.
use crate::{app::App, model::Entry, shell};
use anyhow::Result;
use glaze_ui::{icons::Icon, theme::Motion, *};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::Read,
    path::Path,
    time::Instant,
};

pub const BASE: u32 = 8000;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum CaseMode {
    #[default]
    Keep,
    Lower,
    Upper,
    Title,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum DateMode {
    #[default]
    None,
    Prefix,
    Suffix,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InputField {
    Find,
    Replace,
    Prefix,
    Suffix,
    Extension,
    Prompt,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Close,
    Apply,
    Reset,
    Focus(InputField),
    ToggleRegex,
    ToggleNumber,
    StartDelta(i32),
    PadDelta(i32),
    Date(DateMode),
    Case(CaseMode),
    AskAssistant,
    ClearOverrides,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub path: String,
    pub name: String,
    pub directory: bool,
    pub date: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Problem {
    Invalid(&'static str),
    Conflict(&'static str),
}

impl Problem {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Invalid(s) | Self::Conflict(s) => s,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PreviewRow {
    pub path: String,
    pub old_name: String,
    pub new_name: String,
    pub changed: bool,
    pub problem: Option<Problem>,
}

#[derive(Clone, Debug)]
pub struct Rules {
    pub find: String,
    pub replace: String,
    pub regex: bool,
    pub prefix: String,
    pub suffix: String,
    pub number: bool,
    pub start: usize,
    pub pad: usize,
    pub date: DateMode,
    pub case: CaseMode,
    pub extension: String,
    /// Assistant-generated explicit names; still validated and conflict-checked like rules.
    pub overrides: Option<Vec<String>>,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            find: String::new(),
            replace: String::new(),
            regex: false,
            prefix: String::new(),
            suffix: String::new(),
            number: false,
            start: 1,
            pad: 2,
            date: DateMode::None,
            case: CaseMode::Keep,
            extension: String::new(),
            overrides: None,
        }
    }
}

pub struct Preview {
    pub rows: Vec<PreviewRow>,
    pub rule_error: Option<String>,
    pub changed_count: usize,
    pub problem_count: usize,
}

impl Preview {
    pub fn can_apply(&self) -> bool {
        self.rule_error.is_none() && self.changed_count > 0 && self.problem_count == 0
    }

    /// Order changed renames so A -> B runs after B -> C when both are in the batch.
    pub fn operations(&self) -> Vec<(String, String)> {
        let rows: Vec<&PreviewRow> = self.rows.iter().filter(|r| r.changed && r.problem.is_none()).collect();
        let place = |row: &PreviewRow, name: &str| (Path::new(&row.path).parent().map(Path::to_owned), name.to_lowercase());
        let holders: HashMap<_, usize> = rows.iter().enumerate().map(|(i, r)| (place(r, &r.old_name), i)).collect();
        let mut done = vec![false; rows.len()];
        let mut ordered = Vec::with_capacity(rows.len());
        for first in 0..rows.len() {
            // Whoever holds the name someone waits for goes before them.
            let mut waiting = Vec::new();
            let mut next = Some(first);
            while let Some(i) = next.filter(|i| !std::mem::replace(&mut done[*i], true)) {
                waiting.push((rows[i].path.clone(), rows[i].new_name.clone()));
                next = holders.get(&place(rows[i], &rows[i].new_name)).copied();
            }
            ordered.extend(waiting.into_iter().rev());
        }
        ordered
    }
}

impl Rules {
    pub fn evaluate(&self, items: &[Item], siblings: &HashSet<String>) -> Preview {
        let compiled = if self.regex && !self.find.is_empty() && self.overrides.is_none() {
            match regex::Regex::new(&self.find) {
                Ok(re) => Some(re),
                Err(e) => {
                    return Preview {
                        rows: items
                            .iter()
                            .map(|item| PreviewRow {
                                path: item.path.clone(),
                                old_name: item.name.clone(),
                                new_name: item.name.clone(),
                                changed: false,
                                problem: None,
                            })
                            .collect(),
                        rule_error: Some(format!("Pattern error: {e}")),
                        changed_count: 0,
                        problem_count: 0,
                    };
                }
            }
        } else {
            None
        };

        let mut rows = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let new_name = if let Some(list) = &self.overrides {
                list.get(i).cloned().unwrap_or_else(|| item.name.clone())
            } else {
                self.transform(item, i, compiled.as_ref())
            };
            let changed = new_name != item.name;
            let problem = if shell::validate_name(&new_name).is_err() {
                Some(Problem::Invalid("Invalid file name"))
            } else {
                None
            };
            rows.push(PreviewRow {
                path: item.path.clone(),
                old_name: item.name.clone(),
                new_name,
                changed,
                problem,
            });
        }

        // Group target names per parent folder (case-insensitive on Windows).
        let mut counts: HashMap<(String, String), usize> = HashMap::new();
        let mut vacating: HashSet<(String, String)> = HashSet::new();
        for row in &rows {
            let parent = parent_key(&row.path);
            *counts
                .entry((parent.clone(), row.new_name.to_lowercase()))
                .or_default() += 1;
            if row.changed {
                vacating.insert((parent, row.old_name.to_lowercase()));
            }
        }
        // Detect direct rename cycles (e.g. a.txt -> b.txt and b.txt -> a.txt).
        let mut rename_edges: HashMap<(String, String), String> = HashMap::new();
        for row in &rows {
            if row.changed {
                let parent = parent_key(&row.path);
                let old_l = row.old_name.to_lowercase();
                let new_l = row.new_name.to_lowercase();
                if old_l != new_l {
                    rename_edges.insert((parent, old_l), new_l);
                }
            }
        }

        for row in &mut rows {
            if row.problem.is_some() {
                continue;
            }
            let parent = parent_key(&row.path);
            let old_l = row.old_name.to_lowercase();
            let new_l = row.new_name.to_lowercase();
            if counts
                .get(&(parent.clone(), new_l.clone()))
                .copied()
                .unwrap_or(0)
                > 1
            {
                row.problem = Some(Problem::Conflict("Duplicate name in batch"));
                continue;
            }
            if row.changed && old_l != new_l {
                if siblings.contains(&format!("{parent}\\{new_l}"))
                    && !vacating.contains(&(parent.clone(), new_l.clone()))
                {
                    row.problem = Some(Problem::Conflict("Already exists in folder"));
                    continue;
                }
                // Check cycle starting from old_l.
                let mut cur = new_l.clone();
                let mut steps = 0;
                while let Some(next) = rename_edges.get(&(parent.clone(), cur.clone())) {
                    if *next == old_l {
                        row.problem = Some(Problem::Conflict("Name swap needs a temporary name"));
                        break;
                    }
                    cur = next.clone();
                    steps += 1;
                    if steps > rename_edges.len() {
                        break;
                    }
                }
            }
        }

        let changed_count = rows.iter().filter(|r| r.changed).count();
        let problem_count = rows.iter().filter(|r| r.problem.is_some()).count();
        Preview {
            rows,
            rule_error: None,
            changed_count,
            problem_count,
        }
    }

    fn transform(&self, item: &Item, index: usize, compiled: Option<&regex::Regex>) -> String {
        let (stem, ext) = split_name(&item.name, item.directory);
        let mut s = if !self.find.is_empty() {
            if let Some(re) = compiled {
                re.replace_all(stem, self.replace.as_str()).into_owned()
            } else {
                stem.replace(&self.find, &self.replace)
            }
        } else {
            stem.to_owned()
        };
        s = apply_case(&s, self.case);
        if !self.prefix.is_empty() {
            s = format!("{}{s}", self.prefix);
        }
        if !self.suffix.is_empty() {
            s.push_str(&self.suffix);
        }
        if !item.date.is_empty() {
            match self.date {
                DateMode::None => {}
                DateMode::Prefix => {
                    s = if s.is_empty() {
                        item.date.clone()
                    } else {
                        format!("{} {s}", item.date)
                    };
                }
                DateMode::Suffix => {
                    s = if s.is_empty() {
                        item.date.clone()
                    } else {
                        format!("{s} {}", item.date)
                    };
                }
            }
        }
        if self.number {
            let width = self.pad.clamp(1, 6);
            let num = format!("{:0width$}", self.start.saturating_add(index));
            s = if s.is_empty() {
                num
            } else if s.ends_with(['-', '_', ' ']) {
                format!("{s}{num}")
            } else {
                format!("{s} {num}")
            };
        }
        if item.directory {
            return s;
        }
        let wanted_ext = self.extension.trim().trim_start_matches('.');
        let final_ext = if wanted_ext.is_empty() {
            ext
        } else {
            wanted_ext
        };
        if final_ext.is_empty() {
            s
        } else {
            format!("{s}.{final_ext}")
        }
    }
}

fn parent_key(path: &str) -> String {
    Path::new(path)
        .parent()
        .and_then(|p| p.to_str())
        .unwrap_or("")
        .trim_end_matches(['\\', '/'])
        .to_lowercase()
}

fn split_name(name: &str, directory: bool) -> (&str, &str) {
    if directory {
        return (name, "");
    }
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => (&name[..dot], &name[dot + 1..]),
        _ => (name, ""),
    }
}

fn apply_case(text: &str, mode: CaseMode) -> String {
    match mode {
        CaseMode::Keep => text.to_owned(),
        CaseMode::Lower => text.to_lowercase(),
        CaseMode::Upper => text.to_uppercase(),
        CaseMode::Title => {
            let mut out = String::with_capacity(text.len());
            let mut start = true;
            for ch in text.chars() {
                if ch.is_alphanumeric() {
                    if start {
                        out.extend(ch.to_uppercase());
                        start = false;
                    } else {
                        out.extend(ch.to_lowercase());
                    }
                } else {
                    out.push(ch);
                    start = true;
                }
            }
            out
        }
    }
}

/// Convert Windows FILETIME ticks (100ns since 1601) to local `YYYY-MM-DD`.
pub fn file_date(ticks: u64) -> String {
    let label = shell::modified_label(ticks);
    label.split_whitespace().next().unwrap_or("").to_owned()
}

/// Read EXIF `DateTimeOriginal` (0x9003) or `DateTime` (0x0132) from the first 64 KiB of a JPEG.
/// Returns `YYYY-MM-DD` when found. Never executes or allocates unboundedly.
pub fn photo_date(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "jpg" | "jpeg") {
        return None;
    }
    let mut buf = Vec::with_capacity(65536);
    File::open(path)
        .ok()?
        .take(65536)
        .read_to_end(&mut buf)
        .ok()?;
    parse_jpeg_exif_date(&buf)
}

fn parse_jpeg_exif_date(buf: &[u8]) -> Option<String> {
    if buf.len() < 4 || buf[0] != 0xFF || buf[1] != 0xD8 {
        return None;
    }
    let mut i = 2;
    while i + 4 <= buf.len() {
        if buf[i] != 0xFF {
            break;
        }
        let marker = buf[i + 1];
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes([buf[i + 2], buf[i + 3]]) as usize;
        if len < 2 || i + 2 + len > buf.len() {
            break;
        }
        if marker == 0xE1 && len > 14 && &buf[i + 4..i + 10] == b"Exif\0\0" {
            return parse_tiff_date(&buf[i + 10..i + 2 + len]);
        }
        i += 2 + len;
    }
    None
}

fn parse_tiff_date(tiff: &[u8]) -> Option<String> {
    if tiff.len() < 8 {
        return None;
    }
    let le = match &tiff[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |o: usize| -> Option<u16> {
        let b = tiff.get(o..o + 2)?;
        Some(if le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    };
    let u32_at = |o: usize| -> Option<u32> {
        let b = tiff.get(o..o + 4)?;
        Some(if le {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    };
    let read_date = |off: usize| -> Option<String> {
        let bytes = tiff.get(off..off + 10)?;
        let s = std::str::from_utf8(bytes).ok()?;
        let b = s.as_bytes();
        if b[4] == b':' && b[7] == b':' && b[0..4].iter().all(u8::is_ascii_digit) {
            Some(format!("{}-{}-{}", &s[0..4], &s[5..7], &s[8..10]))
        } else {
            None
        }
    };
    let ifd0 = u32_at(4)? as usize;
    let count = u16_at(ifd0)? as usize;
    let mut fallback = None;
    let mut exif_ifd = None;
    for k in 0..count {
        let entry = ifd0 + 2 + k * 12;
        let Some(tag) = u16_at(entry) else { break };
        let Some(val) = u32_at(entry + 8) else { break };
        if tag == 0x8769 {
            exif_ifd = Some(val as usize);
        } else if tag == 0x0132 && fallback.is_none() {
            fallback = read_date(val as usize);
        }
    }
    if let Some(exif) = exif_ifd
        && let Some(ecount) = u16_at(exif)
    {
        for k in 0..ecount as usize {
            let entry = exif + 2 + k * 12;
            let Some(tag) = u16_at(entry) else { break };
            let Some(val) = u32_at(entry + 8) else { break };
            if tag == 0x9003
                && let Some(d) = read_date(val as usize)
            {
                return Some(d);
            }
        }
    }
    fallback
}

/// Structured assistant response: either rule fields or explicit replacement names.
#[derive(Debug, Deserialize)]
pub struct AssistPlan {
    pub find: Option<String>,
    pub replace: Option<String>,
    pub regex: Option<bool>,
    pub prefix: Option<String>,
    pub suffix: Option<String>,
    pub number: Option<bool>,
    pub start: Option<usize>,
    pub pad: Option<usize>,
    pub date: Option<String>,
    pub case: Option<String>,
    pub extension: Option<String>,
    pub names: Option<Vec<String>>,
}

pub enum Update {
    PhotoDates(Vec<(String, String)>),
    Plan(AssistPlan),
    Error(String),
}

pub struct BatchRename {
    pub items: Vec<Item>,
    pub siblings: HashSet<String>,
    pub rules: Rules,
    pub active: InputField,
    pub prompt: String,
    pub provider: Option<&'static str>,
    pub asking: bool,
    pub notice: Option<String>,
    pub scroll: Scroll,
    pub actions: Vec<Action>,
    pub field_rect: Rect,
}

impl BatchRename {
    pub fn open(selected: &[&Entry], all_entries: &[Entry], motion: &Motion) -> Self {
        let items: Vec<Item> = selected
            .iter()
            .map(|e| Item {
                path: e.path.clone(),
                name: e.name.clone(),
                directory: e.directory,
                date: file_date(e.modified),
            })
            .collect();
        let siblings = all_entries
            .iter()
            .map(|e| format!("{}\\{}", parent_key(&e.path), e.name.to_lowercase()))
            .collect();
        Self {
            items,
            siblings,
            rules: Rules::default(),
            active: InputField::Find,
            prompt: String::new(),
            provider: glaze_assist::ready(),
            asking: false,
            notice: None,
            scroll: Scroll::new(motion),
            actions: Vec::new(),
            field_rect: Rect::default(),
        }
    }

    pub fn preview(&self) -> Preview {
        self.rules.evaluate(&self.items, &self.siblings)
    }

    pub fn field_value(&self, field: InputField) -> &str {
        match field {
            InputField::Find => &self.rules.find,
            InputField::Replace => &self.rules.replace,
            InputField::Prefix => &self.rules.prefix,
            InputField::Suffix => &self.rules.suffix,
            InputField::Extension => &self.rules.extension,
            InputField::Prompt => &self.prompt,
        }
    }

    pub fn set_field_value(&mut self, field: InputField, value: String) {
        if field != InputField::Prompt {
            self.rules.overrides = None;
        }
        match field {
            InputField::Find => self.rules.find = value,
            InputField::Replace => self.rules.replace = value,
            InputField::Prefix => self.rules.prefix = value,
            InputField::Suffix => self.rules.suffix = value,
            InputField::Extension => self.rules.extension = value,
            InputField::Prompt => self.prompt = value,
        }
    }

    pub fn apply_plan(&mut self, plan: AssistPlan) {
        self.asking = false;
        self.notice = None;
        if let Some(names) = plan.names
            && names.len() == self.items.len()
        {
            self.rules.overrides = Some(names);
            return;
        }
        self.rules.overrides = None;
        if let Some(v) = plan.find {
            self.rules.find = v;
        }
        if let Some(v) = plan.replace {
            self.rules.replace = v;
        }
        if let Some(v) = plan.regex {
            self.rules.regex = v;
        }
        if let Some(v) = plan.prefix {
            self.rules.prefix = v;
        }
        if let Some(v) = plan.suffix {
            self.rules.suffix = v;
        }
        if let Some(v) = plan.number {
            self.rules.number = v;
        }
        if let Some(v) = plan.start {
            self.rules.start = v.min(999_999);
        }
        if let Some(v) = plan.pad {
            self.rules.pad = v.clamp(1, 6);
        }
        if let Some(v) = plan.date.as_deref() {
            self.rules.date = match v.to_ascii_lowercase().as_str() {
                "prefix" | "before" => DateMode::Prefix,
                "suffix" | "after" => DateMode::Suffix,
                _ => DateMode::None,
            };
        }
        if let Some(v) = plan.case.as_deref() {
            self.rules.case = match v.to_ascii_lowercase().as_str() {
                "lower" => CaseMode::Lower,
                "upper" => CaseMode::Upper,
                "title" => CaseMode::Title,
                _ => CaseMode::Keep,
            };
        }
        if let Some(v) = plan.extension {
            self.rules.extension = v;
        }
    }

    pub fn receive(&mut self, update: Update) {
        match update {
            Update::PhotoDates(dates) => {
                let map: HashMap<String, String> = dates.into_iter().collect();
                for item in &mut self.items {
                    if let Some(d) = map.get(&item.path) {
                        item.date = d.clone();
                    }
                }
            }
            Update::Plan(plan) => self.apply_plan(plan),
            Update::Error(err) => {
                self.asking = false;
                self.notice = Some(err);
            }
        }
    }

    pub fn action(&self, id: u32) -> Option<Action> {
        self.actions.get(id.checked_sub(BASE)? as usize).copied()
    }

    pub fn next_field(&self, reverse: bool) -> InputField {
        let mut order = vec![
            InputField::Find,
            InputField::Replace,
            InputField::Prefix,
            InputField::Suffix,
            InputField::Extension,
        ];
        if self.provider.is_some() {
            order.push(InputField::Prompt);
        }
        let idx = order.iter().position(|f| *f == self.active).unwrap_or(0);
        if reverse {
            order[(idx + order.len() - 1) % order.len()]
        } else {
            order[(idx + 1) % order.len()]
        }
    }
}

pub fn assist_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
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
    })
}

fn push_id(actions: &mut Vec<Action>, a: Action) -> u32 {
    let n = actions.len();
    actions.push(a);
    BASE + n as u32
}

#[allow(clippy::too_many_arguments)]
fn draw_input(
    f: &mut Frame<'_>,
    actions: &mut Vec<Action>,
    active_field: InputField,
    editor: &TextField,
    active_rect: &mut Rect,
    rect: Rect,
    field_kind: InputField,
    placeholder: &str,
    value: &str,
) {
    let c = f.theme.color;
    let active = active_field == field_kind;
    let hit_id = push_id(actions, Action::Focus(field_kind));
    let inner = f.field_frame(rect, placeholder, value.is_empty(), active, None);
    if active {
        let line = f.line(TextRole::Body).min(inner.height());
        let box_r = Rect::new(
            inner.left,
            (inner.top + (inner.height() - line) / 2.0).round(),
            inner.width(),
            line,
        );
        editor.set_rect(box_r);
        f.push(Op::TextField {
            rect: box_r,
            field: editor.clone(),
            revision: editor.revision(),
        });
        *active_rect = box_r;
    } else if !value.is_empty() {
        f.text_in(inner, value, TextRole::Body, c.label, Align::Start);
    }
    f.hit(hit_id, rect, Role::TextInput, placeholder, true, None);
}

#[allow(clippy::too_many_arguments)]
fn draw_stepper(
    f: &mut Frame<'_>,
    actions: &mut Vec<Action>,
    r: Rect,
    label: &str,
    value: usize,
    enabled: bool,
    dec: Action,
    inc: Action,
) {
    let c = f.theme.color;
    let px = |v: f32| (v * f.s).round();
    let (plus_r, r) = r.take_right(px(24.0), px(2.0));
    let (minus_r, text_r) = r.take_right(px(24.0), px(4.0));
    let dec_id = push_id(actions, dec);
    let inc_id = push_id(actions, inc);
    f.text_in(
        text_r,
        &format!("{label} {value}"),
        TextRole::Footnote,
        if enabled { c.label } else { c.tertiary },
        Align::Start,
    );
    f.quiet_icon_button(
        dec_id,
        minus_r,
        Icon::Remove,
        &format!("Decrease {label}"),
        enabled,
        false,
    );
    f.quiet_icon_button(
        inc_id,
        plus_r,
        Icon::Add,
        &format!("Increase {label}"),
        enabled,
        false,
    );
}

pub fn draw(f: &mut Frame<'_>, br: &mut BatchRename, editor: &TextField, bounds: Rect) {
    let s = f.s;
    let px = |v: f32| (v * s).round();
    let c = f.theme.color;
    let mut actions = Vec::new();

    f.fill(bounds, 0.0, c.shadow.with_alpha(0.36));
    let pw = px(860.0).min(bounds.width() - px(36.0));
    let ph = px(580.0).min(bounds.height() - px(36.0));
    let panel = bounds.place(pw, ph, Align::Center, Align::Center);
    f.push(Op::Shadow {
        rect: panel,
        radius: px(14.0),
        spread: px(16.0),
        drop: px(6.0),
        color: c.shadow.with_alpha(c.shadow.a * 0.35),
    });
    f.fill(panel, px(14.0), c.elevated.with_alpha(1.0));
    f.list.hits.clear();

    let inner = panel.inset(Insets::all(px(20.0)));
    let (head, body) = inner.take_top(px(34.0), px(12.0));
    let (close, title) = head.take_right(px(34.0), px(8.0));
    let close_id = push_id(&mut actions, Action::Close);
    f.quiet_icon_button(close_id, close, Icon::Close, "Close (Esc)", true, false);
    f.text_in(
        title,
        &format!("Batch rename · {} items", br.items.len()),
        TextRole::Title3,
        c.label,
        Align::Start,
    );

    let preview = br.preview();
    let (footer, body) = body.take_bottom(px(36.0), px(12.0));

    let apply_w = f.button_size("Apply", false).0.max(px(88.0));
    let cancel_w = f.button_size("Cancel", false).0.max(px(84.0));
    let reset_w = f.button_size("Reset", false).0.max(px(74.0));
    let (apply_r, foot_rest) = footer.take_right(apply_w, px(8.0));
    let (cancel_r, foot_rest) = foot_rest.take_right(cancel_w, px(8.0));
    let (reset_r, status_r) = foot_rest.take_right(reset_w, px(12.0));
    let apply_id = push_id(&mut actions, Action::Apply);
    let cancel_id = push_id(&mut actions, Action::Close);
    let reset_id = push_id(&mut actions, Action::Reset);
    f.button(
        apply_id,
        apply_r,
        "Apply",
        None,
        ButtonKind::Filled,
        preview.can_apply(),
    );
    f.button(cancel_id, cancel_r, "Cancel", None, ButtonKind::Gray, true);
    f.button(reset_id, reset_r, "Reset", None, ButtonKind::Plain, true);

    let (status_text, status_color) = if let Some(err) = &preview.rule_error {
        (err.clone(), c.destructive)
    } else if let Some(err) = &br.notice {
        (err.clone(), c.destructive)
    } else if preview.problem_count > 0 {
        (
            format!(
                "{} {} · fix before applying",
                preview.problem_count,
                if preview.problem_count == 1 {
                    "problem"
                } else {
                    "problems"
                }
            ),
            c.destructive,
        )
    } else if preview.changed_count == 0 {
        ("No changes yet".into(), c.secondary)
    } else {
        (
            format!(
                "{} of {} will be renamed · one undo",
                preview.changed_count,
                preview.rows.len()
            ),
            c.secondary,
        )
    };
    f.text_in(
        status_r,
        &status_text,
        TextRole::Callout,
        status_color,
        Align::Start,
    );

    // Responsive split: side-by-side when >= 640px wide, stacked otherwise.
    let stacked = body.width() < px(640.0);
    let (controls, right) = if stacked {
        body.take_top((body.height() * 0.56).round(), px(12.0))
    } else {
        let (left, right) = body.take_left(px(330.0).min(body.width() * 0.44), px(18.0));
        (left, right)
    };

    // Draw controls column.
    let mut y = controls.top;
    let mut active_rect = Rect::default();
    let row_gap = px(8.0);
    let field_h = px(32.0);
    let label_h = px(18.0);

    // 1. Find + Pattern toggle
    let find_lbl = Rect::new(controls.left, y, controls.width(), label_h);
    let (pat_r, lbl_r) = find_lbl.take_right(px(90.0), px(4.0));
    f.text_in(lbl_r, "Find", TextRole::Footnote, c.secondary, Align::Start);
    let pat_id = push_id(&mut actions, Action::ToggleRegex);
    if br.rules.regex {
        f.fill(pat_r, px(4.0), c.accent_wash);
    }
    f.wash(pat_id, pat_r, px(4.0), true);
    f.text_in(
        pat_r,
        if br.rules.regex {
            "Pattern ✓"
        } else {
            "Pattern"
        },
        TextRole::Footnote,
        if br.rules.regex {
            c.accent
        } else {
            c.secondary
        },
        Align::Center,
    );
    f.hit(
        pat_id,
        pat_r,
        Role::Switch,
        "Use pattern matching (regular expression)",
        true,
        Some(br.rules.regex),
    );
    y += label_h + px(5.0);
    let find_r = Rect::new(controls.left, y, controls.width(), field_h);
    draw_input(
        f,
        &mut actions,
        br.active,
        editor,
        &mut active_rect,
        find_r,
        InputField::Find,
        if br.rules.regex {
            "Regex pattern"
        } else {
            "Text to find"
        },
        &br.rules.find,
    );
    y += field_h + row_gap;

    // 2. Replace
    f.text_in(
        Rect::new(controls.left, y, controls.width(), label_h),
        "Replace with",
        TextRole::Footnote,
        c.secondary,
        Align::Start,
    );
    y += label_h + px(3.0);
    let rep_r = Rect::new(controls.left, y, controls.width(), field_h);
    draw_input(
        f,
        &mut actions,
        br.active,
        editor,
        &mut active_rect,
        rep_r,
        InputField::Replace,
        "Replacement text",
        &br.rules.replace,
    );
    y += field_h + row_gap;

    // 3. Add before / Add after (two columns)
    let half = ((controls.width() - px(8.0)) / 2.0).floor();
    f.text_in(
        Rect::new(controls.left, y, half, label_h),
        "Add before",
        TextRole::Footnote,
        c.secondary,
        Align::Start,
    );
    f.text_in(
        Rect::new(controls.left + half + px(8.0), y, half, label_h),
        "Add after",
        TextRole::Footnote,
        c.secondary,
        Align::Start,
    );
    y += label_h + px(3.0);
    draw_input(
        f,
        &mut actions,
        br.active,
        editor,
        &mut active_rect,
        Rect::new(controls.left, y, half, field_h),
        InputField::Prefix,
        "Prefix",
        &br.rules.prefix,
    );
    draw_input(
        f,
        &mut actions,
        br.active,
        editor,
        &mut active_rect,
        Rect::new(controls.left + half + px(8.0), y, half, field_h),
        InputField::Suffix,
        "Suffix",
        &br.rules.suffix,
    );
    y += field_h + row_gap;

    // 4. Numbering row: toggle + Start stepper + Pad stepper
    let num_row = Rect::new(controls.left, y, controls.width(), px(30.0));
    let (num_btn, num_rest) = num_row.take_left(px(86.0), px(8.0));
    let num_id = push_id(&mut actions, Action::ToggleNumber);
    f.fill(
        num_btn,
        px(6.0),
        if br.rules.number {
            c.accent_wash
        } else {
            c.fill
        },
    );
    f.wash(num_id, num_btn, px(6.0), true);
    f.text_in(
        num_btn,
        if br.rules.number {
            "Number ✓"
        } else {
            "Number"
        },
        TextRole::Callout,
        if br.rules.number { c.accent } else { c.label },
        Align::Center,
    );
    f.hit(
        num_id,
        num_btn,
        Role::Switch,
        "Add sequence numbers",
        true,
        Some(br.rules.number),
    );

    let (start_box, pad_box) = num_rest.take_left((num_rest.width() - px(8.0)) / 2.0, px(8.0));
    draw_stepper(
        f,
        &mut actions,
        start_box,
        "Start",
        br.rules.start,
        br.rules.number,
        Action::StartDelta(-1),
        Action::StartDelta(1),
    );
    draw_stepper(
        f,
        &mut actions,
        pad_box,
        "Pad",
        br.rules.pad,
        br.rules.number,
        Action::PadDelta(-1),
        Action::PadDelta(1),
    );
    y += px(30.0) + row_gap;

    // 5. Date + Ending
    f.text_in(
        Rect::new(controls.left, y, half, label_h),
        "Date (photo or file)",
        TextRole::Footnote,
        c.secondary,
        Align::Start,
    );
    f.text_in(
        Rect::new(controls.left + half + px(8.0), y, half, label_h),
        "Change ending",
        TextRole::Footnote,
        c.secondary,
        Align::Start,
    );
    y += label_h + px(3.0);
    let date_base = push_id(&mut actions, Action::Date(DateMode::None));
    let _ = push_id(&mut actions, Action::Date(DateMode::Prefix));
    let _ = push_id(&mut actions, Action::Date(DateMode::Suffix));
    f.segmented(
        date_base,
        Rect::new(controls.left, y, half, field_h),
        &["Off", "Before", "After"],
        match br.rules.date {
            DateMode::None => 0,
            DateMode::Prefix => 1,
            DateMode::Suffix => 2,
        },
    );
    draw_input(
        f,
        &mut actions,
        br.active,
        editor,
        &mut active_rect,
        Rect::new(controls.left + half + px(8.0), y, half, field_h),
        InputField::Extension,
        "Keep",
        &br.rules.extension,
    );
    y += field_h + row_gap;

    // 6. Case segmented
    f.text_in(
        Rect::new(controls.left, y, controls.width(), label_h),
        "Case",
        TextRole::Footnote,
        c.secondary,
        Align::Start,
    );
    y += label_h + px(3.0);
    let case_base = push_id(&mut actions, Action::Case(CaseMode::Keep));
    let _ = push_id(&mut actions, Action::Case(CaseMode::Lower));
    let _ = push_id(&mut actions, Action::Case(CaseMode::Upper));
    let _ = push_id(&mut actions, Action::Case(CaseMode::Title));
    f.segmented(
        case_base,
        Rect::new(controls.left, y, controls.width(), px(30.0)),
        &["Keep", "lower", "UPPER", "Title"],
        match br.rules.case {
            CaseMode::Keep => 0,
            CaseMode::Lower => 1,
            CaseMode::Upper => 2,
            CaseMode::Title => 3,
        },
    );
    y += px(30.0) + row_gap;

    // 7. Optional assistant row (absent when off)
    if let Some(provider) = br.provider
        && y + label_h + field_h + px(4.0) <= controls.bottom
    {
        let lbl = Rect::new(controls.left, y, controls.width(), label_h);
        if br.rules.overrides.is_some() {
            let (clr, left) = lbl.take_right(px(86.0), px(4.0));
            f.text_in(
                left,
                "Describe the names you want",
                TextRole::Footnote,
                c.secondary,
                Align::Start,
            );
            let clr_id = push_id(&mut actions, Action::ClearOverrides);
            f.wash(clr_id, clr, px(4.0), true);
            f.text_in(clr, "Use rules", TextRole::Footnote, c.accent, Align::End);
            f.hit(
                clr_id,
                clr,
                Role::Button,
                "Return to rename fields",
                true,
                None,
            );
        } else {
            f.text_in(
                lbl,
                "Describe the names you want",
                TextRole::Footnote,
                c.secondary,
                Align::Start,
            );
        }
        y += label_h + px(3.0);
        let ask_row = Rect::new(controls.left, y, controls.width(), field_h);
        let (ask_btn, ask_in) = ask_row.take_right(px(66.0), px(6.0));
        draw_input(
            f,
            &mut actions,
            br.active,
            editor,
            &mut active_rect,
            ask_in,
            InputField::Prompt,
            "e.g. vacation_01, lowercase",
            &br.prompt,
        );
        let ask_id = push_id(&mut actions, Action::AskAssistant);
        f.button(
            ask_id,
            ask_btn,
            if br.asking { "…" } else { "Ask" },
            None,
            ButtonKind::Tinted,
            !br.asking && !br.prompt.trim().is_empty(),
        );
        if let Some(last) = f.list.hits.last_mut() {
            last.label = format!("Send the selected file names to {provider}").into();
        }
    }

    // Draw live preview table on the right.
    let (phead, plist) = right.take_top(px(26.0), px(6.0));
    let old_w = ((phead.width() - px(24.0)) * 0.44).floor();
    f.text_in(
        Rect::new(
            phead.left + px(8.0),
            phead.top,
            old_w - px(8.0),
            phead.height(),
        ),
        "Current name",
        TextRole::Subheadline,
        c.secondary,
        Align::Start,
    );
    f.text_in(
        Rect::new(
            phead.left + old_w + px(24.0),
            phead.top,
            (phead.width() - old_w - px(32.0)).max(0.0),
            phead.height(),
        ),
        "New name",
        TextRole::Subheadline,
        c.secondary,
        Align::Start,
    );

    let row_h = px(40.0);
    let now = Instant::now();
    f.scroll(plist, &br.scroll, now, |f, origin| {
        let mut ry = origin.y;
        for row in &preview.rows {
            let h = if row.problem.is_some() {
                px(52.0)
            } else {
                row_h
            };
            let r = Rect::new(origin.x, ry, plist.width(), h);
            ry += h;
            if !r.intersects(&plist) {
                continue;
            }
            if row.problem.is_some() {
                f.fill(
                    r.inset(Insets::xy(0.0, px(2.0))),
                    px(6.0),
                    c.destructive.with_alpha(0.12),
                );
            }
            let top_r = if row.problem.is_some() {
                r.take_top(px(28.0), 0.0).0
            } else {
                r
            };
            let old_r = Rect::new(
                top_r.left + px(8.0),
                top_r.top,
                old_w - px(10.0),
                top_r.height(),
            );
            let arrow_r = Rect::new(top_r.left + old_w, top_r.top, px(22.0), top_r.height());
            let new_r = Rect::new(
                top_r.left + old_w + px(24.0),
                top_r.top,
                (top_r.width() - old_w - px(32.0)).max(0.0),
                top_r.height(),
            );
            f.text_in(
                old_r,
                &row.old_name,
                TextRole::Callout,
                c.secondary,
                Align::Start,
            );
            f.text_in(arrow_r, "→", TextRole::Footnote, c.tertiary, Align::Center);
            let new_color = if row.problem.is_some() {
                c.destructive
            } else if row.changed {
                c.label
            } else {
                c.tertiary
            };
            f.text_in(
                new_r,
                &row.new_name,
                if row.changed {
                    TextRole::Headline
                } else {
                    TextRole::Callout
                },
                new_color,
                Align::Start,
            );
            if let Some(prob) = &row.problem {
                let sub = Rect::new(
                    r.left + old_w + px(24.0),
                    r.top + px(26.0),
                    (r.width() - old_w - px(32.0)).max(0.0),
                    px(20.0),
                );
                f.text_in(
                    sub,
                    prob.label(),
                    TextRole::Footnote,
                    c.destructive,
                    Align::Start,
                );
            }
        }
        ry - origin.y
    });

    br.actions = actions;
    br.field_rect = active_rect;
}

impl App {
    pub fn open_batch_rename(&mut self) -> Result<()> {
        if self.busy || !self.can_modify_selection() || self.selection.items.len() < 2 {
            return Ok(());
        }
        self.focus(crate::app::Field::None)?;
        let selected: Vec<&Entry> = self
            .selection
            .items
            .iter()
            .filter_map(|i| self.shown.get(*i))
            .collect();
        if selected.len() < 2 {
            return Ok(());
        }
        let br = BatchRename::open(&selected, &self.entries, &self.theme.motion);
        let photo_paths: Vec<String> = br
            .items
            .iter()
            .filter(|it| {
                !it.directory
                    && Path::new(&it.path)
                        .extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "jpg" | "jpeg"))
            })
            .map(|it| it.path.clone())
            .collect();
        self.batch_rename = Some(br);
        self.focus_batch_field(InputField::Find)?;
        if !photo_paths.is_empty() {
            let _ = self.backend.batch_photo_dates(photo_paths);
        }
        Ok(())
    }

    pub fn focus_batch_field(&mut self, field: InputField) -> Result<()> {
        let Some(br) = &mut self.batch_rename else {
            return Ok(());
        };
        br.active = field;
        let value = br.field_value(field).to_owned();
        self.editor.set_text(&value)?;
        self.surface.set_text_field(Some(self.editor.clone()));
        crate::native::field(true);
        self.editor.request_redraw();
        self.editor.focus();
        self.editor.select_all();
        Ok(())
    }

    pub fn close_batch_rename(&mut self) -> Result<()> {
        self.batch_rename = None;
        self.editor.blur();
        self.surface.set_text_field(None);
        crate::native::field(false);
        Ok(())
    }

    pub fn batch_rename_sync_text(&mut self) -> Result<()> {
        let Some(br) = &mut self.batch_rename else {
            return Ok(());
        };
        let text = self.editor.text()?;
        let field = br.active;
        br.set_field_value(field, text);
        Ok(())
    }

    pub fn batch_rename_action(&mut self, action: Action) -> Result<()> {
        use Action::*;
        let Some(br) = &mut self.batch_rename else {
            return Ok(());
        };
        match action {
            Close => self.close_batch_rename()?,
            Reset => {
                br.rules = Rules::default();
                br.notice = None;
                let active = br.active;
                self.focus_batch_field(active)?;
            }
            Focus(field) => self.focus_batch_field(field)?,
            ToggleRegex => {
                br.rules.regex = !br.rules.regex;
                br.rules.overrides = None;
            }
            ToggleNumber => {
                br.rules.number = !br.rules.number;
                br.rules.overrides = None;
            }
            StartDelta(d) => {
                br.rules.start = br
                    .rules
                    .start
                    .saturating_add_signed(d as isize)
                    .min(999_999);
                br.rules.overrides = None;
            }
            PadDelta(d) => {
                br.rules.pad = br.rules.pad.saturating_add_signed(d as isize).clamp(1, 6);
                br.rules.overrides = None;
            }
            Date(mode) => {
                br.rules.date = mode;
                br.rules.overrides = None;
            }
            Case(mode) => {
                br.rules.case = mode;
                br.rules.overrides = None;
            }
            ClearOverrides => {
                br.rules.overrides = None;
            }
            AskAssistant => {
                if br.provider.is_none() || br.asking || br.prompt.trim().is_empty() {
                    return Ok(());
                }
                br.asking = true;
                br.notice = None;
                let names: Vec<String> = br.items.iter().map(|i| i.name.clone()).collect();
                let request = br.prompt.clone();
                self.backend.batch_assist(names, request)?;
            }
            Apply => {
                let preview = br.preview();
                if !preview.can_apply() {
                    return Ok(());
                }
                let ops = preview.operations();
                self.close_batch_rename()?;
                if !ops.is_empty() {
                    self.run_operation(shell::Operation::BatchRename(ops))?;
                }
            }
        }
        Ok(())
    }

    pub fn batch_rename_key(&mut self, key: u16, m: crate::native::Modifiers) -> Result<bool> {
        let Some(br) = &self.batch_rename else {
            return Ok(false);
        };
        match key {
            0x1b => {
                self.close_batch_rename()?;
                Ok(true)
            }
            0x09 => {
                let next = br.next_field(m.shift);
                self.focus_batch_field(next)?;
                Ok(true)
            }
            0x0d => {
                if br.active == InputField::Prompt && !br.prompt.trim().is_empty() {
                    self.batch_rename_action(Action::AskAssistant)?;
                } else {
                    self.batch_rename_action(Action::Apply)?;
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(names: &[&str]) -> Vec<Item> {
        names
            .iter()
            .map(|n| Item {
                path: format!(r"C:\Photos\{n}"),
                name: (*n).into(),
                directory: false,
                date: "2026-06-14".into(),
            })
            .collect()
    }

    #[test]
    fn rules_preview_handles_replace_regex_prefix_suffix_number_date_case_and_ending() {
        let list = items(&["IMG_001.JPG", "IMG_002.JPG"]);
        let rules = Rules {
            find: r"^IMG_\d+".into(),
            replace: "coast".into(),
            regex: true,
            prefix: "trip_".into(),
            suffix: "_edit".into(),
            number: true,
            start: 10,
            pad: 3,
            date: DateMode::Prefix,
            case: CaseMode::Title,
            extension: ".webp".into(),
            overrides: None,
        };
        let preview = rules.evaluate(&list, &HashSet::new());
        assert!(preview.can_apply());
        assert_eq!(
            preview.rows[0].new_name,
            "2026-06-14 trip_Coast_edit 010.webp"
        );
        assert_eq!(
            preview.rows[1].new_name,
            "2026-06-14 trip_Coast_edit 011.webp"
        );
    }

    #[test]
    fn conflicts_illegal_names_and_cycles_block_apply() {
        let list = items(&["a.txt", "b.txt"]);
        let siblings = HashSet::from([
            r"c:\photos\a.txt".into(),
            r"c:\photos\b.txt".into(),
            r"c:\photos\existing.txt".into(),
        ]);
        // Duplicate target blocks apply.
        let dup = Rules {
            find: "a".into(),
            replace: "b".into(),
            ..Default::default()
        };
        let p = dup.evaluate(&list, &siblings);
        assert!(!p.can_apply());
        assert_eq!(p.problem_count, 2);

        // Collision with an untouched sibling blocks apply.
        let sib = Rules {
            find: "a".into(),
            replace: "existing".into(),
            ..Default::default()
        };
        let p = sib.evaluate(&list, &siblings);
        assert!(!p.can_apply());
        assert_eq!(p.problem_count, 1);

        // Illegal Windows character blocks apply.
        let bad = Rules {
            prefix: "bad:name_".into(),
            ..Default::default()
        };
        let p = bad.evaluate(&list, &siblings);
        assert!(!p.can_apply());
        assert_eq!(p.problem_count, 2);

        // Chained non-cyclic rename a->b, b->c orders b->c BEFORE a->b.
        let chain = Rules {
            overrides: Some(vec!["b.txt".into(), "c.txt".into()]),
            ..Default::default()
        };
        let p = chain.evaluate(&list, &siblings);
        assert!(p.can_apply());
        let ops = p.operations();
        assert_eq!(ops[0], (r"C:\Photos\b.txt".into(), "c.txt".into()));
        assert_eq!(ops[1], (r"C:\Photos\a.txt".into(), "b.txt".into()));
    }

    #[test]
    fn jpeg_exif_date_parser_reads_datetime_original() {
        // Minimal valid JPEG APP1 Exif (little-endian TIFF) with ExifIFD -> DateTimeOriginal.
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II"); // little-endian
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset = 8
        // IFD0 at 8: 1 entry -> ExifIFD tag 0x8769 pointing to offset 26
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x8769u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&26u32.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0
        // ExifIFD at 26: 1 entry -> DateTimeOriginal 0x9003 pointing to offset 44
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x9003u16.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&20u32.to_le_bytes());
        tiff.extend_from_slice(&44u32.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(b"2025:08:19 14:22:00\0");

        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        let seg_len = (2 + 6 + tiff.len()) as u16;
        jpeg.extend_from_slice(&seg_len.to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        assert_eq!(parse_jpeg_exif_date(&jpeg).as_deref(), Some("2025-08-19"));
    }

    #[test]
    fn batch_rename_executes_through_one_shell_operation_in_scratch() -> Result<()> {
        let _sta = shell::Apartment::new()?;
        let root = std::env::temp_dir().join(format!("glaze-batch-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root)?;
        let a = root.join("alpha.txt");
        let b = root.join("beta.txt");
        std::fs::write(&a, b"one")?;
        std::fs::write(&b, b"two")?;
        shell::operate(
            shell::Operation::BatchRename(vec![
                (a.to_string_lossy().into_owned(), "01_alpha.md".into()),
                (b.to_string_lossy().into_owned(), "02_beta.md".into()),
            ]),
            windows::Win32::Foundation::HWND::default(),
        )?;
        assert!(!a.exists() && !b.exists());
        assert_eq!(std::fs::read(root.join("01_alpha.md"))?, b"one");
        assert_eq!(std::fs::read(root.join("02_beta.md"))?, b"two");
        std::fs::remove_dir_all(&root)?;
        Ok(())
    }
}
