//! The launcher: a search field (windowless RichEdit, so IME, Arabic and CJK input work) over
//! instant calculator & unit conversions, Start-menu apps (`glaze_bars::flyouts::index`, cached
//! in `apps.json`), Settings pages, recent/indexed files, and a filterable clipboard history.
//! Typing filters live; Up/Down move the choice, Enter opens (or copies a calculated answer),
//! and `…` or right-click opens per-result actions (Run as administrator, Open file location,
//! Copy path, Pin/Unpin).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use glaze_bars::config::{LauncherLayout, Pinned};
use glaze_bars::files;
use glaze_bars::flyouts::clipboard::Kind as ClipKind;
use glaze_bars::flyouts::index::{self, App, History};
use glaze_bars::system;
use glaze_ui::icons::Icon;
use glaze_ui::layout::{self, Align, Stack};
use glaze_ui::{
    Accessory, ButtonKind, Entry, Frame, HitId, Image, Lead, ListRow, Op, Rect, Rgba, Role,
    Scroll, TextField, TextRole,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_ESCAPE, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_UP,
};

use super::calc::{self, Answer};
use super::kit::{CARD_INSET, Kit, header_button, row_separator};
use super::{Cx, Effect, LIST, Panel, PanelCommand, Reply};

/// Result rows the list shows before it scrolls.
const ROWS: usize = 8;
const ALL: HitId = 10;
const SETTINGS: HitId = 11;
const POWER: HitId = 12;
const CLIPBOARD: HitId = 13;
const CLEAR_QUERY: HitId = 14;
const ANSWER: HitId = 15;
const BACK_CLIPBOARD: HitId = 16;
const RECOMMENDED: HitId = 20_000;
const CLIP: HitId = 30_000;
/// Trailing `…` actions button for result row `i`: `ROW_MENU + i`.
const ROW_MENU: HitId = 40_000;
/// The search field's height, design px.
const FIELD: f32 = 42.0;
/// How old the app index may be before it is rebuilt in the background.
const STALE: Duration = Duration::from_secs(10 * 60);
/// Clipboard preview card height, design px.
const CLIP_CARD: f32 = 58.0;
const CLIP_GAP: f32 = 6.0;
/// Calculator/unit answer card height, design px.
const ANSWER_CARD: f32 = 60.0;

/// How well `query` (lowercase) matches an app: higher is better, `None` for no match. A
/// prefix of the name beats a word start, which beats a substring, a keyword (the exe's name)
/// and finally typos or letters in order. The edit-distance work is bounded to short names
/// and a length-scaled threshold; arbitrary input cannot turn a keystroke into quadratic work.
pub fn score(query: &str, name: &str, keywords: &[String]) -> Option<u32> {
    if query.is_empty() {
        return Some(0);
    }
    let name = name.to_lowercase();
    if name == query {
        return Some(1400);
    }
    if name.starts_with(query) {
        return Some(1000 - (name.len() - query.len()).min(200) as u32);
    }
    if name
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w.starts_with(query))
    {
        return Some(800);
    }
    let initials: String = name
        .split(|c: char| !c.is_alphanumeric())
        .filter_map(|w| w.chars().next())
        .collect();
    if initials.starts_with(query) {
        return Some(750);
    }
    if name.contains(query) {
        return Some(600);
    }
    if keywords.iter().any(|k| k.to_lowercase().starts_with(query)) {
        return Some(500);
    }
    let mut letters = name.chars();
    let mut gaps = 0u32;
    let subsequence = query
        .chars()
        .all(|q| {
            for c in letters.by_ref() {
                if c == q {
                    return true;
                }
                gaps += 1;
            }
            false
        })
        .then(|| 300u32.saturating_sub(gaps.min(250)));
    let limit = match query.chars().count() {
        0..=3 => 0,
        4..=7 => 1,
        8..=12 => 2,
        _ => 3,
    };
    if limit == 0 {
        return subsequence;
    }
    let typo = std::iter::once(name.as_str())
        .chain(name.split(|c: char| !c.is_alphanumeric()))
        .chain(keywords.iter().map(String::as_str))
        .filter_map(|candidate| {
            let candidate = candidate.to_lowercase();
            if query.is_ascii() && candidate.is_ascii() {
                edit_distance(query.as_bytes(), candidate.as_bytes(), limit)
            } else {
                edit_distance(
                    &query.chars().collect::<Vec<_>>(),
                    &candidate.chars().collect::<Vec<_>>(),
                    limit,
                )
            }
        })
        .min()
        .map(|distance| 460 - distance as u32 * 60);
    typo.max(subsequence)
}

/// Banded optimal-string-alignment Damerau-Levenshtein: includes adjacent transpositions.
/// Three stack rows avoid per-candidate matrices; length checks bound work before scanning.
fn edit_distance<T: Eq>(a: &[T], b: &[T], limit: usize) -> Option<usize> {
    const MAX: usize = 64;
    if a.len().max(b.len()) > MAX || a.len().abs_diff(b.len()) > limit {
        return None;
    }
    let far = limit + 1;
    let mut previous_previous = [far; MAX + 1];
    let mut previous = [far; MAX + 1];
    for (j, value) in previous.iter_mut().enumerate().take(b.len() + 1) {
        *value = j;
    }
    for i in 1..=a.len() {
        let mut current = [far; MAX + 1];
        current[0] = i;
        let start = i.saturating_sub(limit).max(1);
        let end = (i + limit).min(b.len());
        let mut best = current[0];
        for j in start..=end {
            current[j] = (previous[j] + 1)
                .min(current[j - 1] + 1)
                .min(previous[j - 1] + usize::from(a[i - 1] != b[j - 1]));
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                current[j] = current[j].min(previous_previous[j - 2] + 1);
            }
            best = best.min(current[j]);
        }
        if best > limit {
            return None;
        }
        previous_previous = previous;
        previous = current;
    }
    (previous[b.len()] <= limit).then_some(previous[b.len()])
}

/// The apps for `query`, best first; with no query, the most recently run first.
pub fn results<'a>(apps: &'a [App], history: &History, query: &str) -> Vec<&'a App> {
    let query = query.trim().to_lowercase();
    let now = index::epoch_ms();
    let usage: std::collections::HashMap<_, _> = history
        .recent
        .iter()
        .enumerate()
        .map(|(rank, recent)| (recent.id.as_str(), (rank, recent)))
        .collect();
    let mut scored: Vec<(u32, usize, &App)> = apps
        .iter()
        .filter_map(|app| {
            let (rank, boost) = usage
                .get(app.id.as_str())
                .map_or((usize::MAX, 0), |(rank, r)| {
                    let days = now.saturating_sub(r.last) / 86_400_000;
                    let recency = match days {
                        0 => 40,
                        1..=6 => 20,
                        7..=29 => 10,
                        _ => 0,
                    };
                    (*rank, r.count.min(50) + recency)
                });
            Some((score(&query, &app.name, &app.keywords)? + boost, rank, app))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(a.1.cmp(&b.1))
            .then_with(|| a.2.name.cmp(&b.2.name))
    });
    scored.into_iter().map(|(_, _, app)| app).collect()
}

pub struct Launcher {
    field: Option<TextField>,
    window: Option<HWND>,
    /// Where the search text goes (device px): inside the field's well, after its glyph.
    field_rect: Rect,
    /// Single-line row height captured from the active theme, design px.
    row_h: f32,
    query: String,
    /// Instant calculator / unit-conversion answer for `query`.
    answer: Option<Answer>,
    /// Brief feedback after copying an answer or path.
    copied_notice: Option<String>,
    apps: Vec<App>,
    history: History,
    history_path: Option<PathBuf>,
    /// The result chosen with the keyboard.
    chosen: usize,
    /// The pinned grid's first cell (it pages by rows of six; lists scroll).
    top: usize,
    /// The results' (or the clipboard's) scroll position: only that list scrolls.
    scroll: Scroll,
    icons: Vec<(String, Option<Arc<Image>>)>,
    loading: bool,
    compact: bool,
    all_apps: bool,
    pins: Vec<Pinned>,
    pinned_apps: Vec<App>,
    extras: Vec<App>,
    recommended: Vec<App>,
    recent_files: Vec<App>,
    files: bool,
    indexed_files: Option<Vec<App>>,
    file_sizes: HashMap<String, String>,
    // Separate from COM app discovery; a cold AppsFolder build must not delay instant files.
    index_lane: Option<glaze_bars::flyouts::Lane<()>>,
    index_generation: Arc<AtomicU64>,
    clipboard_open: bool,
    clipboard: Option<glaze_bars::flyouts::clipboard::History>,
    clip_thumbs: Vec<Option<Arc<Image>>>,
    menu_entries: Vec<Entry<PanelCommand>>,
    user: String,
}

/// The search field's well and the text's rectangle inside it at scale `s` (device px): the
/// well spans the panel inside its padding; the text sits between the search glyph and clear ×.
fn field_rects(s: f32, pad: f32) -> (Rect, Rect) {
    let px = |v: f32| (v * s).round();
    let width = px(Launcher::WIDTH);
    let well = Rect::new(px(pad), px(pad), width - 2.0 * px(pad), px(FIELD));
    let inner = Rect {
        left: well.left + px(12.0) + px(18.0) + px(8.0),
        right: well.right - px(34.0),
        ..well
    };
    let line = (FIELD_TEXT * s * 1.33).ceil().min(inner.height());
    let top = (inner.top + (inner.height() - line) / 2.0).round();
    (
        well,
        Rect {
            top,
            bottom: top + line,
            ..inner
        },
    )
}

/// The search text's size, design px (Spotlight's large field).
const FIELD_TEXT: f32 = 16.0;

impl Launcher {
    pub fn new(cx: &mut Cx, window: HWND) -> Self {
        let theme = cx.look.theme();
        let pad = theme.metrics.pad;
        let row_h = theme.metrics.row_single;
        let field_rect = field_rects(cx.scale, pad).1;
        let cache = files::local("apps.json").ok();
        let fresh = cache
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok()?.modified().ok())
            .is_some_and(|at| SystemTime::now().duration_since(at).unwrap_or_default() < STALE);
        let mut apps = cache
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|json| index::parse_cache(&json))
            .unwrap_or_default();
        if apps.is_empty() || !fresh {
            cx.lanes.apps(|builder| Reply::Apps(builder.build()));
        }
        crate::integrations::launcher_entries(&mut apps);
        let history_path = files::local("launcher.json").ok();
        let history = history_path
            .as_deref()
            .map(History::load)
            .unwrap_or_default();
        let config = &cx.bars.config().launcher;
        let pins = config
            .pinned
            .clone()
            .or_else(|| cx.bars.config().dock.pinned.clone())
            .unwrap_or_default();
        let compact = matches!(config.layout.native(), LauncherLayout::Compact);
        let files = config.files;
        let mut launcher = Self {
            field: None,
            window: Some(window),
            field_rect,
            row_h,
            query: String::new(),
            answer: None,
            copied_notice: None,
            loading: apps.is_empty(),
            apps,
            history,
            history_path,
            chosen: 0,
            top: 0,
            scroll: Scroll::new(&theme.motion),
            icons: Vec::new(),
            compact,
            all_apps: false,
            pins,
            pinned_apps: vec![],
            extras: settings(),
            recommended: vec![],
            recent_files: vec![],
            files,
            indexed_files: None,
            file_sizes: HashMap::new(),
            index_lane: None,
            index_generation: Arc::new(AtomicU64::new(0)),
            clipboard_open: false,
            clipboard: None,
            clip_thumbs: Vec::new(),
            menu_entries: vec![],
            user: String::new(),
        };
        launcher.resolve_pins();
        launcher
    }

    const WIDTH: f32 = 560.0;

    /// A launcher over `apps` with `field` (tests), as it opens at scale 1.
    #[cfg(test)]
    pub fn with(field: TextField, apps: Vec<App>, history: History) -> Self {
        let theme = super::look::Look::default().theme();
        let pad = theme.metrics.pad;
        let row_h = theme.metrics.row_single;
        Self {
            field: Some(field),
            window: None,
            field_rect: field_rects(1.0, pad).1,
            row_h,
            query: String::new(),
            answer: None,
            copied_notice: None,
            loading: false,
            apps,
            history,
            history_path: None,
            chosen: 0,
            top: 0,
            scroll: Scroll::default(),
            icons: Vec::new(),
            compact: true,
            all_apps: false,
            pins: vec![],
            pinned_apps: vec![],
            extras: vec![],
            recommended: vec![],
            recent_files: vec![],
            files: false,
            indexed_files: None,
            file_sizes: HashMap::new(),
            index_lane: None,
            index_generation: Arc::new(AtomicU64::new(0)),
            clipboard_open: false,
            clipboard: None,
            clip_thumbs: Vec::new(),
            menu_entries: vec![],
            user: String::new(),
        }
    }

    #[cfg(test)]
    pub fn with_query(apps: Vec<App>, query: &str) -> Self {
        let theme = super::look::Look::default().theme();
        let pad = theme.metrics.pad;
        let mut l = Self {
            field: None,
            window: None,
            field_rect: field_rects(1.0, pad).1,
            row_h: theme.metrics.row_single,
            query: query.into(),
            answer: calc::evaluate(query),
            copied_notice: None,
            apps,
            history: History::default(),
            history_path: None,
            chosen: 0,
            top: 0,
            scroll: Scroll::default(),
            icons: vec![],
            loading: false,
            compact: true,
            all_apps: false,
            pins: vec![],
            pinned_apps: vec![],
            extras: vec![],
            recommended: vec![],
            recent_files: vec![],
            files: false,
            indexed_files: None,
            file_sizes: HashMap::new(),
            index_lane: None,
            index_generation: Arc::new(AtomicU64::new(0)),
            clipboard_open: false,
            clipboard: None,
            clip_thumbs: Vec::new(),
            menu_entries: vec![],
            user: String::new(),
        };
        l.restart();
        l
    }

    #[cfg(test)]
    pub fn with_clipboard(
        field: TextField,
        history: glaze_bars::flyouts::clipboard::History,
    ) -> Self {
        let mut l = Self::with(field, Vec::new(), History::default());
        l.clipboard_open = true;
        l.clip_thumbs = vec![None; history.entries.len()];
        l.clipboard = Some(history);
        l
    }

    #[cfg(test)]
    pub fn win11(field: TextField, apps: Vec<App>) -> Self {
        let mut launcher = Self::with(field, apps, History::default());
        launcher.compact = false;
        launcher.pins = launcher
            .apps
            .iter()
            .take(6)
            .map(|a| Pinned {
                path: a.path.clone(),
                name: Some(a.name.clone()),
            })
            .collect();
        launcher.resolve_pins();
        launcher
    }

    /// The field's rectangle at scale `s` (tests create the field there).
    #[cfg(test)]
    pub fn field_rect(s: f32) -> Rect {
        let pad = super::look::Look::default().theme().metrics.pad;
        field_rects(s, pad).1
    }

    /// The search text's size at scale `s`, device px.
    pub fn field_text(s: f32) -> f32 {
        FIELD_TEXT * s
    }

    fn grid(&self) -> bool {
        !self.compact && !self.all_apps && self.query.trim().is_empty() && !self.clipboard_open
    }

    fn resolve_pins(&mut self) {
        self.pinned_apps = self
            .pins
            .iter()
            .map(|pin| resolve_pin(pin, &self.apps, None))
            .collect();
    }

    fn refresh_pins(&mut self, cx: &mut Cx) -> bool {
        let pins: Vec<_> = self
            .pins
            .iter()
            .map(|pin| {
                let described = cx.bars.describe_pin(&pin.path);
                resolve_pin(pin, &self.apps, described.as_ref())
            })
            .collect();
        if pins == self.pinned_apps {
            return false;
        }
        self.pinned_apps = pins;
        self.load_icons(cx);
        true
    }

    fn shown(&self) -> Vec<&App> {
        if self.grid() {
            return self.pinned_apps.iter().collect();
        }
        let mut found = results(&self.apps, &self.history, &self.query);
        if !self.query.trim().is_empty() {
            let extras = results(&self.extras, &self.history, &self.query);
            found.extend(
                extras
                    .iter()
                    .copied()
                    .filter(|a| a.id.starts_with("settings:")),
            );
            if let Some(files) = &self.indexed_files {
                // The service has already applied filters and ranked these names. App fuzzy
                // search would incorrectly reject `ext:`/`path:` and scramble file ranking.
                found.extend(files.iter());
            } else {
                found.extend(extras.into_iter().filter(|a| a.id.starts_with("file:")));
            }
        } else if self.all_apps {
            found.sort_by_cached_key(|a| a.name.to_lowercase());
        } else if !self.recent_files.is_empty() {
            // In Compact mode with no query, surface recent files under their own section.
            found.extend(self.recent_files.iter().take(4));
        }
        found
    }

    /// Clipboard entries matching the current search query, preserving original indices for paste.
    fn filtered_clips(&self) -> Vec<(usize, &glaze_bars::flyouts::clipboard::Entry)> {
        let Some(history) = &self.clipboard else {
            return Vec::new();
        };
        let q = self.query.trim().to_lowercase();
        history
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| q.is_empty() || e.text.to_lowercase().contains(&q))
            .collect()
    }

    /// Decodes the icons of the results on screen and a few around them (and keeps no others).
    fn load_icons(&mut self, cx: &mut Cx) {
        let (first, count) = if self.grid() {
            (self.top, 12)
        } else {
            let row = (self.row_h * cx.scale).round().max(1.0);
            let first = (self.scroll.offset(Instant::now()) / row) as usize;
            (first.saturating_sub(4), ROWS + 8)
        };
        let wanted: Vec<(String, Option<String>)> = self
            .shown()
            .into_iter()
            .skip(first)
            .take(count)
            .map(|a| (a.id.clone(), a.icon.clone()))
            .collect();
        self.icons = wanted
            .into_iter()
            .map(|(id, path)| {
                let image = cx.image(path.as_deref());
                (id, image)
            })
            .collect();
    }

    fn icon(&self, id: &str) -> Option<Arc<Image>> {
        self.icons
            .iter()
            .find(|(i, _)| i == id)
            .and_then(|(_, image)| image.clone())
    }

    fn search_files(&mut self, cx: &mut Cx) {
        let generation = self.index_generation.fetch_add(1, Ordering::Relaxed) + 1;
        self.indexed_files = None;
        self.file_sizes.clear();
        if !self.files || self.query.trim().is_empty() || self.clipboard_open {
            return;
        }
        let query = self.query.clone();
        let latest = self.index_generation.clone();
        super::Lanes::run(
            &mut self.index_lane,
            "launcher-files",
            || (),
            &cx.lanes.replies,
            &cx.lanes.waker,
            move |_| {
                if latest.load(Ordering::Relaxed) != generation {
                    return Reply::Done;
                }
                let request = glaze_index::Request::Search {
                    query: query.clone(),
                    limit: 50,
                };
                let hits = glaze_index::pipe::request(&request, 250)
                    .ok()
                    .filter(|r| r.error.is_none())
                    .map(|r| r.hits);
                Reply::IndexedFiles { query, hits }
            },
        );
    }

    fn launch(&mut self, index: usize) -> Effect {
        let Some(app) = self.shown().get(index).map(|a| (*a).clone()) else {
            return Effect::None;
        };
        open_with_native_files(&app);
        self.history.record(&app.id, &app.path, index::epoch_ms());
        if let Some(path) = &self.history_path {
            self.history.save(path);
        }
        Effect::Close
    }

    fn build_item_menu(&mut self, app: &App) -> Effect {
        let mut entries = Vec::new();
        entries.push(Entry::action(
            "Open",
            PanelCommand::OpenItem(app.path.clone()),
        ));
        let is_setting = app.id.starts_with("settings:");
        let is_file = app.id.starts_with("file:");
        if !is_setting && !is_file && !app.packaged {
            entries.push(Entry::action(
                "Run as administrator",
                PanelCommand::RunAsAdmin(app.path.clone()),
            ));
        }
        if !is_setting && !app.path.starts_with("shell:") && !app.path.starts_with("ms-settings:") {
            entries.push(Entry::action(
                "Open file location",
                PanelCommand::OpenLocation(app.path.clone()),
            ));
            entries.push(Entry::action(
                "Copy path",
                PanelCommand::CopyText(app.path.clone()),
            ));
        }
        if !is_setting && !is_file {
            entries.push(Entry::Separator);
            let pin = Pinned {
                path: app.path.clone(),
                name: Some(app.name.clone()),
            };
            entries.push(
                if self
                    .pins
                    .iter()
                    .any(|p| p.path.eq_ignore_ascii_case(&app.path))
                {
                    Entry::action(
                        "Unpin from launcher",
                        PanelCommand::UnpinLauncher(app.path.clone()),
                    )
                } else {
                    Entry::action("Pin to launcher", PanelCommand::PinLauncher(pin.clone()))
                },
            );
            entries.push(Entry::action("Pin to dock", PanelCommand::PinDock(pin)));
        }
        self.menu_entries = entries;
        Effect::Menu
    }

    fn choose(&mut self, delta: isize, cx: &mut Cx) -> Effect {
        let has_answer = !self.clipboard_open && self.answer.is_some();
        let count = if self.clipboard_open {
            self.filtered_clips().len()
        } else {
            self.shown().len() + usize::from(has_answer)
        };
        if count == 0 {
            return Effect::None;
        }
        self.chosen = (self.chosen as isize + delta).rem_euclid(count as isize) as usize;
        if self.grid() {
            let row = self.chosen / 6;
            if row < self.top / 6 {
                self.top = row * 6;
            } else if row >= self.top / 6 + 2 {
                self.top = (row - 1) * 6;
            }
        } else {
            let s = cx.scale;
            if self.clipboard_open {
                let stride = ((CLIP_CARD + CLIP_GAP) * s).round();
                let top = self.chosen as f32 * stride;
                self.scroll
                    .reveal(top, top + (CLIP_CARD * s).round(), Instant::now());
            } else if !(has_answer && self.chosen == 0) {
                let idx = self.chosen - usize::from(has_answer);
                let (tops, _) = positions(&self.shown(), self.row_h, s);
                if let Some(&top) = tops.get(idx) {
                    let row = (self.row_h * s).round();
                    self.scroll.reveal(top, top + row, Instant::now());
                }
            }
        }
        self.load_icons(cx);
        Effect::Redraw
    }

    /// Back to the top of a new list.
    fn restart(&mut self) {
        self.chosen = 0;
        self.top = 0;
        self.scroll.reset();
    }

    /// A pinned app in the grid: its icon over its name, centred.
    fn cell(&self, f: &mut Frame, n: usize, app: &App, r: Rect) {
        let c = f.theme.color;
        let id = LIST + n as HitId;
        let radius = f.px(f.theme.radius.small + 4.0);
        let chosen = if n == self.chosen {
            c.accent_wash
        } else {
            Rgba::TRANSPARENT
        };
        f.fill(r, radius, chosen);
        f.wash(id, r, radius, true);
        let size = f.px(32.0);
        let icon = Rect::new(
            (r.left + (r.width() - size) / 2.0).round(),
            r.top + f.px(10.0),
            size,
            size,
        );
        match self.icon(&app.id) {
            Some(image) => f.push(Op::Image {
                rect: icon,
                image,
                opacity: 1.0,
                source: None,
            }),
            None => f.icon(icon, Icon::Apps, 26.0, c.label),
        }
        let label = Rect::new(
            r.left + f.px(4.0),
            icon.bottom + f.px(6.0),
            r.width() - f.px(8.0),
            f.line(TextRole::Footnote),
        );
        f.text_in(label, &app.name, TextRole::Footnote, c.label, Align::Center);
        f.focus_ring(id, r, radius);
        f.hit(id, r, Role::Button, &app.name, true, None);
    }

    /// Draws the instant calculator / unit conversion card above the results.
    fn draw_answer(&self, f: &mut Frame, rect: Rect, answer: &Answer, selected: bool) {
        let c = f.theme.color;
        let radius = f.px(f.theme.radius.card);
        f.fill(rect, radius, if selected { c.accent_wash } else { c.card });
        f.wash(ANSWER, rect, radius, true);
        let inner = rect.inflate(-f.px(10.0));
        let badge_d = f.px(34.0);
        let (badge_slot, rest) = inner.take_left(badge_d, f.px(10.0));
        let badge = badge_slot.place(badge_d, badge_d, Align::Center, Align::Center);
        f.fill(badge, badge_d / 2.0, c.accent);
        f.icon(badge, Icon::Sparkles, 16.0, c.on_accent);
        let hint = self.copied_notice.as_deref().unwrap_or("Copy");
        let hint_style = f.font(TextRole::Footnote);
        let (hw, _) = f.text.measure(hint, &hint_style);
        let (hint_rect, text_area) = rest.take_right((hw + f.px(10.0)).ceil(), f.px(8.0));
        f.text_in(hint_rect, hint, TextRole::Footnote, c.accent, Align::End);
        let (val_r, det_r) = text_area.take_top(f.line(TextRole::Title2), 0.0);
        f.text_in(val_r, &answer.value, TextRole::Title2, c.label, Align::Start);
        f.text_in(det_r, &answer.detail, TextRole::Footnote, c.secondary, Align::Start);
        f.focus_ring(ANSWER, rect, radius);
        f.hit(
            ANSWER,
            rect,
            Role::Button,
            &format!("{} ({})", answer.value, answer.detail),
            true,
            Some(selected),
        );
    }

    /// Draws one clipboard entry preview card.
    fn draw_clip(
        &self,
        f: &mut Frame,
        orig_index: usize,
        display_index: usize,
        entry: &glaze_bars::flyouts::clipboard::Entry,
        rect: Rect,
    ) {
        let c = f.theme.color;
        let id = CLIP + orig_index as HitId;
        let radius = f.px(f.theme.radius.card);
        let selected = display_index == self.chosen;
        f.fill(rect, radius, if selected { c.accent_wash } else { c.card });
        f.wash(id, rect, radius, true);
        let inner = rect.inflate(-f.px(10.0));
        let lead_d = f.px(34.0);
        let (lead_slot, rest) = inner.take_left(lead_d, f.px(10.0));
        let lead = lead_slot.place(lead_d, lead_d, Align::Center, Align::Center);
        if let Some(thumb) = self.clip_thumbs.get(orig_index).cloned().flatten() {
            f.push(Op::RoundedImage {
                rect: lead,
                image: thumb,
                opacity: 1.0,
                source: None,
                radius: f.px(f.theme.radius.small),
            });
        } else {
            let icon = match entry.kind {
                ClipKind::Link => Icon::Globe,
                ClipKind::Image => Icon::Photo,
                ClipKind::Text | ClipKind::Other => Icon::Clipboard,
            };
            f.fill(lead, f.px(f.theme.radius.small + 2.0), c.fill);
            f.icon(lead, icon, 16.0, c.secondary);
        }
        let kind_label = match entry.kind {
            ClipKind::Link => "Link",
            ClipKind::Image => "Image",
            ClipKind::Text => "Text",
            ClipKind::Other => "Clip",
        };
        let badge_style = f.font(TextRole::Caption);
        let (bw, _) = f.text.measure(kind_label, &badge_style);
        let badge_w = (bw + f.px(12.0)).max(f.px(24.0)).round();
        let (badge_r, text_area) = rest.take_right(badge_w, f.px(8.0));
        f.badge(
            badge_r.left,
            badge_r.top + badge_r.height() / 2.0,
            kind_label,
            None,
        );
        let clean = entry.text.replace(['\r', '\n'], " ");
        let body_style = f.font(TextRole::Callout);
        let (tw, _) = f.text.measure(&clean, &body_style);
        if tw <= text_area.width() {
            f.text_in(text_area, &clean, TextRole::Callout, c.label, Align::Start);
        } else {
            f.paragraph(
                text_area.left,
                text_area.top,
                text_area.width(),
                &clean,
                TextRole::Callout,
                c.label,
                2,
            );
        }
        f.focus_ring(id, rect, radius);
        f.hit(id, rect, Role::Button, &clean, true, Some(selected));
    }
}

/// What a result is, for its section header: an app, a Settings page or a file.
fn kind(app: &App) -> &'static str {
    if app.id.starts_with("settings:") {
        "Settings"
    } else if app.id.starts_with("file:") {
        "Files"
    } else {
        "Apps"
    }
}

/// Each result's top in the scrolled list and the list's height (device px at `s`): a
/// section header before each kind (apps, Settings pages, files), then its rows.
fn positions(shown: &[&App], row_design: f32, s: f32) -> (Vec<f32>, f32) {
    let px = |v: f32| (v * s).round();
    let (header, row) = (px(HEADER), px(row_design));
    let mut tops = Vec::with_capacity(shown.len());
    let mut y = 0.0;
    let mut category = "";
    for app in shown {
        if kind(app) != category {
            category = kind(app);
            y += header;
        }
        tops.push(y);
        y += row;
    }
    (tops, y)
}

/// A section header's height inside the list, design px.
const HEADER: f32 = 26.0;

impl Panel for Launcher {
    fn width(&self) -> f32 {
        Self::WIDTH
    }

    fn view(&self, kit: &mut Kit) {
        let shown = self.shown();
        kit.frame(|f, area| {
            let c = f.theme.color;
            let pad = f.theme.metrics.pad;
            let row_design = f.theme.metrics.row_single;
            // The field: a well with the search glyph, placeholder, RichEdit text, and clear ×.
            let (well, field) = field_rects(f.s, pad);
            let radius = f.control_radius(well.height());
            f.fill(well, radius, c.well);
            let glyph = Rect {
                left: well.left + f.px(12.0),
                right: well.left + f.px(12.0) + f.px(18.0),
                ..well
            };
            f.icon(
                glyph,
                if self.clipboard_open {
                    Icon::Clipboard
                } else {
                    Icon::Search
                },
                16.0,
                c.secondary,
            );
            if self.query.is_empty() {
                let placeholder = if self.clipboard_open {
                    "Filter clipboard history…"
                } else {
                    "Search apps, files, settings, or calculate…"
                };
                let style = f.font(TextRole::Body);
                let (_, h) = f.text.measure("Ag", &style);
                let y = well.top + (well.height() - h) / 2.0;
                f.label_styled(
                    field.left + f.px(2.0),
                    y,
                    placeholder,
                    &style,
                    c.tertiary,
                    field.width(),
                );
            } else {
                let clear = Rect {
                    left: well.right - f.px(32.0),
                    right: well.right - f.px(4.0),
                    ..well
                };
                header_button(f, CLEAR_QUERY, clear, Icon::Close, 24.0, "Clear search", false, true);
            }
            if let Some(text) = &self.field {
                text.set_style(
                    &glaze_ui::TextStyle::new(&f.theme.font.family, Self::field_text(f.s)),
                    c.label,
                );
                f.push(Op::TextField {
                    rect: field,
                    field: text.clone(),
                    revision: text.revision(),
                });
                if let Some(caret) = text.caret() {
                    f.fill(caret, 0.0, c.label);
                }
            } else if !self.query.is_empty() {
                let style = glaze_ui::TextStyle::new(&f.theme.font.family, Self::field_text(f.s));
                let (_, h) = f.text.measure("Ag", &style);
                let y = well.top + (well.height() - h) / 2.0;
                f.label_styled(
                    field.left + f.px(2.0),
                    y,
                    &self.query,
                    &style,
                    c.label,
                    field.width(),
                );
            }
            let mut column = Stack::column(
                Rect {
                    top: well.bottom + f.px(10.0),
                    ..area
                },
                f.px(6.0),
            );
            // Reserve room for the footer (separator + control bar).
            let foot = f.px(9.0) + f.px(f.theme.metrics.control) + 2.0 * f.px(6.0);
            let cap = f.px(ROWS as f32 * row_design + 2.0 * HEADER);
            let room = (column.rest().height() - foot).min(cap).max(f.px(row_design));

            if self.clipboard_open {
                let clips = self.filtered_clips();
                let title = if clips.is_empty() {
                    "Clipboard history".to_owned()
                } else {
                    format!("Clipboard history ({})", clips.len())
                };
                f.section_header(
                    column.next(f.px(24.0)),
                    &title,
                    Some((BACK_CLIPBOARD, "Back")),
                );
                match &self.clipboard {
                    None => {
                        let h = f.empty(
                            column.rest(),
                            Some(Icon::Clipboard),
                            "Reading clipboard history…",
                            None,
                        );
                        column.next(h);
                    }
                    Some(h) if !h.enabled => {
                        let height = f.empty(
                            column.rest(),
                            Some(Icon::Clipboard),
                            "Clipboard history is off",
                            Some("Turn on Clipboard history in Windows Settings to see clips here."),
                        );
                        column.next(height);
                        super::kit::link(f, &mut column, SETTINGS, "Clipboard settings");
                    }
                    Some(h) if h.entries.is_empty() => {
                        let height = f.empty(
                            column.rest(),
                            Some(Icon::Clipboard),
                            "Clipboard is empty",
                            Some("Copy text, links, or images and they will appear here."),
                        );
                        column.next(height);
                    }
                    Some(_) if clips.is_empty() => {
                        let height = f.empty(
                            column.rest(),
                            Some(Icon::Search),
                            "No matching clips",
                            Some("Press Escape to clear the filter."),
                        );
                        column.next(height);
                    }
                    Some(_) => {
                        let card_h = f.px(CLIP_CARD);
                        let gap = f.px(CLIP_GAP);
                        let n = clips.len() as f32;
                        let content = n * card_h + (n - 1.0).max(0.0) * gap;
                        let viewport = column.next(content.min(room));
                        let width = viewport.width();
                        f.scroll(viewport, &self.scroll, Instant::now(), |f, at| {
                            let mut list =
                                Stack::column(Rect::new(at.x, at.y, width, content), gap);
                            for (pos, &(orig_idx, item)) in clips.iter().enumerate() {
                                self.draw_clip(f, orig_idx, pos, item, list.next(card_h));
                            }
                            content
                        });
                    }
                }
            } else if self.grid() {
                f.section_header(column.next(f.px(24.0)), "Pinned", None);
                if shown.is_empty() {
                    let h = f.empty(
                        column.rest(),
                        Some(Icon::Pin),
                        "Pin apps from All apps",
                        None,
                    );
                    column.next(h);
                } else {
                    let first = self.top / 6 * 6;
                    let count = shown.len().saturating_sub(first).min(12);
                    let (cell_h, gap) = (f.px(80.0), f.px(4.0));
                    let rows = count.div_ceil(6);
                    let inset = f.px(CARD_INSET);
                    let grid_h = rows as f32 * cell_h + rows.saturating_sub(1) as f32 * gap;
                    let card = column.next(grid_h + 2.0 * inset);
                    f.fill(card, f.px(f.theme.radius.card), c.card);
                    let grid = card.inflate(-inset);
                    for (n, app) in shown.iter().enumerate().skip(first).take(12) {
                        let r = layout::grid(grid, 6, gap, cell_h, n - first);
                        self.cell(f, n, app, r);
                    }
                }
                if !self.recommended.is_empty() {
                    column.space(f.px(4.0));
                    f.section_header(column.next(f.px(24.0)), "Recommended", None);
                    let items: Vec<_> = self.recommended.iter().take(3).collect();
                    let row_h = f.px(row_design);
                    let inset = f.px(CARD_INSET);
                    let card = column.next(items.len() as f32 * row_h + 2.0 * inset);
                    f.fill(card, f.px(f.theme.radius.card), c.card);
                    let inner = card.inflate(-inset);
                    let mut rows = Stack::column(inner, 0.0);
                    for (i, app) in items.iter().enumerate() {
                        let rect = rows.next(row_h);
                        if i > 0 {
                            row_separator(f, inner, rect.top);
                        }
                        let lead = self
                            .icon(&app.id)
                            .map_or(Lead::Icon(Icon::File), Lead::Image);
                        let r = ListRow {
                            id: RECOMMENDED + i as HitId,
                            lead,
                            title: &app.name,
                            subtitle: None,
                            accessory: Accessory::None,
                            selected: false,
                            enabled: true,
                        };
                        f.row(&r, rect);
                    }
                }
            } else {
                // Instant calculator / unit conversion card above ordinary results.
                let has_answer = self.answer.is_some();
                if let Some(answer) = &self.answer {
                    f.section_header(column.next(f.px(22.0)), "Answer", None);
                    let rect = column.next(f.px(ANSWER_CARD));
                    self.draw_answer(f, rect, answer, self.chosen == 0);
                }
                if shown.is_empty() && !has_answer {
                    let title = if self.loading {
                        "Finding apps…"
                    } else {
                        "No results"
                    };
                    let detail = (!self.loading && !self.query.is_empty())
                        .then_some("Try another term, a calculation, or a unit conversion.");
                    let h = f.empty(column.rest(), Some(Icon::Search), title, detail);
                    column.next(h);
                } else if !shown.is_empty() {
                    let (tops, content) = positions(&shown, row_design, f.s);
                    let list_room = (column.rest().height() - foot).min(cap).max(f.px(row_design));
                    let viewport = column.next(content.min(list_room));
                    let width = viewport.width();
                    let (header_h, row_h) = (f.px(HEADER), f.px(row_design));
                    let recent = self.query.trim().is_empty() && !self.history.recent.is_empty();
                    let answer_offset = usize::from(has_answer);
                    f.scroll(viewport, &self.scroll, Instant::now(), |f, at| {
                        let mut category = "";
                        for (i, app) in shown.iter().enumerate() {
                            let top = at.y + tops[i];
                            if kind(app) != category {
                                category = kind(app);
                                let title = if self.query.trim().is_empty() {
                                    match category {
                                        "Apps" if self.all_apps => "All apps",
                                        "Apps" if recent => "Recent & apps",
                                        "Files" => "Recent files",
                                        other => other,
                                    }
                                } else {
                                    category
                                };
                                f.section_header(
                                    Rect::new(at.x, top - header_h, width, header_h),
                                    title,
                                    None,
                                );
                            }
                            let lead = match kind(app) {
                                "Settings" => Lead::Icon(Icon::Settings),
                                "Files" => self.icon(&app.id).map_or(
                                    Lead::Icon(if self.file_sizes.contains_key(&app.id) {
                                        Icon::Folder
                                    } else {
                                        Icon::File
                                    }),
                                    Lead::Image,
                                ),
                                _ => self
                                    .icon(&app.id)
                                    .map_or(Lead::Icon(Icon::Apps), Lead::Image),
                            };
                            let is_selected = i + answer_offset == self.chosen;
                            let accessory = if is_selected && !app.id.starts_with("settings:") {
                                Accessory::Button(
                                    ROW_MENU + i as HitId,
                                    Icon::More,
                                    "Result actions",
                                )
                            } else if let Some(size) = self.file_sizes.get(&app.id) {
                                Accessory::Text(size)
                            } else {
                                Accessory::None
                            };
                            let r = ListRow {
                                id: LIST + i as HitId,
                                lead,
                                title: &app.name,
                                subtitle: None,
                                accessory,
                                selected: is_selected,
                                enabled: true,
                            };
                            f.row(&r, Rect::new(at.x, top, width, row_h));
                        }
                        content
                    });
                }
            }

            // Footer: user identity or keyboard hint on the left, actions on the right.
            let line = column.next(f.px(9.0));
            f.separator(line.left, line.right, line.top + f.px(4.0));
            let bar = column.next(f.px(f.theme.metrics.control));
            let mut rest = bar;
            for (id, icon, name, active) in [
                (POWER, Icon::Power, "Power", false),
                (SETTINGS, Icon::Settings, "Settings", false),
                (CLIPBOARD, Icon::Clipboard, "Clipboard history", self.clipboard_open),
            ] {
                let (button, left) = rest.take_right(bar.height(), f.px(4.0));
                header_button(f, id, button, icon, f.theme.metrics.control, name, active, true);
                rest = left;
            }
            let label = if self.all_apps { "Pinned" } else { "All apps" };
            let (w, _) = f.button_size(label, true);
            let (button, left_side) = rest.take_right(w, f.px(8.0));
            let icon = if self.all_apps { Icon::Pin } else { Icon::Apps };
            f.button(ALL, button, label, Some(icon), ButtonKind::Gray, true);
            if let Some(notice) = &self.copied_notice {
                f.text_in(left_side, notice, TextRole::Footnote, c.accent, Align::Start);
            } else if !self.user.is_empty() {
                let (badge, name) = left_side.take_left(bar.height(), f.px(8.0));
                f.fill(badge, badge.height() / 2.0, c.fill);
                f.icon(badge, Icon::User, 15.0, c.secondary);
                f.text_in(name, &self.user, TextRole::Callout, c.secondary, Align::Start);
            } else {
                let hint = if self.clipboard_open {
                    "↑↓ Choose · Enter Copy · Esc Back"
                } else {
                    "↑↓ Choose · Enter Open · … Actions"
                };
                f.text_in(left_side, hint, TextRole::Footnote, c.tertiary, Align::Start);
            }
            column.rect.top + column.used()
        });
    }

    fn activate(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        self.copied_notice = None;
        match id {
            CLEAR_QUERY => {
                self.query.clear();
                self.answer = None;
                if let Some(field) = &self.field {
                    let _ = field.set_text("");
                }
                self.restart();
                self.load_icons(cx);
                Effect::Redraw
            }
            BACK_CLIPBOARD => {
                self.clipboard_open = false;
                self.restart();
                self.load_icons(cx);
                Effect::Redraw
            }
            ANSWER => {
                if let Some(answer) = &self.answer {
                    if copy_text_to_clipboard(&answer.copy) {
                        self.copied_notice = Some(format!("Copied {}", answer.copy));
                    }
                    Effect::Redraw
                } else {
                    Effect::None
                }
            }
            ALL => {
                self.all_apps = !self.all_apps;
                self.clipboard_open = false;
                self.query.clear();
                self.answer = None;
                if let Some(field) = &self.field {
                    let _ = field.set_text("");
                }
                self.restart();
                self.load_icons(cx);
                Effect::Redraw
            }
            SETTINGS => {
                system::open(
                    if self.clipboard_open {
                        "ms-settings:clipboard"
                    } else {
                        "ms-settings:"
                    }
                    .into(),
                );
                Effect::Close
            }
            POWER => Effect::Switch(super::Kind::Power),
            CLIPBOARD => {
                self.clipboard_open = !self.clipboard_open;
                self.restart();
                if self.clipboard_open {
                    cx.lanes.clipboard(|lane| Reply::Clipboard(lane.read()));
                }
                Effect::Redraw
            }
            id if id >= ROW_MENU => {
                let Some(app) = self
                    .shown()
                    .get((id - ROW_MENU) as usize)
                    .copied()
                    .cloned()
                else {
                    return Effect::None;
                };
                self.build_item_menu(&app)
            }
            id if id >= CLIP => {
                let i = (id - CLIP) as usize;
                cx.lanes.clipboard(move |lane| match lane.paste(i) {
                    Ok(()) => Reply::Done,
                    Err(e) => Reply::Failed(e),
                });
                Effect::Close
            }
            id if id >= RECOMMENDED => {
                if let Some(app) = self.recommended.get((id - RECOMMENDED) as usize) {
                    open_with_native_files(app);
                    Effect::Close
                } else {
                    Effect::None
                }
            }
            id if id >= LIST => self.launch((id - LIST) as usize),
            _ => Effect::None,
        }
    }

    fn context(&mut self, id: HitId, _: &mut Cx) -> Effect {
        let Some(app) = id
            .checked_sub(LIST)
            .and_then(|i| self.shown().get(i as usize).copied())
            .cloned()
        else {
            return Effect::None;
        };
        if app.id.starts_with("settings:") {
            return Effect::None;
        }
        self.build_item_menu(&app)
    }

    fn menu(&mut self) -> Vec<Entry<PanelCommand>> {
        std::mem::take(&mut self.menu_entries)
    }

    fn command(&mut self, command: PanelCommand, cx: &mut Cx) -> Effect {
        match command {
            PanelCommand::OpenItem(path) => {
                system::open(path);
                return Effect::Close;
            }
            PanelCommand::RunAsAdmin(path) => {
                run_as_admin(&path);
                return Effect::Close;
            }
            PanelCommand::OpenLocation(path) => {
                open_file_location(&path);
                return Effect::Close;
            }
            PanelCommand::CopyText(text) => {
                if copy_text_to_clipboard(&text) {
                    self.copied_notice = Some("Copied to clipboard".into());
                }
                return Effect::Redraw;
            }
            _ => {}
        }
        let previous = self.pins.clone();
        let result = glaze_bars::config::path().and_then(|path| match command {
            PanelCommand::PinLauncher(pin) => {
                if !self
                    .pins
                    .iter()
                    .any(|p| p.path.eq_ignore_ascii_case(&pin.path))
                {
                    self.pins.push(pin);
                }
                glaze_bars::config::set_field(&path, "launcher", "pinned", &self.pins)
            }
            PanelCommand::UnpinLauncher(path_to_remove) => {
                self.pins
                    .retain(|p| !p.path.eq_ignore_ascii_case(&path_to_remove));
                glaze_bars::config::set_field(&path, "launcher", "pinned", &self.pins)
            }
            PanelCommand::PinDock(pin) => {
                let config = glaze_bars::BarsConfig::load(&path)?;
                let mut pins = config.dock.pinned.unwrap_or_default();
                if !pins.iter().any(|p| p.path.eq_ignore_ascii_case(&pin.path)) {
                    pins.push(pin);
                }
                glaze_bars::config::set_field(&path, "dock", "pinned", pins)
            }
            _ => Ok(()),
        });
        if let Err(e) = result {
            self.pins = previous;
            log::warn!("launcher pins: {e:#}");
        }
        self.resolve_pins();
        self.refresh_pins(cx);
        self.load_icons(cx);
        Effect::Redraw
    }

    fn wheel(&mut self, _: Option<HitId>, delta: i16, cx: &mut Cx) -> Effect {
        if self.grid() {
            return self.choose(if delta > 0 { -6 } else { 6 }, cx);
        }
        if !self.scroll.wheel(delta, cx.scale, Instant::now()) {
            return Effect::None;
        }
        self.load_icons(cx);
        Effect::Redraw
    }

    fn tick(&mut self, now: Instant, cx: &mut Cx) -> (bool, Option<Instant>) {
        let (scrolled, next) = self.scroll.tick(now);
        if scrolled {
            self.load_icons(cx);
        }
        (scrolled, next)
    }

    fn key(&mut self, key: u16, cx: &mut Cx) -> Option<Effect> {
        match key {
            k if k == VK_ESCAPE.0 => {
                if !self.query.is_empty() {
                    self.query.clear();
                    self.answer = None;
                    self.copied_notice = None;
                    if let Some(field) = &self.field {
                        let _ = field.set_text("");
                    }
                    self.restart();
                    self.load_icons(cx);
                    Some(Effect::Redraw)
                } else if self.clipboard_open {
                    self.clipboard_open = false;
                    self.restart();
                    self.load_icons(cx);
                    Some(Effect::Redraw)
                } else {
                    None
                }
            }
            k if k == VK_RIGHT.0 && self.grid() => Some(self.choose(1, cx)),
            k if k == VK_LEFT.0 && self.grid() => Some(self.choose(-1, cx)),
            k if k == VK_DOWN.0 => Some(self.choose(if self.grid() { 6 } else { 1 }, cx)),
            k if k == VK_UP.0 => Some(self.choose(if self.grid() { -6 } else { -1 }, cx)),
            k if k == VK_NEXT.0 => Some(self.choose(ROWS as isize, cx)),
            k if k == VK_PRIOR.0 => Some(self.choose(-(ROWS as isize), cx)),
            _ => None,
        }
    }

    fn reply(&mut self, reply: &Reply, cx: &mut Cx) -> bool {
        if let Reply::IndexedFiles { query, hits } = reply {
            if query != &self.query {
                return false;
            }
            self.file_sizes.clear();
            self.indexed_files = hits.as_ref().map(|hits| {
                hits.iter()
                    .map(|hit| {
                        let id = format!("file:{}", hit.path);
                        if hit.directory && hit.size_unknown {
                            self.file_sizes
                                .insert(id.clone(), "Size unknown".into());
                        } else if hit.directory {
                            self.file_sizes.insert(
                                id.clone(),
                                format!(
                                    "{} · {} {}",
                                    file_size(hit.size),
                                    hit.files,
                                    if hit.files == 1 { "file" } else { "files" }
                                ),
                            );
                        } else if let Some(parent) = short_parent(&hit.path) {
                            self.file_sizes.insert(id.clone(), parent);
                        }
                        App {
                            id,
                            path: hit.path.clone(),
                            name: hit.name.clone(),
                            icon: None,
                            keywords: vec![],
                            packaged: false,
                        }
                    })
                    .collect()
            });
            self.restart();
            self.load_icons(cx);
            return true;
        }
        if let Reply::Files(files) = reply {
            let files: Vec<_> = files
                .iter()
                .map(|f| App {
                    id: format!("file:{}", f.path),
                    path: f.path.clone(),
                    name: f.name.clone(),
                    icon: f.icon.clone(),
                    keywords: vec![],
                    packaged: false,
                })
                .collect();
            self.recommended = self
                .history
                .recent
                .iter()
                .filter_map(|r| self.apps.iter().find(|a| a.id == r.id).cloned())
                .take(2)
                .collect();
            self.recommended.extend(files.clone());
            self.recent_files = files.clone();
            self.extras.retain(|a| !a.id.starts_with("file:"));
            self.extras.extend(files);
            return self.grid() || self.query.trim().is_empty();
        }
        if let Reply::Clipboard(history) = reply {
            self.clip_thumbs = history
                .entries
                .iter()
                .map(|e| e.image.as_deref().and_then(|uri| decode_data_image(cx.ui, uri)))
                .collect();
            self.clipboard = Some(history.clone());
            return self.clipboard_open;
        }
        let Reply::Apps(apps) = reply else {
            return false;
        };
        let loading = std::mem::replace(&mut self.loading, false);
        if *apps == self.apps {
            return loading;
        }
        self.apps = apps.clone();
        crate::integrations::launcher_entries(&mut self.apps);
        self.resolve_pins();
        self.load_icons(cx);
        true
    }

    fn opened(&mut self, cx: &mut Cx) -> bool {
        // Load RichEdit after the first content frame; its cold DLL load must not delay the click.
        if let Some(window) = self.window.take() {
            match TextField::new(
                window,
                self.field_rect,
                false,
                Self::field_text(cx.scale),
                cx.look.theme().color.label,
            ) {
                Ok(field) => self.field = Some(field),
                Err(e) => {
                    log::warn!("launcher search field: {e:#}; opening Start");
                    glaze_bars::system::start_menu();
                    return false;
                }
            }
        }
        self.user = index::user_name();
        self.refresh_pins(cx);
        if self.files {
            cx.lanes
                .apps(|builder| Reply::Files(builder.recent_files(60)));
        }
        self.load_icons(cx);
        true
    }

    fn refresh(&mut self, cx: &mut Cx) -> bool {
        self.grid() && self.refresh_pins(cx)
    }

    fn field(&self) -> Option<&TextField> {
        self.field.as_ref()
    }

    fn text_changed(&mut self, cx: &mut Cx) -> Effect {
        let query = self
            .field
            .as_ref()
            .and_then(|f| f.text().ok())
            .unwrap_or_default();
        let query = query.trim_end_matches(['\r', '\n']).to_owned();
        if query != self.query {
            log::debug!("launcher: query {query:?}");
            self.query = query;
            self.copied_notice = None;
            self.answer = if self.clipboard_open {
                None
            } else {
                calc::evaluate(&self.query)
            };
            self.search_files(cx);
            self.restart();
            self.load_icons(cx);
        }
        Effect::Redraw
    }

    fn submit(&mut self, cx: &mut Cx) -> Effect {
        if self.clipboard_open {
            let clips = self.filtered_clips();
            if let Some(&(orig_idx, _)) = clips.get(self.chosen) {
                return self.activate(CLIP + orig_idx as HitId, cx);
            }
            return Effect::None;
        }
        if let Some(answer) = &self.answer {
            if self.chosen == 0 {
                let _ = copy_text_to_clipboard(&answer.copy);
                return Effect::Close;
            }
            return self.launch(self.chosen - 1);
        }
        self.launch(self.chosen)
    }
}

/// Decodes a `data:image/...;base64,...` clipboard image thumbnail.
fn decode_data_image(ui: &glaze_ui::Ui, uri: &str) -> Option<Arc<Image>> {
    let rest = uri.strip_prefix("data:")?;
    let (_, b64) = rest.split_once(";base64,")?;
    let mut bytes = Vec::with_capacity(b64.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in b64.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((buf >> bits) as u8);
        }
    }
    ui.decode_image(&bytes, (68, 68)).ok().map(Arc::new)
}

/// Returns the last folder segment of `path` (`C:\Users\alice\Docs\notes.txt` → `"Docs"`).
fn short_parent(path: &str) -> Option<String> {
    Path::new(path)
        .parent()?
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
}

/// Copies UTF-16 text onto the Windows clipboard (`CF_UNICODETEXT`).
fn copy_text_to_clipboard(text: &str) -> bool {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * 2;
    // SAFETY: standard Win32 clipboard sequence; GlobalAlloc ownership passes to Windows on success.
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let ok = (|| {
            let _ = EmptyClipboard();
            let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, bytes) else {
                return false;
            };
            let ptr = GlobalLock(mem);
            if ptr.is_null() {
                return false;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr().cast::<u8>(), ptr.cast::<u8>(), bytes);
            let _ = GlobalUnlock(mem);
            SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0))).is_ok()
        })();
        let _ = CloseClipboard();
        ok
    }
}

/// Launches `path` elevated via Windows' `"runas"` shell verb.
fn run_as_admin(path: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};
    let target = HSTRING::from(path);
    // SAFETY: `target` outlives the call.
    unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            &target,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Opens Explorer highlighting `path` (`/select,<path>`).
fn open_file_location(path: &str) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{path}\""))
        .spawn();
}

fn file_size(bytes: u64) -> String {
    for (unit, scale) in [
        ("TiB", 1u64 << 40),
        ("GiB", 1 << 30),
        ("MiB", 1 << 20),
        ("KiB", 1 << 10),
    ] {
        if bytes >= scale {
            return format!("{:.1} {unit}", bytes as f64 / scale as f64);
        }
    }
    format!("{bytes} B")
}

/// Route folders and the File Explorer entry to our on-demand browser only while opted in.
/// Path classification stays on a worker: a disconnected share must not hold up the launcher.
fn open_with_native_files(app: &App) {
    let enabled = glaze_config::Config::load().is_ok_and(|c| c.experimental.files_default);
    if !enabled {
        system::open(app.path.clone());
        return;
    }
    let path = app.path.clone();
    let files_entry =
        app.name.eq_ignore_ascii_case("File Explorer") || app.name.eq_ignore_ascii_case("Files");
    let _ = std::thread::Builder::new()
        .name("launcher-folder".into())
        .spawn(move || {
            use std::os::windows::process::CommandExt;
            let folder = if files_entry {
                Some("shell:profile".to_owned())
            } else if Path::new(&path).is_dir()
                || (path.starts_with("shell:") && !path.starts_with("shell:AppsFolder"))
            {
                Some(path.clone())
            } else {
                None
            };
            if let Some(folder) = folder
                && let Ok(executable) =
                    std::env::current_exe().map(|p| p.with_file_name("glaze-files.exe"))
                && std::process::Command::new(executable)
                    .args(["--", &folder])
                    .creation_flags(0x08000000)
                    .spawn()
                    .is_ok()
            {
                return;
            }
            system::open(path);
        });
}

/// A shortcut path and an AppsFolder id are different launch representations of one app.
/// Reuse the indexed icon by identity; unindexed/custom pins use the same shell icon cache.
fn resolve_pin(
    pin: &Pinned,
    apps: &[App],
    described: Option<&glaze_bars::icons::Described>,
) -> App {
    let matched = apps.iter().find(|app| {
        app.path.eq_ignore_ascii_case(&pin.path)
            || app.id.eq_ignore_ascii_case(&pin.path)
            || described
                .and_then(|d| d.aumid.as_ref())
                .is_some_and(|id| app.id.eq_ignore_ascii_case(id))
    });
    let name = pin
        .name
        .clone()
        .or_else(|| described.and_then(|d| d.name.clone()))
        .unwrap_or_else(|| glaze_bars::apps::file_stem(&pin.path));
    let mut names = apps
        .iter()
        .filter(|app| app.name.eq_ignore_ascii_case(&name));
    let by_name = names.next().filter(|_| names.next().is_none());
    if let Some(app) = matched.or(by_name) {
        let mut app = app.clone();
        app.path = pin.path.clone();
        app.name = pin.name.clone().unwrap_or(app.name);
        app.icon = app.icon.or_else(|| described.and_then(|d| d.icon.clone()));
        return app;
    }
    App {
        id: pin.path.clone(),
        path: pin.path.clone(),
        name,
        icon: described.and_then(|d| d.icon.clone()),
        keywords: vec![],
        packaged: false,
    }
}

fn settings() -> Vec<App> {
    super::settings_pages::PAGES
        .iter()
        .map(|(name, uri, words)| App {
            id: format!("settings:{uri}"),
            name: (*name).into(),
            path: format!("ms-settings:{uri}"),
            icon: None,
            keywords: words.iter().map(|s| (*s).into()).collect(),
            packaged: false,
        })
        .collect()
}

#[cfg(test)]
mod search_tests {
    use super::*;

    fn app(name: &str) -> App {
        App {
            id: name.into(),
            name: name.into(),
            path: name.into(),
            icon: None,
            keywords: vec![],
            packaged: false,
        }
    }

    #[test]
    fn typos_and_initials_find_the_intended_app() {
        let apps = [
            "Discord",
            "Visual Studio Code",
            "Chrome",
            "Calculator",
            "Disk Cleanup",
        ]
        .map(app);
        for (query, expected) in [
            ("dipcord", "Discord"),
            ("vsc", "Visual Studio Code"),
            ("chrme", "Chrome"),
            ("dicsord", "Discord"),
        ] {
            let found = results(&apps, &History::default(), query);
            assert_eq!(
                found.first().map(|a| a.name.as_str()),
                Some(expected),
                "{query}"
            );
        }
        assert!(results(&apps, &History::default(), "xyz").is_empty());
    }

    #[test]
    fn exact_prefix_and_word_starts_beat_fuzzy_matches() {
        assert!(score("chrome", "Chrome", &[]) > score("chrome", "Chromium", &[]));
        assert!(score("cal", "Calculator", &[]) > score("cal", "Google Calendar", &[]));
        assert!(score("code", "Visual Studio Code", &[]) > score("code", "Encoder", &[]));
    }

    #[test]
    fn shortcut_pins_share_indexed_icons_and_keep_their_launch_path() {
        let mut discord = app("Discord");
        discord.id = "com.squirrel.Discord.Discord".into();
        discord.path = format!(r"shell:AppsFolder\{}", discord.id);
        discord.icon = Some("discord.png".into());
        let pin = Pinned {
            path: r"C:\TaskBar\Discord.lnk".into(),
            name: None,
        };
        let described = glaze_bars::icons::Described {
            aumid: Some(discord.id.clone()),
            ..Default::default()
        };
        let resolved = resolve_pin(&pin, &[discord.clone()], Some(&described));
        assert_eq!(resolved.id, discord.id);
        assert_eq!(resolved.icon, discord.icon);
        assert_eq!(resolved.name, discord.name);
        assert_eq!(resolved.path, pin.path);
        let custom = resolve_pin(
            &pin,
            &[],
            Some(&glaze_bars::icons::Described {
                icon: Some("shortcut.png".into()),
                ..Default::default()
            }),
        );
        assert_eq!(custom.icon.as_deref(), Some("shortcut.png"));
    }

    #[test]
    fn recent_and_frequent_usage_boost_only_matching_apps() {
        let apps = ["Mail", "Maps", "Discord"].map(app);
        let mut history = History::default();
        history.record("Maps", "Maps", index::epoch_ms());
        assert_eq!(results(&apps, &history, "ma")[0].name, "Maps");
        for _ in 0..30 {
            history.record("Mail", "Mail", 1);
        }
        assert_eq!(results(&apps, &history, "ma")[0].name, "Maps");
        for _ in 0..30 {
            history.record("Mail", "Mail", 1);
        }
        assert_eq!(results(&apps, &history, "ma")[0].name, "Mail");
        assert_eq!(results(&apps, &history, "dipcord")[0].name, "Discord");
        assert!(results(&apps, &history, "xyz").is_empty());
    }

    #[test]
    #[ignore = "benchmarks the local installed-app cache under live desktop load"]
    fn installed_app_list_search_timing() {
        let apps = index::parse_cache(
            &std::fs::read_to_string(files::local("apps.json").unwrap()).unwrap(),
        )
        .unwrap();
        let history = History::default();
        for query in ["dipcord", "vsc", "chrme"] {
            let mut samples = Vec::new();
            for _ in 0..101 {
                let start = std::time::Instant::now();
                std::hint::black_box(results(std::hint::black_box(&apps), &history, query));
                samples.push(start.elapsed());
            }
            samples.sort();
            eprintln!(
                "{} apps, {query}: median {:?}, p95 {:?}",
                apps.len(),
                samples[50],
                samples[95]
            );
        }
    }
}
