//! What the launcher lists: apps, open windows, settings, commands, themes, files and the rest,
//! all as one kind of row, and where each comes from.

use std::path::Path;
use std::rc::Rc;

use glaze_bars::config::{Link, Pinned, Snippet, WebSearch};
use glaze_bars::flyouts::index::App;
use glaze_config::themes;
use glaze_ui::calendar::Date;
use glaze_ui::icons::{Icon, IconPath};

use super::command::{self, Command};
use super::plan::Plan;
use super::rank::Key;
use super::when;
use crate::flyouts::settings_pages;
use crate::web;

/// What a row is drawn with.
#[derive(Debug, Clone, PartialEq)]
pub enum Art {
    Icon(Icon),
    /// A cached picture file, or the name's first letter until there is one.
    Picture(Option<String>),
    Theme(&'static themes::Theme),
    /// Where a window goes on the screen, in fractions of it.
    Place([f32; 4]),
    Emoji,
}

/// What Enter does.
#[derive(Debug, Clone, PartialEq)]
pub enum Run {
    App { path: String, packaged: bool },
    /// One of our own programs, by its short name.
    Tool(&'static str),
    Clock(String),
    /// Something typed to keep.
    Plan(Plan),
    /// An `ms-settings:` address.
    Page(String),
    /// A setting in Studio, by its id.
    Studio(&'static str),
    File { path: String, directory: bool },
    /// A web address, with the name of what answers there.
    Address(String),
    Ask,
    Do(Command),
    Window(isize),
    /// A saved window layout, by its name.
    Layout(String),
    Snippet(String),
    Theme(&'static str),
    Terminal(String),
    /// An entry of the clipboard history, by its place there.
    Clip(usize),
    Emoji(&'static str),
    /// An answer, to copy.
    Copy(String),
}

/// Where a row belongs in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Ask,
    Results,
    Files,
    /// Looks for what is typed somewhere else.
    Elsewhere,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Stable between runs: the history, short names and hidden results go by it.
    pub id: String,
    pub name: String,
    /// Said after the name.
    pub detail: String,
    pub art: Art,
    pub run: Run,
    pub key: Key,
}

impl Item {
    fn new(id: impl Into<String>, name: impl Into<String>, art: Art, run: Run) -> Self {
        let name = name.into();
        Self { id: id.into(), key: Key::new(&name, &[]), name, detail: String::new(), art, run }
    }

    fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    fn words(mut self, words: &str) -> Self {
        let words: Vec<_> = words.split_whitespace().map(str::to_owned).collect();
        self.key = Key::new(&self.name, &words);
        self
    }

    pub fn group(&self) -> Group {
        match self.run {
            Run::Ask => Group::Ask,
            Run::File { .. } => Group::Files,
            Run::Address(_) if self.id.starts_with(ELSEWHERE) => Group::Elsewhere,
            _ => Group::Results,
        }
    }

    /// What it is, at the row's end.
    pub fn kind(&self) -> &'static str {
        match &self.run {
            Run::App { .. } => "App",
            Run::Tool(_) => "Glaze app",
            Run::Page(_) => "Windows setting",
            Run::Studio(_) => "Glaze setting",
            Run::File { directory: true, .. } => "Folder",
            Run::File { .. } => "File",
            Run::Address(_) => "Web",
            Run::Ask => "Question",
            Run::Clock(_) | Run::Do(_) | Run::Terminal(_) => "Command",
            Run::Plan(Plan::Event { .. }) => "Calendar",
            Run::Plan(Plan::Todo(_)) => "To do",
            Run::Plan(Plan::Note(_)) => "Note",
            Run::Plan(Plan::Timer { .. }) => "Timer",
            Run::Window(_) => "Window",
            Run::Layout(_) => "Window layout",
            Run::Snippet(_) => "Snippet",
            Run::Theme(_) => "Theme",
            Run::Clip(_) => "Clip",
            Run::Emoji(_) => "Emoji",
            Run::Copy(_) => "Answer",
        }
    }

    /// What Enter does, on the footer's button.
    pub fn verb(&self) -> &'static str {
        match &self.run {
            Run::App { .. } | Run::Tool(_) => "Open app",
            Run::Page(_) | Run::Studio(_) => "Open setting",
            Run::File { directory: true, .. } => "Open folder",
            Run::File { .. } => "Open file",
            Run::Address(_) => "Open browser",
            Run::Ask => "Ask",
            Run::Do(command) => command.verb(),
            Run::Clock(_) | Run::Terminal(_) => "Run",
            Run::Plan(Plan::Timer { .. }) => "Start",
            Run::Plan(_) => "Add",
            Run::Window(_) => "Switch to window",
            Run::Layout(_) => "Arrange windows",
            Run::Theme(_) => "Use theme",
            Run::Snippet(_) | Run::Clip(_) | Run::Emoji(_) => "Paste",
            Run::Copy(_) => "Copy",
        }
    }

    /// The cached icon file it is drawn with.
    pub fn picture(&self) -> Option<&str> {
        match &self.art {
            Art::Picture(path) => path.as_deref(),
            _ => None,
        }
    }

    /// The path of a file that has only a glyph so far. Folders keep theirs.
    pub fn unseen(&self) -> Option<&str> {
        match (&self.run, &self.art) {
            (Run::File { path, directory: false }, Art::Icon(_)) => Some(path),
            _ => None,
        }
    }

    /// The path, address or text behind it, for copying.
    pub fn text(&self) -> Option<String> {
        match &self.run {
            Run::App { path, .. } | Run::File { path, .. } => Some(path.clone()),
            Run::Page(text) | Run::Address(text) | Run::Snippet(text) | Run::Terminal(text) | Run::Copy(text) => Some(text.clone()),
            Run::Emoji(emoji) => Some((*emoji).into()),
            Run::Clip(_) => Some(self.name.clone()),
            _ => None,
        }
    }

    /// Whether choosing it is learned: it will be there again under the same id.
    pub fn remembered(&self) -> bool {
        !matches!(self.run, Run::Window(_) | Run::Clip(_) | Run::Copy(_) | Run::Ask | Run::Clock(_) | Run::Plan(_) | Run::Terminal(_))
            && ![ELSEWHERE, "find:", "path:", "level:"].iter().any(|start| self.id.starts_with(start))
    }

    /// Lifts one kind over another where names fit equally well.
    pub fn weight(&self) -> u32 {
        match self.run {
            Run::App { .. } | Run::Tool(_) => 60,
            Run::Snippet(_) | Run::Address(_) | Run::Layout(_) => 50,
            Run::Do(command) if command.place().is_some() => 0,
            Run::Do(_) => 40,
            Run::Page(_) | Run::Studio(_) => 20,
            _ => 0,
        }
    }

    /// The app this row starts, for what pins and running windows go by.
    pub fn app(&self) -> Option<(&str, bool)> {
        match &self.run {
            Run::App { path, packaged } => Some((path, *packaged)),
            _ => None,
        }
    }
}

const ELSEWHERE: &str = "in:";

/// The apps the index found, and our own beside them.
pub fn apps(index: Vec<App>) -> Vec<Item> {
    index
        .into_iter()
        .map(|app| {
            let key = Key::new(&app.name, &app.keywords);
            let (art, run) = match app.id.strip_prefix("glaze:").and_then(tool) {
                Some((key, icon)) => (Art::Icon(icon), Run::Tool(key)),
                None => (Art::Picture(app.icon), Run::App { path: app.path, packaged: app.packaged }),
            };
            Item { key, ..Item::new(app.id, app.name, art, run) }
        })
        .collect()
}

/// Windows' settings pages and, with Studio installed, Glaze's own settings and themes.
pub fn settings(studio: bool) -> Vec<Item> {
    let windows = settings_pages::PAGES.iter().map(|(name, page, words)| Item {
        key: Key::new(name, &words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>()),
        ..Item::new(format!("settings:{page}"), *name, Art::Icon(Icon::Settings), Run::Page(format!("ms-settings:{page}")))
    });
    let own = studio.then(|| {
        settings_pages::studio().map(|s| {
            Item::new(format!("settings:glaze/{}", s.id), s.label, Art::Icon(Icon::Controls), Run::Studio(s.id))
                .detail(s.place)
                .words(&format!("{} {}", s.place, s.words))
        })
    });
    let looks = studio.then(|| themes::THEMES.iter().map(theme));
    windows.chain(own.into_iter().flatten()).chain(looks.into_iter().flatten()).collect()
}

fn theme(theme: &'static themes::Theme) -> Item {
    Item::new(format!("theme:{}", theme.id), theme.name, Art::Theme(theme), Run::Theme(theme.id))
        .detail(if theme.dark() { "Dark" } else { "Light" })
        .words("theme look colors scheme")
}

/// The commands, those that `can` be carried out.
pub fn commands(can: fn(Command) -> bool) -> Vec<Item> {
    command::TABLE
        .iter()
        .filter(|entry| can(entry.0))
        .map(|&(command, id, name, words, art)| {
            let art = match command.place() {
                Some(place) => Art::Place(place.area()),
                None => Art::Icon(art),
            };
            Item::new(format!("do:{id}"), name, art, Run::Do(command)).words(words)
        })
        .collect()
}

/// The person's own text pieces.
pub fn snippets(snippets: &[Snippet]) -> Vec<Item> {
    snippets
        .iter()
        .filter(|s| !s.text.is_empty())
        .map(|s| {
            Item::new(format!("text:{}", s.name), &s.name, Art::Icon(Icon::Quote), Run::Snippet(s.text.clone()))
                .detail(one_line(&s.text))
                .words(&format!("snippet text {}", s.short))
        })
        .collect()
}

/// The saved window layouts, each with the apps in it.
pub fn layouts(layouts: &[glaze_bars::layouts::Layout]) -> Vec<Item> {
    layouts
        .iter()
        .map(|layout| {
            let mut apps: Vec<&str> = layout.windows.iter().map(|w| w.name.as_str()).filter(|name| !name.is_empty()).collect();
            let mut seen = std::collections::HashSet::new();
            apps.retain(|name| seen.insert(*name));
            Item::new(format!("layout:{}", layout.name), &layout.name, Art::Icon(Icon::Window), Run::Layout(layout.name.clone()))
                .detail(apps.join(", "))
                .words("window layout workspace arrangement windows")
        })
        .collect()
}

/// An open window, found by its title and its app's name.
pub fn window(window: &crate::bars::OpenWindow) -> Item {
    let title = if window.title.is_empty() { &window.app } else { &window.title };
    // "Notes - Notepad" says Notepad twice.
    let name = title
        .strip_suffix(window.app.as_str())
        .map(|t| t.trim_end_matches([' ', '-', '–', '—', '|']))
        .filter(|t| !t.is_empty())
        .unwrap_or(title);
    Item::new(format!("window:{}", window.hwnd), name, Art::Picture(window.icon.clone()), Run::Window(window.hwnd))
        .detail(if name == window.app { "" } else { &window.app })
        .words(&window.app)
}

/// The emoji, what it is called and what else finds it.
pub fn emoji(emoji: &'static str, name: &str, words: &str) -> Item {
    Item::new(format!("emoji:{emoji}"), name, Art::Emoji, Run::Emoji(emoji)).words(words)
}

/// What a sentence asks to keep.
pub fn plan(plan: Plan, today: Date) -> Item {
    let icon = match &plan {
        Plan::Event { .. } => Icon::Calendar,
        Plan::Todo(_) => Icon::Check,
        Plan::Note(_) => Icon::Notes,
        Plan::Timer { .. } => Icon::Clock,
    };
    let (name, detail) = plan.says(today);
    Item::new("plan:", name, Art::Icon(icon), Run::Plan(plan)).detail(detail)
}

/// A command with an amount: "volume 40".
pub fn level(command: Command, name: String) -> Item {
    Item::new("level:", name, Art::Icon(Icon::Controls), Run::Do(command))
}

/// An answer, and the other ways to write it.
pub fn answers(answer: &super::answer::Answer) -> (Item, Vec<Item>) {
    let row = |id: String, text: &str, note: &str, copy: &str| Item::new(id, text, Art::Icon(Icon::Copy), Run::Copy(copy.into())).detail(note);
    let others = answer.others.iter().map(|(note, text)| row(format!("answer:{note}"), text, note, text)).collect();
    (row("answer:".into(), &answer.value, &answer.note, &answer.copy), others)
}

/// A file or folder of the file index.
pub fn hit(hit: &glaze_index::Hit) -> Item {
    let place = Path::new(&hit.path).parent().map_or_else(String::new, short_place);
    let detail = if hit.directory && !hit.size_unknown && hit.size > 0 {
        format!("{place} · {}", super::details::size(hit.size))
    } else {
        place
    };
    file(&hit.path, &hit.name, hit.directory).detail(detail)
}

/// A picture or a PDF with the words inside.
pub fn inside(met: &glaze_index::words::Met) -> Item {
    let path = met.file.path.to_string_lossy();
    let name = met.file.path.file_name().unwrap_or_default().to_string_lossy();
    let pdf = met.file.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    let art = Art::Icon(if pdf { Icon::File } else { Icon::Photo });
    Item { art, ..file(&path, &name, false) }.detail(met.around.as_str())
}

/// A recently opened file.
pub fn recent(found: &glaze_bars::flyouts::index::RecentFile) -> Item {
    let place = Path::new(&found.path).parent().map_or_else(String::new, short_place);
    Item { art: Art::Picture(found.icon.clone()), ..file(&found.path, &found.name, false) }.detail(place)
}

/// The end of a folder's path: "Projects\Glaze" for `D:\Coding\Projects\Glaze`.
fn short_place(folder: &Path) -> String {
    let parts: Vec<_> = folder.iter().map(|p| p.to_string_lossy()).filter(|p| p != "\\").collect();
    match parts.as_slice() {
        [] => String::new(),
        [drive] => drive.to_string(),
        [.., a, b] if parts.len() > 2 => format!("{a}\\{b}"),
        [a, b @ ..] => format!("{a}\\{}", b.join("\\")),
    }
}

pub fn file(path: &str, name: &str, directory: bool) -> Item {
    let art = Art::Icon(if directory { Icon::Folder } else { Icon::File });
    Item::new(format!("file:{path}"), name, art, Run::File { path: path.into(), directory })
}

/// The searches there are without a list of one's own.
pub fn default_links() -> Vec<Link> {
    [
        ("yt", "YouTube", "https://www.youtube.com/results?search_query={}"),
        ("gh", "GitHub", "https://github.com/search?q={}"),
        ("wiki", "Wikipedia", "https://en.wikipedia.org/w/index.php?search={}"),
        ("maps", "Google Maps", "https://www.google.com/maps/search/{}"),
        ("tr", "Google Translate", "https://translate.google.com/?text={}"),
        ("rd", "Reddit", "https://www.reddit.com/search/?q={}"),
        ("so", "Stack Overflow", "https://stackoverflow.com/search?q={}"),
    ]
    .map(|(keyword, name, address)| Link { keyword: keyword.into(), name: name.into(), address: address.into() })
    .into()
}

/// The person's links that open a page as they are.
pub fn links(links: &[Link]) -> Vec<Item> {
    links
        .iter()
        .filter(|l| !l.address.contains("{}"))
        .map(|l| {
            Item::new(format!("link:{}", l.name), &l.name, Art::Icon(Icon::Globe), Run::Address(l.address.clone()))
                .detail(&l.address)
                .words(&l.keyword)
        })
        .collect()
}

/// Rows only this text brings up, first in the list: a command line, a search by its
/// keyword ("yt cats").
pub fn typed(query: &str, links: &[Link]) -> Option<Item> {
    let query = query.trim();
    if let Some(line) = query.strip_prefix('>').map(str::trim).filter(|l| !l.is_empty()) {
        return Some(Item::new("terminal:", format!("Run “{line}”"), Art::Icon(Icon::Terminal), Run::Terminal(line.into())).detail("In the terminal"));
    }
    let (verb, value) = query.split_once(char::is_whitespace).unwrap_or((query, ""));
    let value = value.trim();
    let command = match verb.to_ascii_lowercase().as_str() {
        "alarm" if !value.is_empty() => Some(match when::clock_time(&value.to_lowercase()) {
            Some((hour, minute)) => format!("alarm {hour}:{minute:02}"),
            None => format!("alarm {value}"),
        }),
        "stopwatch" if value.is_empty() => Some("stopwatch".to_owned()),
        _ => None,
    };
    if let Some(command) = command {
        return Some(Item::new("clock:", query, Art::Icon(Icon::Clock), Run::Clock(command)).detail("Glaze Clock"));
    }
    let (word, rest) = query.split_once(char::is_whitespace)?;
    let link = links.iter().find(|l| l.address.contains("{}") && l.keyword.eq_ignore_ascii_case(word))?;
    let rest = rest.trim();
    (!rest.is_empty()).then(|| {
        Item::new(format!("find:{}", link.keyword), format!("{} “{rest}”", link.name), Art::Icon(Icon::Globe), Run::Address(filled(link, rest))).detail("Search")
    })
}

fn filled(link: &Link, query: &str) -> String {
    link.address.replace("{}", &glaze_plugin_weather::http::encode(query))
}

/// A syntactic candidate only. Even a drive letter can point at an offline share.
pub fn path(query: &str) -> Option<String> {
    let query = query.trim_matches('"');
    let path = if let Some(rest) = query.strip_prefix('~') {
        format!("{}{rest}", std::env::var("USERPROFILE").ok()?)
    } else if let Some((name, rest)) = query.strip_prefix('%').and_then(|q| q.split_once('%')) {
        format!("{}{rest}", std::env::var(name).ok()?)
    } else {
        query.to_owned()
    };
    let path = path.replace('/', "\\");
    let bytes = path.as_bytes();
    let local = bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    local.then_some(path)
}

pub fn path_item(path: String, directory: bool) -> Item {
    let name = Path::new(&path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
    Item { id: "path:".into(), ..file(&path, &name, directory) }.detail(path)
}

/// Where else what is typed can be looked for, after every other result.
pub fn elsewhere(engine: WebSearch, query: &str, links: &[Link]) -> Vec<Item> {
    let query = query.trim();
    if engine == WebSearch::Off || query.is_empty() {
        return Vec::new();
    }
    let web = if let Some(address) = web::address(query) {
        Some(Item::new(format!("{ELSEWHERE}web"), format!("Open {query}"), Art::Icon(Icon::Globe), Run::Address(address)).detail("Website"))
    } else {
        web::search(engine, query).map(|page| {
            Item::new(format!("{ELSEWHERE}web"), format!("Search the web for “{query}”"), Art::Icon(Icon::Globe), Run::Address(page)).detail(engine.name())
        })
    };
    let searches = links.iter().filter(|l| l.address.contains("{}")).take(3).map(|l| {
        Item::new(format!("{ELSEWHERE}{}", l.keyword), format!("Search {} for “{query}”", l.name), Art::Icon(Icon::Search), Run::Address(filled(l, query)))
            .detail(&l.keyword)
    });
    web.into_iter().chain(searches).collect()
}

pub fn ask(provider: &'static str) -> Item {
    Item::new("ask:", format!("Ask {provider}"), Art::Icon(Icon::Sparkles), Run::Ask).detail("Sends this question")
}

/// An entry of the clipboard history.
pub fn clip(index: usize, entry: &glaze_bars::flyouts::clipboard::Entry) -> Item {
    use glaze_bars::flyouts::clipboard::Kind;
    let icon = match entry.kind {
        Kind::Link => Icon::Globe,
        Kind::Image => Icon::Photo,
        Kind::Text | Kind::Other => Icon::Clipboard,
    };
    Item::new(format!("clip:{index}"), one_line(&entry.text), Art::Icon(icon), Run::Clip(index))
}

/// The first words of a longer text, on one line.
pub fn one_line(text: &str) -> String {
    let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(160) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line,
    }
}

/// A pin of the launcher or the dock as a row. A shortcut's path and an AppsFolder id are two
/// ways to start one app: the indexed row lends its name, words and picture.
pub fn pin(pin: &Pinned, apps: &[Rc<Item>], described: Option<&glaze_bars::icons::Described>) -> Item {
    let starts = |item: &&Rc<Item>| item.app().is_some();
    let matched = apps.iter().filter(starts).find(|item| {
        item.app().is_some_and(|(path, _)| path.eq_ignore_ascii_case(&pin.path))
            || item.id.eq_ignore_ascii_case(&pin.path)
            || described.and_then(|d| d.aumid.as_ref()).is_some_and(|id| item.id.eq_ignore_ascii_case(id))
    });
    let name = pin
        .name
        .clone()
        .or_else(|| described.and_then(|d| d.name.clone()))
        .unwrap_or_else(|| glaze_bars::apps::file_stem(&pin.path));
    let mut names = apps.iter().filter(starts).filter(|item| item.name.eq_ignore_ascii_case(&name));
    let by_name = names.next().filter(|_| names.next().is_none());
    let icon = described.and_then(|d| d.icon.clone());
    let found = matched.or(by_name);
    let art = Art::Picture(icon.or_else(|| match found.map(|item| &item.art) {
        Some(Art::Picture(icon)) => icon.clone(),
        _ => None,
    }));
    let packaged = found.and_then(|item| item.app()).is_some_and(|(_, packaged)| packaged);
    let id = found.map_or(pin.path.as_str(), |item| item.id.as_str());
    let name = pin.name.clone().or_else(|| found.map(|item| item.name.clone())).unwrap_or(name);
    Item::new(id, name, art, Run::App { path: pin.path.clone(), packaged })
}

// ---- Our own programs ------------------------------------------------------------------------------

/// Lucide's calculator.
const CALCULATOR: Icon = Icon::Path(&IconPath {
    name: "calculator",
    d: "M6 2h12a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2zM8 6h8M16 14v4M16 10h.01M12 10h.01M8 10h.01M12 14h.01M8 14h.01M12 18h.01M8 18h.01",
});

/// Each owns a distinct process. Resolve only known siblings, never a cached path.
const TOOLS: &[(&str, &str, &str, Icon)] = &[
    (
        "tasks",
        "Glaze Task Manager",
        "processes cpu memory resource monitor performance power usage battery efficiency services",
        Icon::Activity,
    ),
    ("settings", "Glaze Settings", "settings system sound display preferences", Icon::Settings),
    ("studio", "Glaze Studio", "customize look bars widgets wallpaper themes", Icon::Palette),
    ("capture", "Glaze Capture", "take a screenshot screen capture snip region clipboard", Icon::Camera),
    ("media", "Glaze Media", "play music video movies audio player", Icon::Play),
    ("photos", "Glaze Photos", "images picture viewer", Icon::Photo),
    ("desktop", "Glaze Desktop Preview", "independent desktop standalone shell", Icon::Desktop),
    ("files", "Glaze Files", "file explorer folders storage", Icon::Folder),
    ("notes", "Glaze Notes", "notepad text editor write txt markdown pdf word document reader", Icon::Notes),
    ("clock", "Glaze Clock", "time alarm timer stopwatch focus world", Icon::Clock),
    ("calculator", "Glaze Calculator", "calc numbers math convert units", CALCULATOR),
    ("tools", "Glaze System Tools", "registry editor event viewer device manager disk management", Icon::Wrench),
];

fn tool(key: &str) -> Option<(&'static str, Icon)> {
    TOOLS.iter().find(|tool| tool.0 == key).map(|tool| (tool.0, tool.3))
}

/// One of our programs beside this one, when it is installed.
pub fn companion(key: &str) -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?.with_file_name(format!("glaze-{key}.exe"));
    exe.is_file().then_some(exe)
}

/// Starts one of them. Whether it is installed.
pub fn launch(key: &str, args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    companion(key).is_some_and(|exe| {
        let mut command = std::process::Command::new(exe);
        command.args(args).creation_flags(NO_WINDOW);
        glaze_desktop::start(command);
        true
    })
}

/// Adds our programs to the index. A fresh install can be searched while Windows is still
/// filling AppsFolder; after that, the shortcut Windows indexed is the one row.
pub fn include_tools(apps: &mut Vec<App>) {
    for &(key, name, words, _) in TOOLS {
        let Some(exe) = companion(key) else { continue };
        let id = format!("glaze:{key}");
        let stem = format!("glaze-{key}");
        if let Some(app) = apps.iter_mut().find(|a| {
            a.id == id
                || (a.name.eq_ignore_ascii_case(name)
                    && (a.keywords.iter().any(|word| word.eq_ignore_ascii_case(&stem))
                        || a.id.to_ascii_lowercase().ends_with(&format!("{stem}.exe"))))
        }) {
            for word in words.split_whitespace() {
                if !app.keywords.iter().any(|w| w.eq_ignore_ascii_case(word)) {
                    app.keywords.push(word.into());
                }
            }
            continue;
        }
        apps.push(App {
            path: exe.to_string_lossy().into_owned(),
            id,
            name: name.into(),
            icon: None,
            packaged: false,
            keywords: words.split_whitespace().map(str::to_owned).collect(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keyword_searches_there_and_a_link_opens() {
        let links = default_links();
        let found = typed("yt cats & dogs", &links).unwrap();
        assert_eq!(found.run, Run::Address("https://www.youtube.com/results?search_query=cats%20%26%20dogs".into()));
        assert!(typed("yt", &links).is_none() && typed("youtube cats", &links).is_none());
        let found = typed("> ipconfig /all", &links).unwrap();
        assert_eq!(found.run, Run::Terminal("ipconfig /all".into()));
    }

    #[test]
    fn a_path_is_found_as_people_type_it() {
        assert_eq!(path("%windir%"), std::env::var("windir").ok());
        assert_eq!(path(r"c:/windows/explorer.exe").as_deref(), Some(r"c:\windows\explorer.exe"));
        assert!(path(r"z:\offline share").is_some());
        assert!(path(r"\\server\share").is_none());
    }

    #[test]
    fn a_window_says_its_app_once() {
        let open = |title: &str, app: &str| {
            let item = window(&crate::bars::OpenWindow { hwnd: 1, title: title.into(), app: app.into(), icon: None });
            (item.name, item.detail)
        };
        assert_eq!(open("Notes - Notepad", "Notepad"), ("Notes".into(), "Notepad".into()));
        assert_eq!(open("Notepad", "Notepad"), ("Notepad".into(), String::new()));
        assert_eq!(open("Inbox", "Mail"), ("Inbox".into(), "Mail".into()));
    }
}
