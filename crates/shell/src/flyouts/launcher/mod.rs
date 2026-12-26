//! The launcher: one search field (windowless RichEdit, so IME, Arabic and CJK input work) over
//! everything that can be opened or done. Apps, open windows, settings, commands, themes, links,
//! snippets and files are all [`Item`]s: found by name (`rank.rs`), lifted by what was chosen
//! before, drawn by `view.rs`. Sums, units, colors, money, times and dates are answered while
//! typing (`answer.rs`).
//!
//! The tabs under the field narrow the search to one kind (Ctrl+1 to 9, Ctrl+Tab). Enter opens,
//! Ctrl+Enter or Ctrl+K lists what else can be done with a result (`actions.rs`), and Escape
//! goes back one step at a time.

pub(crate) mod actions;
mod answer;
mod calc;
mod color;
mod command;
mod currency;
mod details;
mod emoji;
mod item;
mod link;
pub(crate) mod paste;
pub(crate) mod plan;
mod rank;
mod view;
pub(crate) mod when;

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use glaze_bars::config::{LauncherConfig, LauncherLayout, Link, Pinned};
use glaze_bars::files;
use glaze_bars::flyouts::index::{self, App, History};
use glaze_bars::flyouts::{Lane, clipboard};
use glaze_bars::{layouts, system};
use glaze_ui::{HitId, Image, Rect, Scroll, TextField};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_K, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_SHIFT, VK_SPACE,
    VK_TAB, VK_UP, VK_V,
};

pub use self::actions::unfold;
pub use self::command::{Command, windows_work};
pub use self::currency::Rates;
pub use self::emoji::Pictures as EmojiPictures;
pub use self::details::{Details, icon, picture, preview, size, start as start_pictures, when};

use self::actions::{Act, Action};
use self::answer::Answer;
use self::command::Done;
use self::item::{Group, Item, Run};
use self::plan::Plan;
use self::rank::Memory;
use self::view::{Cells, List, Step};
use super::ask::{self, Asked};
use super::{Cx, Effect, LIST, Panel, Reply};
use crate::widgets::time::Stamp;

/// How long after an answer from an index that is still filling it is asked again.
const INDEX_AGAIN: Duration = Duration::from_millis(900);

const CLEAR: HitId = 10;
const SETTINGS: HitId = 11;
const POWER: HitId = 12;
const ACTIONS: HitId = 13;
const PRIMARY: HitId = 14;
const LEAVE: HitId = 15;
const SURE: HitId = 16;
/// A floating card itself, its way out, and the results it covers.
const HOLD: HitId = 17;
const CANCEL: HitId = 18;
const BESIDE: HitId = 19;
/// Pastes what was chosen one after the other.
// 20 and 21 are `ask`’s, which shows within this panel.
const APART: HitId = 22;
const TAB: HitId = 40;
const ACTION: HitId = 100;

/// How old the app index may be before it is rebuilt in the background.
const STALE: Duration = Duration::from_secs(10 * 60);
/// Results, files and suggestions shown among everything; a tab lists them all.
const RESULTS: usize = 9;
const FILES: usize = 6;
/// Files found by the words inside, beside everything else and alone.
const INSIDE: [usize; 2] = [3, 30];
const SUGGESTIONS: usize = 5;

/// What is searched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    Apps,
    Files,
    Windows,
    Clipboard,
    Emoji,
    Commands,
    Settings,
    Themes,
}

impl Scope {
    /// The tabs, in order.
    const TABS: [Self; 9] = [
        Self::All,
        Self::Apps,
        Self::Files,
        Self::Windows,
        Self::Clipboard,
        Self::Emoji,
        Self::Commands,
        Self::Settings,
        Self::Themes,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Apps => "Apps",
            Self::Files => "Files",
            Self::Windows => "Windows",
            Self::Clipboard => "Clipboard",
            Self::Emoji => "Emoji",
            Self::Commands => "Commands",
            Self::Settings => "Settings",
            Self::Themes => "Themes",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::All => "Search or calculate…",
            Self::Apps => "Search apps…",
            Self::Files => "Search files and folders…",
            Self::Windows => "Switch to a window…",
            Self::Clipboard => "Search what you copied…",
            Self::Emoji => "Search emoji…",
            Self::Commands => "Search commands…",
            Self::Settings => "Search settings…",
            Self::Themes => "Search themes…",
        }
    }
}

/// What lies over the results. The field then belongs to it, and what was typed comes back
/// afterwards.
enum Over {
    /// What can be done with a result; typing narrows the list.
    Actions { item: Rc<Item>, all: Vec<Action>, chosen: usize },
    Prompt(Prompt),
    Confirm { question: String, detail: String, sure: Sure },
}

/// A text the launcher asks for.
enum Prompt {
    /// The short name that brings a result up.
    ShortName(Rc<Item>),
    /// The name of a new snippet with this text.
    Snippet(String),
    /// What the snippet with this name unfolds from.
    Short(String),
    /// A new link's address, then its name.
    Address,
    LinkName(String),
    /// The name of a new window layout.
    Layout,
}

/// What happens after a yes.
#[derive(Clone)]
enum Sure {
    Run(Command),
    ForceQuit(isize),
}

pub struct Launcher {
    width: f32,
    field: Option<TextField>,
    /// The window a field is still to be made for.
    window: Option<HWND>,
    /// Where the search text goes (device px).
    field_rect: Rect,
    /// What is in the field.
    query: String,
    scope: Scope,
    /// Where it opened: Escape there closes it (Windows + . opens the emoji).
    home: Scope,
    over: Option<Over>,
    /// What was typed before [`Over`] took the field, and the result chosen then.
    saved: Option<(String, usize)>,

    apps: Vec<Rc<Item>>,
    /// Commands, settings, themes, links and snippets.
    own: Vec<Rc<Item>>,
    windows: Vec<Rc<Item>>,
    /// Each with its group.
    emoji: Vec<(&'static str, Rc<Item>)>,
    recent_files: Vec<Rc<Item>>,
    /// The file index's answer to what is typed.
    files: Option<Vec<Rc<Item>>>,
    /// Pictures and PDFs with the words inside.
    inside: Vec<Rc<Item>>,
    /// Whether files were searched for what is typed. Only then is a web search the first row
    /// when nothing matches, so a quick Enter after a file's name does not search the web.
    searched: bool,
    /// What the file index was doing when it answered last.
    index: Option<glaze_index::Progress>,
    /// When to ask it again: its answers grow while it still reads the drives.
    index_again: Option<Instant>,
    clips: Option<clipboard::History>,
    /// The clips to paste together or one after the other, in that order.
    marks: Vec<usize>,
    pins: Vec<Pinned>,
    pin_info: Vec<Option<glaze_bars::icons::Described>>,
    pinned: Vec<Rc<Item>>,
    config: LauncherConfig,
    history: History,
    history_path: Option<PathBuf>,
    /// Who answers questions, while the assistant is on.
    provider: Option<&'static str>,
    /// The question on screen, in place of the results.
    asked: Option<Asked>,

    answer: Option<Answer>,
    rates: Option<Rates>,
    rates_asked: bool,
    list: List,
    chosen: usize,
    scroll: Scroll,
    /// Icon files of the rows on screen and a few around them.
    icons: HashMap<String, Option<Arc<Image>>>,
    /// The files that were on screen as Windows shows them, once it did.
    files_seen: HashMap<PathBuf, Option<Arc<Image>>>,
    /// The emoji around those on screen that are drawn; `None` where nothing draws them ahead.
    faces: Option<HashMap<&'static str, Arc<Image>>>,
    /// A row of them is being drawn.
    drawing: bool,
    /// The chosen file or clip in the pane beside the list, by its result's id.
    details: Option<(String, Option<Details>)>,
    /// Feedback in the footer until the next key.
    notice: Option<String>,
    loading: bool,
    /// The window in front before the launcher: commands act on it, pasting goes there.
    before: isize,
    // Separate from the app lane: a cold AppsFolder build must not delay files.
    file_lane: Option<Lane<()>>,
    words_lane: Option<Lane<()>>,
    path_lane: Option<Lane<()>>,
    typed_path: Option<Item>,
    probing: bool,
    details_lane: Option<Lane<()>>,
    emoji_lane: Option<Lane<Option<glaze_ui::Ui>>>,
    rates_lane: Option<Lane<()>>,
    generation: Arc<AtomicU64>,
    looked: Arc<AtomicU64>,
}

impl Launcher {
    const WIDTH: f32 = 780.0;

    /// An empty launcher `width` design px wide, its field at `field_rect`.
    fn blank(width: f32, field_rect: Rect) -> Self {
        Self {
            width,
            field: None,
            window: None,
            field_rect,
            query: String::new(),
            scope: Scope::All,
            home: Scope::All,
            over: None,
            saved: None,
            apps: Vec::new(),
            own: Vec::new(),
            windows: Vec::new(),
            emoji: Vec::new(),
            recent_files: Vec::new(),
            files: None,
            inside: Vec::new(),
            searched: true,
            index: None,
            index_again: None,
            clips: None,
            marks: Vec::new(),
            pins: Vec::new(),
            pin_info: Vec::new(),
            pinned: Vec::new(),
            config: LauncherConfig { layout: LauncherLayout::Compact, files: false, web: glaze_bars::config::WebSearch::Off, ..Default::default() },
            history: History::default(),
            history_path: None,
            provider: None,
            asked: None,
            answer: None,
            rates: None,
            rates_asked: false,
            list: List::default(),
            chosen: 0,
            scroll: Scroll::default(),
            icons: HashMap::new(),
            files_seen: HashMap::new(),
            faces: None,
            drawing: false,
            details: None,
            notice: None,
            loading: false,
            before: 0,
            file_lane: None,
            words_lane: None,
            path_lane: None,
            typed_path: None,
            probing: false,
            details_lane: None,
            emoji_lane: None,
            rates_lane: None,
            generation: Arc::default(),
            looked: Arc::default(),
        }
    }

    pub fn new(cx: &mut Cx, window: HWND, available: f32) -> Self {
        let width = available.clamp(400.0, Self::WIDTH);
        let theme = cx.look.theme();
        let cache = files::local("apps.json").ok();
        let age = cache
            .as_ref()
            .and_then(|p| p.metadata().ok()?.modified().ok())
            .map(|at| SystemTime::now().duration_since(at).unwrap_or_default());
        let apps: Vec<App> = cache
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|json| index::parse_cache(&json))
            .unwrap_or_default();
        let loading = apps.is_empty();
        let without_icon = apps.iter().any(|a| a.icon.is_none()) && age.is_some_and(|age| age > Duration::from_secs(90));
        if loading || without_icon || age.is_none_or(|age| age > STALE) {
            cx.lanes.apps(|builder| Reply::Apps(builder.build()));
        }
        let history_path = files::local("launcher.json").ok();
        let bars = cx.bars.config();
        let config = bars.launcher.clone();
        let mut launcher = Self {
            window: Some(window),
            pins: config.pinned.clone().or_else(|| bars.dock.pinned.clone()).unwrap_or_default(),
            config,
            history: history_path.as_deref().map(History::load).unwrap_or_default(),
            history_path,
            provider: glaze_assist::ready(),
            loading,
            scroll: Scroll::new(&theme.motion),
            before: cx.bars.external_foreground(),
            ..Self::blank(width, view::field_rects(cx.scale, width).1)
        };
        launcher.take_apps(apps);
        launcher.gather();
        launcher.windows = open_windows(cx);
        launcher.list = launcher.listed();
        launcher
    }

    /// The search text's size at scale `s`, device px.
    pub fn field_text(s: f32) -> f32 {
        view::FIELD_TEXT * s
    }

    fn take_apps(&mut self, mut apps: Vec<App>) {
        crate::integrations::launcher_entries(&mut apps);
        item::include_tools(&mut apps);
        self.apps = item::apps(apps).into_iter().map(Rc::new).collect();
        self.pinned = self.resolved_pins();
    }

    /// Everything of ours that can be found, besides apps, windows and files.
    fn gather(&mut self) {
        let studio = crate::apps::studio().is_some();
        self.own = item::commands(Command::available)
            .into_iter()
            .chain(item::settings(studio))
            .chain(item::snippets(&self.config.snippets))
            .chain(item::links(&self.links()))
            .chain(item::layouts(&layouts::all()))
            .map(Rc::new)
            .collect();
    }

    fn links(&self) -> Vec<Link> {
        self.config.links.clone().unwrap_or_else(item::default_links)
    }

    fn resolved_pins(&self) -> Vec<Rc<Item>> {
        self.pins
            .iter()
            .enumerate()
            .map(|(i, pin)| Rc::new(item::pin(pin, &self.apps, self.pin_info.get(i).and_then(Option::as_ref))))
            .collect()
    }

    /// The dock's own icon worker resolves pins of shortcuts; whether that changed any.
    fn refresh_pins(&mut self, cx: &mut Cx) -> bool {
        let info: Vec<_> = self.pins.iter().map(|pin| cx.bars.describe_pin(&pin.path)).collect();
        if self.pin_info == info {
            return false;
        }
        self.pin_info = info;
        let pinned = self.resolved_pins();
        let changed = pinned != self.pinned;
        self.pinned = pinned;
        changed
    }

    // ---- What is listed --------------------------------------------------------------------

    /// The kind that is searched and for what: `:` looks for emoji among everything.
    fn asked_for(&self) -> (Scope, &str) {
        let query = match &self.saved {
            Some((query, _)) => query.trim(),
            None => self.query.trim(),
        };
        match query.strip_prefix(':') {
            Some(rest) if self.scope == Scope::All => (Scope::Emoji, rest.trim()),
            _ => (self.scope, query),
        }
    }

    /// `items` that fit `query`, best first.
    fn ranked<'a>(&self, items: impl IntoIterator<Item = &'a Rc<Item>>, query: &str) -> Vec<Rc<Item>> {
        let query = rank::fold(query);
        let meant = rank::other_layout(&query);
        let memory = Memory::new(&self.history, &query, index::epoch_ms());
        let mut found: Vec<_> = items
            .into_iter()
            .filter(|item| !self.history.hidden.contains(&item.id))
            .filter_map(|item| {
                let fit = rank::fit(&query, &item.key).or_else(|| rank::fit(meant.as_deref()?, &item.key));
                Some((memory.score(&item.id, fit)? + item.weight(), item))
            })
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        // Scattered letters only help while nothing fits well.
        if found.first().is_some_and(|best| best.0 >= rank::GOOD) {
            found.retain(|(score, _)| *score >= rank::GOOD / 2);
        }
        found.into_iter().map(|(_, item)| item.clone()).collect()
    }

    /// Whether `item` only looks like what was typed, and was never chosen for it.
    fn is_guess(&self, item: &Item, query: &str) -> bool {
        let query = rank::fold(query);
        let fit = rank::fit(&query, &item.key).or_else(|| rank::fit(&rank::other_layout(&query)?, &item.key));
        let score = Memory::new(&self.history, &query, index::epoch_ms()).score(&item.id, fit);
        fit < Some(rank::SURE) && score < Some(rank::GOOD)
    }

    /// The results that lead to `scope`'s kind of thing among our own.
    fn own(&self, of: impl Fn(&Run) -> bool) -> impl Iterator<Item = &Rc<Item>> {
        let window = self.before;
        self.own.iter().filter(move |item| of(&item.run) && !matches!(item.run, Run::Do(command) if !command.applies(window)))
    }

    fn listed(&self) -> List {
        let mut list = List::default();
        let (scope, query) = self.asked_for();
        let title = |empty: &'static str| if query.is_empty() { empty } else { "Results" };
        match scope {
            Scope::All if query.is_empty() => self.home(&mut list),
            Scope::All => self.everything(&mut list, query),
            Scope::Apps if query.is_empty() => {
                let mut apps: Vec<_> = self.apps.iter().filter(|a| !self.history.hidden.contains(&a.id)).cloned().collect();
                apps.sort_by_cached_key(|a| rank::fold(&a.name));
                let letter = |item: &Rc<Item>| match rank::fold(&item.name).chars().next() {
                    Some(c) if c.is_alphabetic() => c.to_uppercase().next().unwrap_or(c),
                    _ => '#',
                };
                for apps in apps.chunk_by(|a, b| letter(a) == letter(b)) {
                    list.add(&letter(&apps[0]).to_string(), Cells::Rows, apps.iter().cloned());
                }
            }
            Scope::Apps => list.add("Results", Cells::Rows, self.ranked(&self.apps, query)),
            Scope::Files if !self.config.files => {}
            Scope::Files => match &self.files {
                Some(files) if !query.is_empty() => {
                    list.add("Results", Cells::Rows, files.iter().cloned());
                    list.add("Words inside", Cells::Rows, self.inside(files).take(INSIDE[1]));
                }
                _ => list.add(title("Recent files"), Cells::Rows, self.ranked(&self.recent_files, query)),
            },
            Scope::Windows => {
                let layouts = self
                    .own(|run| matches!(run, Run::Layout(_)))
                    .chain(self.own(|run| matches!(run, Run::Do(Command::SaveLayout | Command::PutBack))));
                if query.is_empty() {
                    list.add("Open windows", Cells::Rows, self.windows.iter().cloned());
                    list.add("Layouts", Cells::Rows, layouts.cloned());
                } else {
                    list.add("Results", Cells::Rows, self.ranked(self.windows.iter().chain(layouts), query));
                }
            }
            Scope::Clipboard => {
                let query = rank::fold(query);
                let entries = self.clips.iter().flat_map(|clips| clips.entries.iter().enumerate());
                let found = entries.filter(|(_, e)| query.is_empty() || rank::fold(&e.text).contains(&query));
                list.add("Copied lately", Cells::Rows, found.map(|(i, e)| Rc::new(item::clip(i, e))));
            }
            Scope::Emoji if query.is_empty() => {
                let used = self.history.recent.iter().filter(|r| r.id.starts_with("emoji:"));
                let used = used.filter_map(|r| self.emoji.iter().find(|(_, e)| e.id == r.id)).take(view::EMOJI);
                list.add("Used lately", Cells::Emoji, used.map(|(_, e)| e.clone()));
                for group in self.emoji.chunk_by(|a, b| a.0 == b.0) {
                    list.add(group[0].0, Cells::Emoji, group.iter().map(|(_, e)| e.clone()));
                }
            }
            Scope::Emoji => list.add("Results", Cells::Emoji, self.ranked(self.emoji.iter().map(|(_, e)| e), query)),
            Scope::Commands => {
                let all = self.own(|run| matches!(run, Run::Do(_)));
                if query.is_empty() {
                    list.add("Commands", Cells::Rows, all.cloned());
                } else {
                    list.add("Results", Cells::Rows, self.ranked(all, query));
                }
            }
            Scope::Settings if query.is_empty() => {
                list.add("Glaze", Cells::Rows, self.own(|run| matches!(run, Run::Studio(_))).cloned());
                list.add("Windows", Cells::Rows, self.own(|run| matches!(run, Run::Page(_))).cloned());
            }
            Scope::Settings => list.add("Results", Cells::Rows, self.ranked(self.own(|run| matches!(run, Run::Studio(_) | Run::Page(_))), query)),
            Scope::Themes => {
                let all = self.own(|run| matches!(run, Run::Theme(_)));
                if query.is_empty() {
                    let (dark, light): (Vec<_>, Vec<_>) = all.cloned().partition(|item| item.detail == "Dark");
                    list.add("Dark", Cells::Themes, dark);
                    list.add("Light", Cells::Themes, light);
                } else {
                    list.add("Results", Cells::Themes, self.ranked(all, query));
                }
            }
        }
        list
    }

    /// Before anything is typed: the pins, what is used most, and the last files.
    fn home(&self, list: &mut List) {
        let compact = self.config.layout.native() == LauncherLayout::Compact;
        if !compact {
            list.add("Pinned", Cells::Tiles, self.pinned.iter().cloned());
        }
        let shown = |id: &str| !compact && self.pinned.iter().any(|p| p.id == id);
        let find = |id: &str| self.apps.iter().chain(&self.own).find(|item| item.id == id);
        let memory = Memory::new(&self.history, "", index::epoch_ms());
        let mut used: Vec<_> = self
            .history
            .recent
            .iter()
            .filter(|r| !shown(&r.id) && !self.history.hidden.contains(&r.id))
            .filter_map(|r| Some((memory.score(&r.id, None)?, find(&r.id)?)))
            .collect();
        used.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        // A new launcher shows what it can do.
        const FIRST: [&str; 5] = ["do:clipboard", "do:windows", "do:themes", "do:screenshot", "do:emoji"];
        let first = FIRST.iter().filter_map(|id| find(id)).filter(|item| !used.iter().any(|u| u.1.id == item.id));
        let suggested: Vec<_> = used.iter().map(|u| u.1).chain(first).take(SUGGESTIONS).cloned().collect();
        list.add("Suggestions", Cells::Rows, suggested);
        list.add("Recent files", Cells::Rows, self.recent_files.iter().take(4).cloned());
    }

    /// Everything that fits `query`: an answer, results of every kind, files, and where else to
    /// look.
    fn everything(&self, list: &mut List, query: &str) {
        if let Some(answer) = &self.answer {
            let (value, others) = item::answers(answer);
            list.add("Answer", Cells::Answer, [Rc::new(value)]);
            list.add("Also written as", Cells::Rows, others.into_iter().map(Rc::new));
        }
        let links = self.links();
        let ask = ask::offered(self.provider, query).filter(|_| self.answer.is_none()).map(item::ask);
        let now = Stamp::now();
        // What it asks to keep goes first only when it can't be a search too.
        let (planned, maybe) = match plan::read(query, now).filter(|_| self.answer.is_none()) {
            Some((plan, true)) => (Some(item::plan(plan, now.date)), None),
            Some((plan, false)) => (None, Some(item::plan(plan, now.date))),
            None => (None, None),
        };
        let direct = self
            .typed_path
            .clone()
            .or(planned)
            .or_else(|| item::typed(query, &links))
            .or_else(|| command::with_number(query).map(|(command, name)| item::level(command, name)));
        let everywhere = self.apps.iter().chain(self.own(|_| true)).chain(&self.windows);
        let mut found = self.ranked(everywhere, query);
        found.truncate(RESULTS);
        // A file with that name is what was meant, not an app whose name is a typo away.
        let guessed = found.first().is_some_and(|best| self.is_guess(best, query))
            && self.files.iter().flatten().any(|file| !self.is_guess(file, query));
        let similar = if guessed { std::mem::take(&mut found) } else { Vec::new() };
        list.add("Results", Cells::Rows, ask.into_iter().chain(direct).map(Rc::new).chain(found).chain(maybe.map(Rc::new)));
        match &self.files {
            Some(files) => {
                let files = &files[..files.len().min(FILES)];
                list.add("Files", Cells::Rows, files.iter().cloned());
                list.add("Words inside", Cells::Rows, self.inside(files).take(INSIDE[0]));
            }
            None => list.add("Files", Cells::Rows, self.ranked(&self.recent_files, query).into_iter().take(FILES)),
        }
        list.add("Similar names", Cells::Rows, similar);
        if self.searched && !self.probing {
            list.add("Look elsewhere", Cells::Rows, item::elsewhere(self.config.web, query, &links).into_iter().map(Rc::new));
        }
    }

    /// Files with the words inside that are not listed by their names already.
    fn inside(&self, listed: &[Rc<Item>]) -> impl Iterator<Item = Rc<Item>> {
        self.inside.iter().filter(|item| !listed.iter().any(|file| file.id == item.id)).cloned()
    }

    /// Lists again after new data, with the chosen result still chosen, or the first one still first.
    fn relist(&mut self, cx: &mut Cx) {
        let id = self.list.items.get(self.chosen).map(|item| item.id.clone());
        self.list = self.listed();
        if self.chosen == 0 {
            return self.load_icons(cx);
        }
        // A web search is chosen only while there is nothing better.
        let again = id.and_then(|id| self.list.items.iter().position(|item| item.id == id && item.group() != Group::Elsewhere));
        match again {
            Some(at) if at == self.chosen => {}
            Some(at) => {
                self.chosen = at;
                self.reveal(cx.scale);
            }
            None => {
                self.chosen = 0;
                self.scroll.reset();
            }
        }
        self.load_icons(cx);
    }

    /// Lists for a new query or kind, from the top.
    fn update(&mut self, cx: &mut Cx) -> Effect {
        self.notice = None;
        self.asked = None;
        if self.scope == Scope::Emoji || self.query.starts_with(':') {
            self.fill_emoji();
        }
        self.follow_rates(cx);
        self.answer = (self.scope == Scope::All).then(|| answer::evaluate(&self.query, self.rates.as_ref())).flatten();
        self.search_files(cx);
        self.list = self.listed();
        self.chosen = 0;
        self.scroll.reset();
        self.load_icons(cx);
        Effect::Redraw
    }

    fn fill_emoji(&mut self) {
        if self.emoji.is_empty() {
            self.emoji = emoji::all().map(|(group, item)| (group, Rc::new(item))).collect();
        }
    }

    /// Today's exchange rates, asked for once an amount of money is typed.
    fn follow_rates(&mut self, cx: &mut Cx) {
        if self.rates_asked || !self.config.currency || self.scope != Scope::All || currency::asked(&self.query).is_none() {
            return;
        }
        self.rates_asked = true;
        let Ok(path) = files::local("rates.json") else { return };
        let kept = Rates::kept(&path);
        let fresh = kept.as_ref().is_some_and(|(_, fresh)| *fresh);
        self.rates = kept.map(|(rates, _)| rates);
        if !fresh {
            super::Lanes::run(&mut self.rates_lane, "launcher-rates", || (), &cx.lanes.replies, &cx.lanes.waker, move |_| {
                Reply::Rates(Rates::fetch(&path).inspect_err(|e| log::info!("exchange rates: {e}")).ok())
            });
        }
    }

    fn search_files(&mut self, cx: &mut Cx) {
        let generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        self.files = None;
        self.files_seen.retain(|_, picture| picture.is_some());
        self.inside.clear();
        self.searched = true;
        self.index_again = None;
        self.typed_path = None;
        self.probing = false;
        let (scope, query) = self.asked_for();
        if scope == Scope::All && let Some(path) = item::path(query) {
            let (query, latest) = (query.to_owned(), self.generation.clone());
            self.probing = true;
            super::Lanes::run(&mut self.path_lane, "launcher-path", || (), &cx.lanes.replies, &cx.lanes.waker, move |_| {
                if latest.load(Ordering::Relaxed) != generation { return Reply::Done; }
                let directory = std::fs::metadata(&path).ok().map(|m| m.is_dir());
                Reply::TypedPath { query, generation, path, directory }
            });
        }
        self.searched = !self.ask_index(generation, cx);
        let query = self.asked_for().1.to_owned();
        // Fewer letters begin a word in every file.
        if !self.searched && query.chars().filter(|c| c.is_alphanumeric()).count() >= 3 {
            let latest = self.generation.clone();
            super::Lanes::run(&mut self.words_lane, "launcher-words", || (), &cx.lanes.replies, &cx.lanes.waker, move |_| {
                if latest.load(Ordering::Relaxed) != generation {
                    return Reply::Done;
                }
                let met = glaze_index::words::find(&query, INSIDE[1]);
                Reply::WordsMet(query, met)
            });
        }
    }

    /// Asks the index for files with what is typed; whether there was anything to ask.
    fn ask_index(&mut self, generation: u64, cx: &mut Cx) -> bool {
        let (scope, query) = self.asked_for();
        if !self.config.files || query.is_empty() || !matches!(scope, Scope::All | Scope::Files) {
            return false;
        }
        // One letter is in half the drive's names. Beside programs, only the latest files count then.
        if scope == Scope::All && query.len() == 1 {
            return false;
        }
        let (query, latest) = (query.to_owned(), self.generation.clone());
        super::Lanes::run(&mut self.file_lane, "launcher-files", || (), &cx.lanes.replies, &cx.lanes.waker, move |_| {
            if latest.load(Ordering::Relaxed) != generation {
                return Reply::Done;
            }
            let request = glaze_index::Request::Search { query: query.clone(), limit: 50 };
            let answer = glaze_index::pipe::request(&request, 250).ok();
            let progress = answer.as_ref().and_then(|r| r.progress.clone());
            let hits = answer.filter(|r| r.error.is_none()).map(|r| r.hits);
            Reply::IndexedFiles { query, hits, progress }
        });
        true
    }

    /// Decodes the icons of the rows on screen and a few around them, and keeps no others.
    fn load_icons(&mut self, cx: &mut Cx) {
        let range = self.list.on_screen(view::list_width(self.width, self.pane()) * cx.scale, cx.scale, self.scroll.offset(Instant::now()));
        let paths: Vec<_> = self.list.items[range].iter().filter_map(|item| item.picture()).map(str::to_owned).collect();
        self.icons = paths.into_iter().map(|path| (path.clone(), cx.image(Some(&path)))).collect();
        self.picture_files(cx);
        self.draw_emoji(cx);
    }

    /// Asks how Windows shows the files on screen.
    fn picture_files(&mut self, cx: &mut Cx) {
        if self.files_seen.len() > 256 {
            self.files_seen.clear();
        }
        let range = self.list.on_screen(view::list_width(self.width, self.pane()) * cx.scale, cx.scale, self.scroll.offset(Instant::now()));
        let side = (view::ART * cx.scale).round() as u32;
        let generation = self.generation.load(Ordering::Relaxed);
        for item in &self.list.items[range] {
            let Some(path) = item.unseen().map(PathBuf::from) else { continue };
            if self.files_seen.contains_key(&path) {
                continue;
            }
            self.files_seen.insert(path.clone(), None);
            let latest = self.generation.clone();
            cx.lanes.pictures(move || {
                // Something else was typed: those are asked for again if they are still there.
                let wanted = latest.load(Ordering::Relaxed) == generation;
                let picture = wanted.then(|| preview(&path.to_string_lossy(), side, side)).flatten();
                Reply::FilePicture(path, picture)
            });
        }
    }

    /// Has the emoji on screen and around it drawn, a row at a time.
    fn draw_emoji(&mut self, cx: &mut Cx) {
        let range = self.list.on_screen(view::list_width(self.width, self.pane()) * cx.scale, cx.scale, self.scroll.offset(Instant::now()));
        let grid = |i: &usize| self.list.in_grid(*i);
        let wanted: Vec<_> = range.filter(grid).filter_map(|i| match self.list.items[i].run { Run::Emoji(emoji) => Some(emoji), _ => None }).collect();
        let size = view::EMOJI_SIZE * cx.scale;
        let (ready, next) = cx.lanes.emoji.look(&wanted, size);
        self.faces = Some(ready);
        if self.drawing {
            return;
        }
        if next.is_empty() {
            // Its fonts take 20 MB.
            self.emoji_lane = None;
            return;
        }
        self.drawing = true;
        super::Lanes::run(&mut self.emoji_lane, "launcher-emoji", || glaze_ui::Ui::isolated().ok(), &cx.lanes.replies, &cx.lanes.waker, move |ui| {
            let mut draw = |emoji| ui.as_mut().and_then(|ui| emoji::draw(ui, emoji, size));
            Reply::Emoji(size, next.into_iter().map(|emoji| (emoji, draw(emoji))).collect())
        });
    }

    /// Whether the chosen result is shown beside the list.
    fn pane(&self) -> bool {
        self.width >= 640.0 && !self.list.items.is_empty() && matches!(self.scope, Scope::Files | Scope::Clipboard)
    }

    /// Reads the chosen file or clip for the pane, off this thread.
    fn follow_details(&mut self, cx: &mut Cx) -> bool {
        let wanted = self.list.items.get(self.chosen).filter(|_| self.pane());
        let Some(item) = wanted else { return self.details.take().is_some() };
        if self.details.as_ref().is_some_and(|(id, _)| *id == item.id) {
            return false;
        }
        let id = item.id.clone();
        let source = match &item.run {
            Run::File { path, directory } => details::Source::File { path: path.clone(), directory: *directory },
            Run::Clip(at) => match self.clips.as_ref().and_then(|c| c.entries.get(*at)) {
                Some(entry) => details::Source::Clip(entry.clone()),
                None => return false,
            },
            _ => return false,
        };
        // The last one stays until the next is read, so moving along the list does not flicker.
        let shown = self.details.take().and_then(|(_, details)| details);
        self.details = Some((id.clone(), shown));
        let looked = self.looked.fetch_add(1, Ordering::Relaxed) + 1;
        let (latest, side) = (self.looked.clone(), (view::PICTURE * cx.scale) as u32);
        super::Lanes::run(&mut self.details_lane, "launcher-details", details::start, &cx.lanes.replies, &cx.lanes.waker, move |()| {
            if latest.load(Ordering::Relaxed) != looked {
                return Reply::Done;
            }
            Reply::Details(id, details::read(source, side))
        });
        false
    }

    // ---- The field -------------------------------------------------------------------------

    /// Puts `text` in the field, the caret after it.
    fn write(&mut self, text: &str) {
        text.clone_into(&mut self.query);
        if let Some(field) = &self.field {
            let _ = field.set_text(text);
            let end = text.encode_utf16().count() as u32;
            field.select_range(end..end);
        }
    }

    fn go(&mut self, scope: Scope, cx: &mut Cx) -> Effect {
        self.over = None;
        self.saved = None;
        self.marks.clear();
        self.scope = scope;
        match scope {
            Scope::Clipboard => cx.lanes.clipboard(|lane| Reply::Clipboard(lane.read())),
            Scope::Windows => self.windows = open_windows(cx),
            _ => {}
        }
        self.update(cx)
    }

    /// The kind `delta` tabs along.
    fn next_tab(&self, delta: isize) -> Scope {
        let tabs: Vec<_> = self.tabs().collect();
        let at = tabs.iter().position(|t| *t == self.scope).unwrap_or(0);
        tabs[(at as isize + delta).rem_euclid(tabs.len() as isize) as usize]
    }

    fn tabs(&self) -> impl Iterator<Item = Scope> + use<> {
        let files = self.config.files;
        Scope::TABS.into_iter().filter(move |tab| files || *tab != Scope::Files)
    }

    /// Lays `over` over the results and lends it the field.
    fn cover(&mut self, over: Over) -> Effect {
        if self.saved.is_none() {
            self.saved = Some((self.query.clone(), self.chosen));
        }
        self.over = Some(over);
        self.write("");
        Effect::Redraw
    }

    fn uncover(&mut self) -> Effect {
        self.over = None;
        if let Some((query, chosen)) = self.saved.take() {
            self.write(&query);
            self.chosen = chosen;
        }
        Effect::Redraw
    }

    // ---- Moving and opening ----------------------------------------------------------------

    fn step(&mut self, step: Step, cx: &mut Cx) -> Effect {
        let width = view::list_width(self.width, self.pane()) * cx.scale;
        self.chosen = self.list.step(self.chosen, step, width, cx.scale);
        self.notice = None;
        self.reveal(cx.scale);
        self.load_icons(cx);
        Effect::Redraw
    }

    fn reveal(&mut self, s: f32) {
        let width = view::list_width(self.width, self.pane()) * s;
        if let Some((top, bottom)) = self.list.reach(self.chosen, width, s) {
            self.scroll.reveal(top, bottom, Instant::now());
        }
    }

    fn open(&mut self, item: &Rc<Item>, cx: &mut Cx) -> Effect {
        let effect = self.run(item, cx);
        if effect != Effect::None && item.remembered() {
            let now = index::epoch_ms();
            let path = item.app().map_or("", |(path, _)| path);
            self.history.record(&item.id, path, now);
            let (scope, query) = self.asked_for();
            if scope == Scope::All && !query.is_empty() {
                self.history.learn(&rank::fold(query), &item.id, now);
            }
            self.save_history();
        }
        effect
    }

    fn save_history(&self) {
        if let Some(path) = &self.history_path {
            self.history.save(path);
        }
    }

    fn run(&mut self, item: &Item, cx: &mut Cx) -> Effect {
        match &item.run {
            Run::App { path, .. } => actions::open(path, &item.name),
            Run::Clock(command) => {
                if !item::launch("clock", &[command]) {
                    return Effect::None;
                }
            }
            Run::Plan(plan) => return self.keep(plan, cx),
            Run::Tool(key) => {
                if !item::launch(key, &[]) {
                    return Effect::None;
                }
            }
            Run::Page(address) | Run::Address(address) => system::open(address.clone()),
            Run::Studio(id) => crate::apps::open_studio_setting(id),
            Run::File { path, .. } => actions::open(path, ""),
            Run::Ask => {
                let Some(provider) = self.provider else { return Effect::None };
                self.asked = Some(Asked::send(provider, &self.query, cx));
                self.scroll.reset();
                return Effect::Redraw;
            }
            Run::Do(command) => return self.carry_out(*command, false, cx),
            Run::Window(window) => {
                system::activate(system::hwnd(*window));
            }
            Run::Layout(name) => {
                let name = name.clone();
                windows_work(move || {
                    let came = layouts::restore(&name, true)?;
                    log::info!("a window layout: {} moved, {} started, {} left out", came.moved, came.started, came.left_out.len());
                    Ok(())
                });
            }
            Run::Snippet(text) => {
                let (text, back) = actions::filled(text);
                return self.paste_at(&text, back);
            }
            Run::Theme(id) => {
                item::launch("ctl", &["theme_use", id, "--as", "The launcher"]);
                self.notice = Some(format!("Using {}", item.name));
                return Effect::Redraw;
            }
            Run::Terminal(line) => actions::terminal(line),
            Run::Clip(at) => {
                let (at, to) = (*at, self.config.paste.then_some(self.before));
                cx.lanes.clipboard(move |lane| match lane.paste(at) {
                    Ok(()) => {
                        to.into_iter().for_each(|to| actions::press_paste(to, 0));
                        Reply::Done
                    }
                    Err(e) => Reply::Failed(e),
                });
            }
            Run::Emoji(emoji) => return self.paste(emoji),
            Run::Copy(text) => return self.copy(&text.clone(), true),
        }
        Effect::Close
    }

    /// Keeps what a sentence asked for, says so, and is ready for the next one.
    fn keep(&mut self, plan: &Plan, cx: &mut Cx) -> Effect {
        match plan::keep(plan, cx) {
            Ok(None) => return Effect::Close,
            Ok(said) => {
                self.write("");
                self.update(cx);
                self.notice = said;
            }
            Err(why) => self.notice = Some(why),
        }
        Effect::Redraw
    }

    /// Opens with what `command` shows or asks.
    pub fn start_with(&mut self, command: Command, cx: &mut Cx) {
        self.carry_out(command, false, cx);
        self.home = self.scope;
    }

    fn carry_out(&mut self, command: Command, sure: bool, cx: &mut Cx) -> Effect {
        match command.run(self.before, sure, cx) {
            Done::Close => Effect::Close,
            Done::Open(kind) => Effect::Switch(kind),
            Done::Say(text) => {
                self.notice = Some(text);
                Effect::Redraw
            }
            Done::Show(scope) => {
                self.write("");
                self.go(scope, cx)
            }
            Done::Confirm(question, detail) => {
                self.cover(Over::Confirm { question: question.into(), detail: detail.into(), sure: Sure::Run(command) })
            }
            Done::Mine => match command {
                Command::NewSnippet => match actions::copied() {
                    Some(text) => self.cover(Over::Prompt(Prompt::Snippet(text))),
                    None => {
                        self.notice = Some("Copy the text first".into());
                        Effect::Redraw
                    }
                },
                Command::NewLink => self.cover(Over::Prompt(Prompt::Address)),
                Command::SaveLayout => self.cover(Over::Prompt(Prompt::Layout)),
                Command::ShowHidden => {
                    let count = std::mem::take(&mut self.history.hidden).len();
                    self.save_history();
                    self.relist(cx);
                    self.notice = Some(match count {
                        0 => "Nothing is hidden".into(),
                        1 => "1 result is back".into(),
                        n => format!("{n} results are back"),
                    });
                    Effect::Redraw
                }
                _ => {
                    self.history = History { aliases: std::mem::take(&mut self.history.aliases), hidden: std::mem::take(&mut self.history.hidden), ..Default::default() };
                    self.save_history();
                    self.relist(cx);
                    self.notice = Some("The launcher starts learning again".into());
                    Effect::Redraw
                }
            },
        }
    }

    /// Copies `text` and, unless that is off, pastes it into the window that was in front.
    fn paste(&mut self, text: &str) -> Effect {
        self.paste_at(text, 0)
    }

    /// Pastes `text` and moves the cursor `back` characters before its end.
    fn paste_at(&mut self, text: &str, back: usize) -> Effect {
        if !actions::copy(text) {
            self.notice = Some("The clipboard is busy".into());
            return Effect::Redraw;
        }
        if self.config.paste {
            let to = self.before;
            let _ = std::thread::Builder::new().name("launcher-paste".into()).spawn(move || actions::press_paste(to, back));
        }
        Effect::Close
    }

    /// Chooses the clip at `at` as the next to paste, or takes that back.
    fn mark(&mut self, at: usize) -> Effect {
        match self.marks.iter().position(|mark| *mark == at) {
            Some(place) => drop(self.marks.remove(place)),
            None => self.marks.push(at),
        }
        self.notice = None;
        Effect::Redraw
    }

    /// Whether everything chosen is text, which can go together.
    fn joins(&self) -> bool {
        let entries = self.clips.as_ref().map_or(&[][..], |clips| &clips.entries);
        self.marks.iter().all(|at| entries.get(*at).is_some_and(|e| matches!(e.kind, clipboard::Kind::Text | clipboard::Kind::Link)))
    }

    /// Pastes what was chosen: together, a line each, or `apart`, the next with each Ctrl+V.
    fn paste_marked(&mut self, apart: bool, cx: &mut Cx) -> Effect {
        let apart = apart || !self.joins();
        let marks = std::mem::take(&mut self.marks);
        let to = self.config.paste.then_some(self.before);
        if apart && marks.len() > 1 {
            paste::start(marks, to, cx.lanes.waker.clone());
        } else {
            Self::paste_clips(marks, to, cx);
        }
        Effect::Close
    }

    /// The whole texts of `clips` as one, without their look.
    fn paste_clips(clips: Vec<usize>, to: Option<isize>, cx: &mut Cx) {
        cx.lanes.clipboard(move |lane| match lane.texts(&clips) {
            Ok(texts) if actions::copy(&texts.join("\r\n")) => {
                to.into_iter().for_each(|to| actions::press_paste(to, 0));
                Reply::Done
            }
            Ok(_) => Reply::Failed("The clipboard is busy".into()),
            Err(why) => Reply::Failed(why),
        });
    }

    fn copy(&mut self, text: &str, close: bool) -> Effect {
        let copied = actions::copy(text);
        if copied && close {
            return Effect::Close;
        }
        self.notice = Some(if copied { format!("Copied {}", item::one_line(text)) } else { "The clipboard is busy".into() });
        Effect::Redraw
    }

    /// Lists what can be done with the chosen result.
    fn show_actions(&mut self, at: usize) -> Effect {
        let Some(item) = self.list.items.get(at).cloned().filter(|_| self.asked.is_none()) else { return Effect::None };
        let all = self.actions(&item);
        if all.is_empty() {
            return Effect::None;
        }
        self.chosen = at;
        self.cover(Over::Actions { item, all, chosen: 0 })
    }

    /// The actions that fit what is typed over them.
    fn shown_actions(&self) -> Vec<&Action> {
        let Some(Over::Actions { all, .. }) = &self.over else { return Vec::new() };
        let query = rank::fold(self.query.trim());
        all.iter().filter(|a| query.is_empty() || rank::fit(&query, &rank::Key::new(&a.name, &[])).is_some_and(|fit| fit >= 400)).collect()
    }

    fn act(&mut self, at: usize, cx: &mut Cx) -> Effect {
        let Some(act) = self.shown_actions().get(at).map(|a| a.act.clone()) else { return Effect::None };
        let Some(Over::Actions { item, .. }) = &self.over else { return Effect::None };
        let item = item.clone();
        self.uncover();
        self.carry(act, &item, cx)
    }

    fn accept(&mut self, cx: &mut Cx) -> Effect {
        let text = self.query.trim().to_owned();
        match self.over.take() {
            Some(Over::Actions { item, all, chosen }) => {
                self.over = Some(Over::Actions { item, all, chosen });
                self.act(chosen, cx)
            }
            Some(Over::Confirm { sure, .. }) => {
                self.uncover();
                match sure {
                    Sure::Run(command) => self.carry_out(command, true, cx),
                    Sure::ForceQuit(window) => {
                        actions::force_quit(window);
                        self.windows.retain(|w| w.run != Run::Window(window));
                        self.relist(cx);
                        Effect::Redraw
                    }
                }
            }
            Some(Over::Prompt(prompt)) => self.prompted(prompt, text, cx),
            None if !self.marks.is_empty() => {
                // SAFETY: a read-only keyboard query on the input thread.
                let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
                self.paste_marked(shift, cx)
            }
            None => match (&self.asked, self.list.items.get(self.chosen).cloned()) {
                (Some(asked), _) => match asked.text().map(str::to_owned) {
                    Some(text) => self.copy(&text, true),
                    None => Effect::None,
                },
                (None, Some(item)) => self.open(&item, cx),
                (None, None) => Effect::None,
            },
        }
    }

    /// Keeps the windows as they are now, on a worker: it asks for the name of each app.
    fn save_layout(&mut self, name: String, cx: &mut Cx) -> Effect {
        self.uncover();
        cx.lanes.quick(move |_| Reply::Layout(layouts::save(&name).map_err(|e| e.to_string())));
        self.notice = Some("Saving…".into());
        Effect::Redraw
    }

    fn prompted(&mut self, prompt: Prompt, text: String, cx: &mut Cx) -> Effect {
        let notice = match prompt {
            Prompt::ShortName(item) => {
                self.history.name(&item.id, &rank::fold(&text));
                self.save_history();
                if text.is_empty() { format!("{} has no short name now", item.name) } else { format!("“{text}” now finds {}", item.name) }
            }
            Prompt::Short(name) => {
                let short: String = text.split_whitespace().collect();
                let taken = self.config.snippets.iter().find(|s| s.name != name && s.short.eq_ignore_ascii_case(&short) && !short.is_empty());
                if let Some(other) = taken {
                    let notice = format!("“{short}” is {}’s already", other.name);
                    self.over = Some(Over::Prompt(Prompt::Short(name)));
                    self.notice = Some(notice);
                    return Effect::Redraw;
                }
                if let Some(snippet) = self.config.snippets.iter_mut().find(|s| s.name == name) {
                    snippet.short = short.chars().take(glaze_bars::flyouts::unfold::LONGEST).collect();
                }
                actions::save("snippets", &self.config.snippets);
                if short.is_empty() { format!("{name} no longer unfolds") } else { format!("{short} now turns into {name}") }
            }
            // An empty one keeps asking.
            prompt if text.is_empty() => {
                self.over = Some(Over::Prompt(prompt));
                return Effect::None;
            }
            Prompt::Address => {
                let address = if text.contains("://") { text } else { format!("https://{text}") };
                return self.cover(Over::Prompt(Prompt::LinkName(address)));
            }
            Prompt::LinkName(address) => {
                let keyword = rank::fold(text.split_whitespace().next().unwrap_or_default());
                let mut links = self.links();
                links.retain(|l| !l.name.eq_ignore_ascii_case(&text));
                links.push(Link { keyword, name: text.clone(), address });
                self.config.links = Some(links);
                actions::save("links", &self.config.links);
                format!("Added {text}")
            }
            Prompt::Layout => return self.save_layout(text, cx),
            Prompt::Snippet(body) => {
                let before = self.config.snippets.iter().position(|s| s.name.eq_ignore_ascii_case(&text));
                let short = before.map(|at| self.config.snippets.remove(at).short).unwrap_or_default();
                self.config.snippets.push(glaze_bars::config::Snippet { name: text.clone(), text: body, short });
                actions::save("snippets", &self.config.snippets);
                format!("Added {text}")
            }
        };
        self.gather();
        self.uncover();
        self.relist(cx);
        self.notice = Some(notice);
        Effect::Redraw
    }
}

fn open_windows(cx: &mut Cx) -> Vec<Rc<Item>> {
    cx.bars.open_windows().iter().map(|w| Rc::new(item::window(w))).collect()
}

impl Panel for Launcher {
    fn width(&self) -> f32 {
        self.width
    }

    fn search_palette(&self) -> bool {
        true
    }

    fn view(&self, kit: &mut super::kit::Kit) {
        self.draw(kit);
    }

    fn point_at(&mut self, id: HitId) {
        match (&mut self.over, id) {
            (Some(Over::Actions { chosen, .. }), ACTION..LIST) => *chosen = (id - ACTION) as usize,
            (None, LIST..) => self.chosen = (id - LIST) as usize,
            _ => {}
        }
    }

    fn activate(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        match id {
            LEAVE => return self.uncover(),
            SURE => return self.accept(cx),
            ACTION..LIST => return self.act((id - ACTION) as usize, cx),
            HOLD => return Effect::None,
            // A click beside what lies over the results only closes it.
            _ if self.over.is_some() => return self.uncover(),
            _ => {}
        }
        match id {
            CLEAR => {
                self.write("");
                self.update(cx)
            }
            ask::BACK => {
                self.asked = None;
                Effect::Redraw
            }
            PRIMARY => self.accept(cx),
            ACTIONS => self.show_actions(self.chosen),
            SETTINGS => {
                if self.scope == Scope::Clipboard || !item::launch("settings", &[]) {
                    system::open(if self.scope == Scope::Clipboard { "ms-settings:clipboard" } else { "ms-settings:" }.into());
                }
                Effect::Close
            }
            POWER => Effect::Switch(super::Kind::Power),
            TAB..ACTION => match self.tabs().nth((id - TAB) as usize) {
                Some(scope) => self.go(scope, cx),
                None => Effect::None,
            },
            APART => self.paste_marked(true, cx),
            LIST.. => match self.list.items.get((id - LIST) as usize).cloned() {
                Some(item) => {
                    self.chosen = (id - LIST) as usize;
                    // Ctrl and a click choose one more; so does a click once something is chosen.
                    // SAFETY: a read-only keyboard query on the input thread.
                    let more = !self.marks.is_empty() || unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
                    if let (true, Run::Clip(at)) = (more, &item.run) {
                        return self.mark(*at);
                    }
                    self.open(&item, cx)
                }
                None => Effect::None,
            },
            _ => Effect::None,
        }
    }

    fn context(&mut self, id: HitId, _: &mut Cx) -> Effect {
        match id {
            LIST.. if self.over.is_none() => self.show_actions((id - LIST) as usize),
            _ => Effect::None,
        }
    }

    fn scrolls(&mut self) -> Option<&mut Scroll> {
        Some(&mut self.scroll)
    }

    fn wheel(&mut self, _: Option<HitId>, delta: i16, cx: &mut Cx) -> Effect {
        if self.over.is_some() || !self.scroll.wheel(delta, cx.scale, Instant::now()) {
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
        if self.index_again.is_some_and(|at| at <= now) {
            self.index_again = None;
            self.ask_index(self.generation.load(Ordering::Relaxed), cx);
        }
        (scrolled, next.into_iter().chain(self.index_again).min())
    }

    fn chord(&mut self, key: u16, ctrl: bool, shift: bool, cx: &mut Cx) -> Option<Effect> {
        let clip = match (&self.over, self.list.items.get(self.chosen).map(|item| &item.run)) {
            (None, Some(Run::Clip(at))) => Some(*at),
            _ => None,
        };
        if let Some(at) = clip {
            match key {
                // A search never begins with a space.
                k if k == VK_SPACE.0 && (ctrl || self.query.trim().is_empty()) => return Some(self.mark(at)),
                k if k == VK_V.0 && ctrl && shift => return self.paste_bare(at, cx),
                _ => {}
            }
        }
        if !ctrl {
            // Backspace with nothing left to delete goes back too.
            let back = key == VK_BACK.0 && self.query.is_empty() && (self.over.is_some() || self.scope != Scope::All);
            return back.then(|| if self.over.is_some() { self.uncover() } else { self.go(Scope::All, cx) });
        }
        match key {
            k if k == VK_K.0 && !shift => Some(if self.over.is_some() { self.uncover() } else { self.show_actions(self.chosen) }),
            k if k == VK_TAB.0 && self.over.is_none() => {
                let scope = self.next_tab(if shift { -1 } else { 1 });
                Some(self.go(scope, cx))
            }
            // 1 to 9.
            0x31..=0x39 if !shift && self.over.is_none() => {
                let scope = self.tabs().nth(usize::from(key - 0x31))?;
                Some(self.go(scope, cx))
            }
            // Ctrl+Shift+C: the path, address or text.
            0x43 if shift && self.over.is_none() => {
                let text = self.list.items.get(self.chosen)?.text()?;
                Some(self.copy(&text, false))
            }
            _ => None,
        }
    }

    /// Ctrl+Enter.
    fn action_target(&self) -> Option<HitId> {
        (self.over.is_none() && self.asked.is_none() && self.chosen < self.list.items.len()).then_some(LIST + self.chosen as HitId)
    }

    fn key(&mut self, key: u16, cx: &mut Cx) -> Option<Effect> {
        let now = Instant::now();
        if self.over.is_some() {
            let count = self.shown_actions().len();
            let step = match key {
                k if k == VK_ESCAPE.0 => return Some(self.uncover()),
                k if k == VK_DOWN.0 => 1,
                k if k == VK_UP.0 => count.saturating_sub(1),
                _ => return None,
            };
            if let Some(Over::Actions { chosen, .. }) = &mut self.over {
                *chosen = (*chosen + step) % count.max(1);
            }
            return Some(Effect::Redraw);
        }
        if self.asked.is_some() {
            let line = view::ROW * cx.scale;
            match key {
                k if k == VK_ESCAPE.0 => return Some(self.activate(ask::BACK, cx)),
                k if k == VK_DOWN.0 => self.scroll.scroll_by(line, true, now),
                k if k == VK_UP.0 => self.scroll.scroll_by(-line, true, now),
                k if k == VK_NEXT.0 => self.scroll.page(true, now),
                k if k == VK_PRIOR.0 => self.scroll.page(false, now),
                _ => return None,
            };
            return Some(Effect::Redraw);
        }
        let grid = self.list.in_grid(self.chosen) && self.query.is_empty();
        match key {
            k if k == VK_ESCAPE.0 && !self.marks.is_empty() => {
                self.marks.clear();
                Some(Effect::Redraw)
            }
            k if k == VK_ESCAPE.0 && !self.query.is_empty() => Some(self.activate(CLEAR, cx)),
            k if k == VK_ESCAPE.0 && self.scope != Scope::All && self.scope != self.home => Some(self.go(Scope::All, cx)),
            k if k == VK_RIGHT.0 && grid => Some(self.step(Step::Right, cx)),
            k if k == VK_LEFT.0 && grid => Some(self.step(Step::Left, cx)),
            k if k == VK_DOWN.0 => Some(self.step(Step::Down, cx)),
            k if k == VK_UP.0 => Some(self.step(Step::Up, cx)),
            k if k == VK_NEXT.0 => Some(self.step(Step::PageDown, cx)),
            k if k == VK_PRIOR.0 => Some(self.step(Step::PageUp, cx)),
            _ => None,
        }
    }

    fn reply(&mut self, reply: &Reply, cx: &mut Cx) -> bool {
        match reply {
            Reply::Answer { question, answer } => return self.asked.as_mut().is_some_and(|asked| asked.receive(question, answer)),
            Reply::Details(id, details) => {
                let Some((shown, slot)) = &mut self.details else { return false };
                if shown == id {
                    let mut details = details.clone();
                    let side = (view::PICTURE * cx.scale) as u32;
                    let picture = details.encoded.take().and_then(|bytes| cx.ui.decode_image(&bytes, (side, side)).ok());
                    details.picture = details.picture.or(picture.map(Arc::new));
                    *slot = Some(details);
                }
                return shown == id;
            }
            Reply::Emoji(size, row) => {
                cx.lanes.emoji.add(*size, row);
                self.drawing = false;
                self.draw_emoji(cx);
                return true;
            }
            Reply::Rates(rates) => {
                if rates.is_some() {
                    self.rates.clone_from(rates);
                } else if self.rates.is_none() {
                    self.config.currency = false;
                }
                self.answer = (self.scope == Scope::All).then(|| answer::evaluate(self.asked_for().1, self.rates.as_ref())).flatten();
            }
            Reply::TypedPath { query, generation, path, directory } => {
                if !self.probing || *generation != self.generation.load(Ordering::Relaxed)
                    || self.asked_for() != (Scope::All, query.as_str()) {
                    return false;
                }
                self.probing = false;
                self.typed_path = directory.map(|dir| item::path_item(path.clone(), dir));
            }
            Reply::IndexedFiles { query, hits, progress } => {
                if query != self.asked_for().1 {
                    return false;
                }
                self.searched = true;
                self.index_again = progress.as_ref().filter(|p| p.busy()).map(|_| Instant::now() + INDEX_AGAIN);
                self.index.clone_from(progress);
                self.files = hits.as_ref().map(|hits| hits.iter().map(|hit| Rc::new(item::hit(hit))).collect());
            }
            Reply::WordsMet(query, met) => {
                if query != self.asked_for().1 || met.is_empty() {
                    return false;
                }
                self.inside = met.iter().map(|met| Rc::new(item::inside(met))).collect();
            }
            Reply::FilePicture(path, picture) => {
                let shown = self.files_seen.get_mut(path).filter(|_| picture.is_some());
                return shown.map(|shown| shown.clone_from(picture)).is_some();
            }
            Reply::Files(files) => {
                self.recent_files = files.iter().map(|f| Rc::new(item::recent(f))).collect();
            }
            Reply::Clipboard(clips) => {
                self.details = None;
                self.marks.clear();
                self.clips = Some(clips.clone());
            }
            Reply::Apps(apps) => {
                self.loading = false;
                self.take_apps(apps.clone());
            }
            Reply::Layout(Ok(layout)) => {
                self.gather();
                self.relist(cx);
                self.notice = Some(match layout.windows.len() {
                    1 => format!("“{}” keeps 1 window", layout.name),
                    n => format!("“{}” keeps {n} windows", layout.name),
                });
                return true;
            }
            Reply::Failed(why) | Reply::Layout(Err(why)) => {
                self.notice = Some(why.clone());
                return true;
            }
            _ => return false,
        }
        self.relist(cx);
        true
    }

    fn opened(&mut self, cx: &mut Cx) -> bool {
        if let Some(window) = self.window.take() {
            match TextField::new(window, self.field_rect, false, Self::field_text(cx.scale), cx.look.theme().color.label) {
                Ok(field) => self.field = Some(field),
                Err(e) => {
                    log::warn!("launcher search field: {e:#}; opening Start");
                    system::start_menu();
                    return false;
                }
            }
        }
        if self.refresh_pins(cx) {
            self.list = self.listed();
        }
        if self.config.files {
            cx.lanes.apps(|builder| Reply::Files(builder.recent_files(60)));
        }
        self.load_icons(cx);
        true
    }

    fn refresh(&mut self, cx: &mut Cx) -> bool {
        let pins = self.scope == Scope::All && self.query.is_empty() && self.refresh_pins(cx);
        if pins {
            self.relist(cx);
        }
        self.follow_details(cx) || pins
    }

    fn field(&self) -> Option<&TextField> {
        self.field.as_ref()
    }

    fn text_changed(&mut self, cx: &mut Cx) -> Effect {
        let query = self.field.as_ref().and_then(|f| f.text().ok()).unwrap_or_default();
        let query = query.trim_end_matches(['\r', '\n']);
        if query == self.query {
            return Effect::None;
        }
        query.clone_into(&mut self.query);
        match &mut self.over {
            Some(Over::Actions { chosen, .. }) => *chosen = 0,
            Some(_) => {}
            None => return self.update(cx),
        }
        Effect::Redraw
    }

    fn submit(&mut self, cx: &mut Cx) -> Effect {
        self.accept(cx)
    }
}

impl Launcher {
    /// What else can be done with `item`, the first being what Enter does.
    fn actions(&self, item: &Item) -> Vec<Action> {
        actions::of(
            item,
            &actions::Known {
                pinned: item.app().is_some_and(|(path, _)| self.pins.iter().any(|p| p.path.eq_ignore_ascii_case(path))),
                short_name: self.history.aliases.iter().find(|a| a.id == item.id).map(|a| a.name.as_str()),
                learned: self.history.learned.iter().any(|l| l.id == item.id) || self.history.recent.iter().any(|r| r.id == item.id),
                pastes: self.config.paste,
                link: self.links().iter().any(|l| item.id == format!("link:{}", l.name) || item.id == format!("find:{}", l.keyword)),
                clip: match &item.run {
                    Run::Clip(at) => self.clipped(*at),
                    _ => None,
                },
            },
        )
    }

    fn clipped(&self, at: usize) -> Option<actions::Clipped> {
        let entry = self.clips.as_ref()?.entries.get(at)?;
        Some(actions::Clipped {
            marked: self.marks.contains(&at),
            styled: entry.styled,
            clean: (entry.kind == clipboard::Kind::Link).then(|| link::cleaned(&entry.text)).flatten().map(|(link, _)| link),
        })
    }

    /// Ctrl+Shift+V: the clip's text alone, a link without its trackers.
    fn paste_bare(&mut self, at: usize, cx: &mut Cx) -> Option<Effect> {
        let clip = self.clipped(at)?;
        if let Some(clean) = clip.clean {
            return Some(self.paste(&clean));
        }
        Self::paste_clips(vec![at], self.config.paste.then_some(self.before), cx);
        Some(Effect::Close)
    }

    fn carry(&mut self, act: Act, item: &Rc<Item>, cx: &mut Cx) -> Effect {
        match act {
            Act::Open => return self.open(item, cx),
            Act::Admin(path) => {
                actions::run_as_admin(&path);
                return Effect::Close;
            }
            Act::Location(path) => {
                actions::show_in_folder(&path);
                return Effect::Close;
            }
            Act::Copy(text) => return self.copy(&text, false),
            Act::Paste(text) => return self.paste(&text),
            Act::PlainClip(at) => return self.paste_bare(at, cx).unwrap_or(Effect::None),
            Act::MarkClip(at) => return self.mark(at),
            Act::CopyClip(at) => {
                cx.lanes.clipboard(move |lane| lane.paste(at).map_or_else(Reply::Failed, |()| Reply::Done));
                self.notice = Some("Copied".into());
            }
            Act::DeleteClip(at) => cx.lanes.clipboard(move |lane| match lane.delete(at) {
                Ok(()) => Reply::Clipboard(lane.read()),
                Err(e) => Reply::Failed(e),
            }),
            Act::SaveClip(at) => {
                if let Some(text) = self.clips.as_ref().and_then(|c| c.entries.get(at)).map(|e| e.text.clone()) {
                    return self.cover(Over::Prompt(Prompt::Snippet(text)));
                }
            }
            Act::Pin(pin) => {
                let before = self.pins.clone();
                match self.pins.iter().position(|p| p.path.eq_ignore_ascii_case(&pin.path)) {
                    Some(at) => drop(self.pins.remove(at)),
                    None => self.pins.push(pin),
                }
                if !actions::save("pinned", &self.pins) {
                    self.pins = before;
                }
                self.pin_info.clear();
                self.refresh_pins(cx);
                self.pinned = self.resolved_pins();
                self.relist(cx);
            }
            Act::PinToDock(pin) => {
                self.notice = Some(if actions::pin_to_dock(pin) { "It is on the dock" } else { "The dock could not be changed" }.into());
            }
            Act::ShortName => {
                self.cover(Over::Prompt(Prompt::ShortName(item.clone())));
                if let Some(alias) = self.history.aliases.iter().find(|a| a.id == item.id) {
                    let name = alias.name.clone();
                    self.write(&name);
                }
            }
            Act::Forget => {
                self.history.forget(&item.id);
                self.save_history();
                self.relist(cx);
                self.notice = Some(format!("{} starts from the beginning", item.name));
            }
            Act::Hide => {
                self.history.hidden.push(item.id.clone());
                self.save_history();
                self.relist(cx);
                self.notice = Some(format!("{} is hidden. “Bring back hidden results” undoes it", item.name));
            }
            Act::CloseWindow(window) => {
                system::close(system::hwnd(window));
                self.windows.retain(|w| w.run != Run::Window(window));
                self.relist(cx);
            }
            Act::MinimizeWindow(window) => system::minimize(system::hwnd(window)),
            Act::LiveWindow(window) => _ = item::launch("capture", &["--live", &window.to_string()]),
            Act::ForceQuit(window) => {
                return self.cover(Over::Confirm {
                    question: format!("End {} now?", if item.detail.is_empty() { &item.name } else { &item.detail }),
                    detail: "It gets no chance to save, and all of its windows close.".into(),
                    sure: Sure::ForceQuit(window),
                });
            }
            Act::UpdateLayout(name) => return self.save_layout(name, cx),
            Act::DeleteLayout(name) => {
                self.notice = layouts::remove(&name).err().map(|e| e.to_string());
                self.gather();
                self.relist(cx);
            }
            Act::Short => {
                if let Some(snippet) = self.config.snippets.iter().find(|s| format!("text:{}", s.name) == item.id) {
                    let (name, short) = (snippet.name.clone(), snippet.short.clone());
                    self.cover(Over::Prompt(Prompt::Short(name)));
                    self.write(&short);
                }
            }
            Act::DeleteSnippet => {
                self.config.snippets.retain(|s| format!("text:{}", s.name) != item.id);
                actions::save("snippets", &self.config.snippets);
                self.gather();
                self.relist(cx);
            }
            Act::DeleteLink => {
                let mut links = self.links();
                links.retain(|l| format!("link:{}", l.name) != item.id && format!("find:{}", l.keyword) != item.id);
                self.config.links = Some(links);
                actions::save("links", &self.config.links);
                self.gather();
                self.relist(cx);
            }
        }
        Effect::Redraw
    }
}

/// The command called `id`.
pub fn command(id: &str) -> Option<Command> {
    command::TABLE.iter().find(|c| c.1 == id).map(|c| c.0)
}

/// Every command this PC can run: its id, its name and its icon.
pub fn commands() -> impl Iterator<Item = (&'static str, &'static str, glaze_ui::icons::Icon)> {
    command::TABLE.iter().filter(|c| c.0.available()).map(|c| (c.1, c.2, c.4))
}

/// The beginning of a longer text, on one line.
pub fn first_words(text: &str) -> String {
    item::one_line(text)
}

pub fn set_dark(dark: bool) {
    command::set_dark(dark, "The bar");
}

#[cfg(test)]
mod tests;
