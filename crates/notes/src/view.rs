//! The window: tabs in its title band, notes down the side, and the document.
use crate::{
    app::{
        Action::{self, *},
        App, BarMenu, OpenMenu, Show, shortcut,
    },
    document::{Encoding, Ending},
    grid,
    library::{self, Note},
    open::Kind,
    page, pdf,
    search::{Panel, Task},
};
use glaze_app::{
    glaze_ui::{
        Role, TextRole,
        el::{self, Align, Axis, El, Handled, Justify, KeyCode, Overlay, col, icon, row, text, token},
        icons::Icon,
    },
    icons,
    kit::{Menu, MenuItem, Segmented, Tab, TabStrip},
    parts::{self, TitleBar, count, counted},
};
use glaze_writing::Page as _;
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime},
};

type View = El<App>;

/// The sidebar's width.
pub const SIDE: f32 = 228.0;
/// Under this, the window keeps to the document.
const NARROW: f32 = 560.0;
const NOTE: f32 = parts::ROW;
/// How much of a text is shown without a window to edit it in.
const SAMPLE: usize = 16384;

fn line() -> View {
    row().align(Align::Center).gap(4.0)
}
fn button(label: &str, key: &str, press: impl Fn(&mut App) + 'static) -> View {
    line()
        .key(key.to_owned())
        .role(Role::Button)
        .label(label.to_owned())
        .on_press(press)
        .pad_x(10.0)
        .h(30.0)
        .radius(7.0)
        .justify(Justify::Center)
        .child(text(label.to_owned()).font(TextRole::Callout).min_w(0.0))
}
fn action(label: &str, a: Action) -> View {
    button(label, label, move |m| m.action(a))
}
/// The one thing most people want of a question.
fn main(label: &str, key: &str, press: impl Fn(&mut App) + 'static) -> View {
    button(label, key, press).fill(token::ACCENT).color(token::ON_ACCENT).cascade_ink()
}
fn field(key: &str, label: &str, value: &str, change: impl Fn(&mut App, &str) + 'static) -> View {
    el::text_input(key.to_string())
        .label(label.to_string())
        .placeholder(label.to_string())
        .value(value.to_owned())
        .on_input(change)
        .h(30.0)
        .pad_x(10.0)
        .fill(token::WELL)
        .radius(7.0)
        .w(0.0)
        .grow(1.0)
}
fn quiet(words: impl Into<Arc<str>>) -> View {
    text(words).font(TextRole::Footnote).color(token::SECONDARY)
}
pub fn page(m: &App) -> View {
    let narrow = m.window.size().0 < NARROW;
    let tab = m.tab();
    let side = parts::tool(icons::SIDEBAR, "Notes (Ctrl+\\)", |m: &mut App| m.action(Side)).key("side");
    let tabs = m.tabs.iter().map(|t| {
        let mut tab = Tab::new(t.id.to_string(), t.name());
        tab.icon = Some(glyph(&t.kind, &t.show, t.note));
        // A note keeps itself, so nothing about it is ever unsaved for long.
        tab.dirty = t.dirty && !t.note;
        tab
    });
    let strip = TabStrip::new("tabs", tabs, tab.id.to_string(), &m.strip, |m: &mut App| &mut m.strip, App::strip_event);
    let mut title = TitleBar::new("").strip(strip.build());
    if m.window.size().0 >= 420.0 + SIDE {
        title = title.leading(side);
    }
    if tab.writing() && !tab.note && !narrow {
        let save = parts::tool(icons::SAVE, "Save (Ctrl+S)", |m: &mut App| m.action(Save)).key("save");
        title = title.trailing(parts::enabled(save, tab.dirty || tab.doc.path.is_none()));
    }
    if tab.kind.reads() && !narrow {
        let tool = if tab.writing() {
            parts::tool(icons::READ, "Read (Ctrl+E)", |m: &mut App| m.action(Read))
        } else {
            parts::tool(Icon::Edit, "Write (Ctrl+E)", |m: &mut App| m.action(Read))
        };
        title = title.trailing(tool.key("read"));
    }
    if !narrow {
        title = title.trailing(parts::tool(Icon::Search, "Find (Ctrl+F)", |m: &mut App| m.action(Find)).key("find"));
    }
    if !tab.notepad() && m.window.size().0 >= 450.0 {
        title = title.trailing(more(m));
    }

    let mut content = col().h_full().children(tab.notepad().then(|| menu_bar(m)))
        .children(m.panel.map(|p| panel(m, p)));
    if !m.notice.is_empty() {
        content = content.child(notice(m));
    }
    if !tab.section.whole(&tab.doc.text) {
        content = content.child(sections(m));
    }
    let paper = col().children(tab.formats().then(formatting)).child(row().w_full().h(0.0).grow(1.0).child(body(m)));
    content = content
        .child(row().w_full().h(0.0).grow(1.0).child(parts::sheet(paper, m.sided())))
        .child(status(m));
    if tab.pending {
        let pause = el::el()
            .key(format!("pause/{}/{}", tab.id, tab.version))
            .absolute(0.0, 0.0)
            .size(0.0)
            .on_timeout(Duration::from_millis(350), App::refresh);
        content = content.child(pause);
    }
    let content = row().h_full().children(m.sided().then(|| sidebar(m))).child(content.w(0.0).grow(1.0));
    parts::page(&m.window, title, content)
        .overlay(point_menu(m))
        .on_drop_files(|m, paths| m.dropped(paths))
        .on_key(|m, key, tx| match shortcut(key.0, tx.modifiers()) {
            Some(a) => {
                m.action(a);
                Handled::Yes
            }
            None => Handled::No,
        })
}

fn glyph(kind: &Kind, show: &Show, note: bool) -> Icon {
    match (kind, show) {
        _ if note => Icon::Notes,
        (_, Show::Locked(..)) => Icon::Lock,
        (_, Show::Grid(_)) | (Kind::Cells(_), _) => Icon::Grid,
        (Kind::Code(_) | Kind::Web, Show::Text) => icons::CODE,
        (_, Show::Page(_) | Show::Pdf(_)) => icons::READ,
        _ => Icon::File,
    }
}
fn toggle(m: &mut App, menu: OpenMenu) {
    m.leave_text();
    m.menu = if m.menu.as_ref() == Some(&menu) { None } else { Some(menu) };
    if m.menu.is_none() {
        m.return_to_text();
    }
}

fn more(m: &App) -> View {
    let open = m.menu == Some(OpenMenu::File);
    let more = parts::tool(Icon::More, "More", |m: &mut App| toggle(m, OpenMenu::File)).key("more");
    parts::chosen(more, open).overlay(open.then(|| file_menu(m)))
}

// Menus.

fn menu() -> Menu<App> {
    Menu::new().on_dismiss(|m: &mut App| {
        m.menu = None;
        m.return_to_text();
    })
}
fn item(label: &str, keys: &str, a: Action) -> MenuItem<App> {
    let item = MenuItem::new(label).key(format!("menu/{a:?}")).on_press(move |m: &mut App| m.action(a));
    if keys.is_empty() { item } else { item.shortcut(keys) }
}
fn menu_bar(m: &App) -> View {
    let button_for = |label: &'static str, which| {
        let open = m.menu == Some(OpenMenu::Bar(which));
        let button = action(label, Bar(which)).role(Role::MenuItem).h(28.0);
        parts::chosen(button, open).overlay(open.then(|| match which {
            BarMenu::File => file_menu(m),
            BarMenu::Edit => menu()
                .item(item("Undo", "Ctrl+Z", Undo))
                .item(item("Redo", "Ctrl+Y", Redo))
                .separator()
                .item(item("Cut", "Ctrl+X", Cut))
                .item(item("Copy", "Ctrl+C", Copy))
                .item(item("Paste", "Ctrl+V", Paste))
                .item(item("Select all", "Ctrl+A", All))
                .separator()
                .item(item("Find…", "Ctrl+F", Find))
                .item(item("Find next", "F3", Again))
                .item(item("Find previous", "Shift+F3", Previous))
                .item(item("Replace…", "Ctrl+H", Replace))
                .item(item("Go to line…", "Ctrl+G", Line))
                .item(item("Date and time", "F5", Date))
                .overlay(),
            BarMenu::View => {
                let mut list = menu()
                    .item(item("Zoom in", "Ctrl++", Zoom(10)))
                    .item(item("Zoom out", "Ctrl+−", Zoom(-10)))
                    .item(item("Reset zoom", "Ctrl+0", Zoom(0)))
                    .separator()
                    .item(item("Word wrap", "Alt+Z", Wrap).checked(m.settings.wrap))
                    .item(item("Line numbers", "", Numbers).checked(m.settings.numbers));
                if matches!(m.tab().kind, Kind::Plain) {
                    list = list.item(item("Check spelling", "", Spelling).checked(m.settings.spelling));
                }
                list.item(item("Font…", "", Font))
                    .item(item("Notes sidebar", "Ctrl+\\", Side).checked(m.side))
                    .overlay()
            }
        }))
    };
    line().role(Role::MenuBar).label("Notepad").w_full().h(30.0).pad_x(6.0)
        .child(button_for("File", BarMenu::File))
        .child(button_for("Edit", BarMenu::Edit))
        .child(button_for("View", BarMenu::View))
        .child(el::el().grow(1.0))
        .child(quiet("Notepad").pad_x(10.0))
}

fn file_menu(m: &App) -> Overlay<App> {
    let tab = m.tab();
    let list = if tab.notepad() {
        menu().item(item("New text file", "Ctrl+N", Plain).icon(Icon::Add))
            .item(item("New note", "", New).icon(Icon::Notes))
    } else {
        menu().item(item("New note", "Ctrl+N", New).icon(Icon::Add))
            .item(item("New text file", "Ctrl+T", Plain).icon(Icon::File))
            .item(item("Today’s note", "Ctrl+D", Today).icon(Icon::Calendar))
    };
    let mut list = list
        .item(item("Open…", "Ctrl+O", Open).icon(Icon::Folder))
        .separator();
    if matches!(tab.show, Show::Page(_)) && matches!(tab.kind, Kind::Fixed) {
        list = list.item(item("Keep as a note", "", Export).icon(Icon::Notes));
    }
    if !matches!(tab.kind, Kind::Fixed) {
        if !tab.note {
            list = list.item(item("Save", "Ctrl+S", Save).icon(icons::SAVE));
        }
        list = list.item(item("Save as…", "Ctrl+Shift+S", SaveAs));
    }
    if !matches!(tab.show, Show::Locked(..)) {
        if !matches!(tab.show, Show::Pdf(_)) {
            list = list.item(item("Save as PDF…", "", SavePdf));
        }
        list = list.item(item("Print…", "Ctrl+P", Print));
    }
    if tab.notepad() {
        list = list.separator().item(item("Close tab", "Ctrl+W", Close)).item(item("Exit", "Alt+F4", Exit));
    } else {
        list = list.item(item("Find", "Ctrl+F", Find).icon(Icon::Search));
    }
    if tab.writing() && !tab.notepad() {
        list = list
            .item(item("Replace", "Ctrl+H", Replace))
            .item(item("Go to line", "Ctrl+G", Line))
            .separator();
        list = list.item(item("Check spelling", "", Spelling).checked(m.settings.spelling)).item(item("Font…", "", Font));
    } else if matches!(tab.show, Show::Pdf(_)) {
        list = list
            .item(item("Go to page", "Ctrl+G", Line))
            .separator()
            .item(item("Dark pages", "", Dark).checked(m.dark_pages));
    }
    list = list.separator();
    if let Some(path) = &tab.doc.path {
        list = file_items(list, path, tab.note, m.settings.pins.contains(path));
    }
    if !tab.notepad() {
        list = list.item(item("Notes folder…", "", Folder));
    }
    let recent: Vec<_> = m.settings.recent.iter().filter(|p| tab.doc.path.as_ref() != Some(p)).collect();
    if !recent.is_empty() {
        list = list.section("Recent files");
        for path in recent.into_iter().take(5) {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let path = path.clone();
            list = list.item(MenuItem::new(name).key(format!("recent/{}", path.display())).on_press(move |m: &mut App| {
                m.menu = None;
                m.open(vec![path.clone()]);
            }));
        }
    }
    list.overlay()
}
/// What can be done with a file, wherever it is listed.
fn file_items(list: Menu<App>, path: &Path, note: bool, pinned: bool) -> Menu<App> {
    let (pin, show, gone) = (path.to_owned(), path.to_owned(), path.to_owned());
    let mut list = list;
    if note {
        let label = if pinned { "Unpin" } else { "Pin" };
        list = list.item(MenuItem::new(label).icon(Icon::Pin).on_press(move |m: &mut App| m.pin(&pin)));
    }
    list.item(MenuItem::new("Show in folder").icon(Icon::Folder).on_press(move |m: &mut App| m.reveal(show.clone())))
        .item(MenuItem::new("Move to Recycle Bin").icon(Icon::Delete).on_press(move |m: &mut App| {
            m.menu = None;
            m.recycle(gone.clone());
        }))
}
/// The menus that open where the pointer is.
fn point_menu(m: &App) -> Option<Overlay<App>> {
    match m.menu.as_ref()? {
        OpenMenu::Edit(x, y) => {
            let chosen = m.tab().edit.as_ref().is_some_and(|e| {
                let s = e.selection();
                s.cpMin != s.cpMax
            });
            let mut list = menu();
            if let Some(fix) = &m.fix {
                for (i, word) in fix.offers.iter().enumerate() {
                    list = list.item(item(word, "", Correct(i)));
                }
                if fix.offers.is_empty() {
                    list = list.item(MenuItem::new("No better word found").disabled(true));
                }
                list = list
                    .separator()
                    .item(item("Add to dictionary", "", KeepWord(true)).icon(Icon::Add))
                    .item(item("Ignore this word", "", KeepWord(false)))
                    .separator();
            }
            list = list
                .item(item("Undo", "Ctrl+Z", Undo).icon(Icon::Undo))
                .item(item("Redo", "Ctrl+Y", Redo).icon(Icon::Redo))
                .separator()
                .item(item("Cut", "Ctrl+X", Cut).disabled(!chosen))
                .item(item("Copy", "Ctrl+C", Copy).icon(Icon::Copy).disabled(!chosen))
                .item(item("Paste", "Ctrl+V", Paste).icon(Icon::Clipboard))
                .item(item("Paste without formatting", "Ctrl+Shift+V", PastePlain))
                .item(item("Select all", "Ctrl+A", All))
                .separator();
            if m.tab().formats() {
                list = list
                    .item(item("Bold", "Ctrl+B", Mark("**")).icon(icons::BOLD))
                    .item(item("Italic", "Ctrl+I", Mark("*")).icon(icons::ITALIC))
                    .item(item("Link", "Ctrl+K", Link).icon(icons::LINK));
            }
            Some(list.item(item("Date and time", "F5", Date).icon(Icon::Clock)).overlay().at(*x, *y))
        }
        OpenMenu::Note(path, x, y) => {
            let pinned = m.settings.pins.contains(path);
            Some(file_items(menu(), path, true, pinned).overlay().at(*x, *y))
        }
        _ => None,
    }
}

// The sidebar.

fn sidebar(m: &App) -> View {
    let outline = match &m.tab().show {
        Show::Page(p) if p.outline.len() > 1 => Some(p),
        _ => None,
    };
    let mut side = col().w(SIDE).h_full();
    if outline.is_some() {
        let which = Segmented::new("Sidebar", ["Notes", "Contents"], usize::from(m.contents))
            .key("side/which")
            .on_change(|m: &mut App, i| m.contents = i == 1);
        side = side.child(row().w_full().pad_x(12.0).pad_y(8.0).child(which.build().w_full()));
    }
    match outline {
        Some(page) if m.contents => side.child(contents(page)),
        _ => side.child(notes(m)),
    }
}

/// The headings of what is read, with the one being read marked.
fn contents(page: &page::Page) -> View {
    let top = page.top();
    let here = page.outline.iter().rposition(|(block, ..)| *block <= top).unwrap_or(0);
    let base = page.outline.iter().map(|(_, level, _)| *level).min().unwrap_or(1);
    el::virtual_list("contents", page.outline.len(), NOTE, |range| {
        range
            .map(|i| {
                let (block, level, name) = &page.outline[i];
                let block = *block;
                let deep = f32::from((level - base).min(4));
                let words = text(name.clone()).font(TextRole::Callout).min_w(0.0).grow(1.0);
                let line = row()
                    .key(format!("heading/{i}"))
                    .w_full()
                    .h(NOTE)
                    .radius(7.0)
                    .align(Align::Center)
                    .role(Role::Button)
                    .label(name.clone())
                    .on_press(move |m: &mut App| {
                        if let Some(page) = m.current().page() {
                            page.show_block(block);
                        }
                    })
                    .child(el::el().w(12.0 + deep * 14.0))
                    .child(words.color(if deep == 0.0 { token::LABEL } else { token::SECONDARY }))
                    .child(el::el().w(10.0));
                parts::chosen(line, i == here)
            })
            .collect()
    })
    .w_full()
    .h(0.0)
    .grow(1.0)
    .pad_x(8.0)
}

enum Item<'a> {
    Heading(&'static str),
    Note(&'a Note, &'a str),
}
/// The notes under when they were last changed, pinned ones first.
fn listed(m: &App) -> Vec<Item<'_>> {
    if let Some(found) = &m.found {
        return found.iter().map(|(note, line)| Item::Note(note, line)).collect();
    }
    let mut out = Vec::new();
    let pinned = |n: &Note| m.settings.pins.contains(&n.path);
    for note in m.notes.iter().filter(|n| pinned(n)) {
        if out.is_empty() {
            out.push(Item::Heading("Pinned"));
        }
        out.push(Item::Note(note, &note.line));
    }
    let now = SystemTime::now();
    let clock = glaze_app::when::local(now);
    let today = Duration::from_secs((u64::from(clock.wHour) * 60 + u64::from(clock.wMinute)) * 60 + u64::from(clock.wSecond));
    let day = Duration::from_secs(24 * 60 * 60);
    let mut last = "";
    for note in m.notes.iter().filter(|n| !pinned(n)) {
        let ago = now.duration_since(note.modified).unwrap_or_default();
        let when = match ago {
            a if a <= today => "Today",
            a if a <= today + day => "Yesterday",
            a if a <= today + day * 7 => "Last 7 days",
            a if a <= today + day * 30 => "Last 30 days",
            _ => "Earlier",
        };
        if when != last {
            out.push(Item::Heading(when));
            last = when;
        }
        out.push(Item::Note(note, &note.line));
    }
    out
}

fn notes(m: &App) -> View {
    let half = |glyph: Icon, label: &'static str, tip: &'static str, a: Action| {
        row()
            .key(format!("side/{label}"))
            .grow(1.0)
            .h(NOTE)
            .gap(7.0)
            .radius(7.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .role(Role::Button)
            .label(label)
            .tooltip(tip)
            .fill(token::WELL)
            .on_press(move |m: &mut App| m.action(a))
            .child(icon(glyph).size(16.0).color(token::SECONDARY))
            .child(text(label).font(TextRole::Callout))
    };
    let search = field("notes/query", "Search notes", &m.query, |m, s| m.search_notes(s)).on_submit(|m, _| {
        if let Some((note, _)) = m.found.as_ref().and_then(|f| f.first()) {
            m.open(vec![note.path.clone()]);
        }
    });
    let mut top = col()
        .w_full()
        .pad(12.0)
        .gap(10.0)
        .child(row().w_full().child(search))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(half(Icon::Add, "New note", "New note (Ctrl+N)", New))
                .child(half(Icon::Calendar, "Today", "Today’s note (Ctrl+D)", Today)),
        );
    let tags = library::tags(&m.notes);
    if !tags.is_empty() {
        let chips = tags.into_iter().take(24).map(|(tag, _)| {
            let query = format!("#{tag}");
            let on = m.query == query;
            let chip = row()
                .key(format!("tag/{tag}"))
                .h(28.0)
                .pad_x(9.0)
                .radius(12.0)
                .align(Align::Center)
                .role(Role::Button)
                .label(query.clone())
                .child(text(query.clone()).font(TextRole::Footnote))
                .on_press(move |m: &mut App| m.search_notes(if on { "" } else { &query }));
            if on { parts::chosen(chip, true) } else { chip.fill(token::WELL).color(token::SECONDARY).cascade_ink() }
        });
        top = top.child(row().w_full().gap(6.0).scroll(Axis::Horizontal).children(chips));
    }
    let items = listed(m);
    let side = col().w_full().h(0.0).grow(1.0).child(top);
    if items.is_empty() {
        let words = if m.found.is_some() { "No note has these words." } else { "Notes you write are kept here, as files of your own." };
        return side.child(text(words).font(TextRole::Callout).color(token::SECONDARY).wrap(3).pad_x(18.0).pad_y(8.0));
    }
    let here = m.tab().doc.path.as_deref();
    let list = el::virtual_list("notes", items.len(), NOTE, |range| {
        range
            .map(|i| match &items[i] {
                Item::Heading(name) => row()
                    .w_full()
                    .h(NOTE)
                    .pad_x(12.0)
                    .pad_y(7.0)
                    .align(Align::End)
                    .child(quiet(*name).weight(600).role(Role::Heading)),
                Item::Note(note, line) => note_row(note, line, here == Some(&note.path)),
            })
            .collect()
    });
    side.child(list.w_full().h(0.0).grow(1.0).pad_x(10.0))
}
fn note_row(note: &Note, line: &str, here: bool) -> View {
    let (open, menu) = (note.path.clone(), note.path.clone());
    let under = match (line, &*note.tags) {
        ("", []) => glaze_app::when::time(&glaze_app::when::local(note.modified)),
        ("", tags) => format!("#{}", tags.join("  #")),
        _ => line.to_owned(),
    };
    let words = text(note.name.clone()).font(TextRole::Callout).weight(if here { 600 } else { 400 }).min_w(0.0).grow(1.0);
    let row = row()
        .key(format!("note/{}", note.path.display()))
        .w_full()
        .h(NOTE)
        .pad_x(12.0)
        .radius(8.0)
        .align(Align::Center)
        .role(Role::Button)
        .label(note.name.clone())
        .tooltip(under)
        .on_press(move |m: &mut App| m.open(vec![open.clone()]))
        .on_context_menu(move |m: &mut App, x, y| m.menu = Some(OpenMenu::Note(menu.clone(), x, y)))
        .child(words);
    parts::chosen(row, here)
}

// Over the document.

fn formatting() -> View {
    let tool = |glyph: Icon, label: &'static str, a: Action| {
        parts::tool(glyph, label, move |m: &mut App| m.action(a)).size(30.0).color(token::SECONDARY).skip_tab()
    };
    let bar = line()
        .gap(2.0)
        .child(tool(icons::HEADING, "Heading (Ctrl+2)", Begin("## ")))
        .child(tool(icons::BOLD, "Bold (Ctrl+B)", Mark("**")))
        .child(tool(icons::ITALIC, "Italic (Ctrl+I)", Mark("*")))
        .child(tool(icons::STRIKE, "Strike through", Mark("~~")))
        .child(tool(Icon::Edit, "Highlight", Mark("==")))
        .child(row().pad_x(6.0).child(parts::rule()))
        .child(tool(icons::LIST, "List", Begin("- ")))
        .child(tool(icons::NUMBERED, "Numbered list", Begin("1. ")))
        .child(tool(icons::TASKS, "To do (Ctrl+L)", Begin("- [ ] ")))
        .child(tool(icons::QUOTE, "Quote", Begin("> ")))
        .child(row().pad_x(6.0).child(parts::rule()))
        .child(tool(icons::LINK, "Link (Ctrl+K)", Link))
        .child(tool(icons::CODE, "Code", Mark("`")));
    row().w_full().h(46.0).pad_x(10.0).fill(parts::PAPER).align(Align::Center).justify(Justify::Center).scroll(Axis::Horizontal).child(bar)
}

fn panel(m: &App, p: Panel) -> View {
    let close = parts::tool(Icon::Close, "Dismiss", App::dismiss).key("dismiss");
    let bar = line().w_full().h(46.0).pad_x(12.0).gap(6.0);
    let compact = m.room() < NARROW;
    let wide = (m.room() - if compact { 230.0 } else { 390.0 }).clamp(100.0, 400.0);
    let panel = col().w_full().fill(parts::SIDE);
    match p {
        Panel::Close => question(
            &format!("Save changes to {}?", m.tab().doc.name()),
            [main("Save", "confirm", |m| m.save(false, true)), button("Don’t save", "discard", App::discard)],
        ),
        Panel::Disk => question(
            if m.comparison.is_some() { "− Your version     + On disk" } else { "This file changed on disk." },
            [
                button("Compare", "compare", App::compare),
                main("Keep mine", "keep", App::keep_mine),
                button("Reload", "reload", App::reload).tooltip("Discard your changes and reload from disk"),
                action("Save as…", SaveAs),
            ],
        ),
        Panel::Font => {
            let size = |by: i32| move |m: &mut App| m.settings.size = (m.settings.size + by).clamp(8, 72);
            let usual = if m.tab().formats() { "Segoe UI Variable Text" } else { "Consolas" };
            panel.child(
                bar.child(field("font", usual, &m.settings.font, |m, s| m.settings.font = s.into()).on_submit(|m, _| m.dismiss()))
                    .child(parts::tool(Icon::Remove, "Smaller", size(-1)))
                    .child(text(format!("{} px", m.settings.size)).font(TextRole::Callout))
                    .child(parts::tool(Icon::Add, "Larger", size(1)))
                    .child(button("Reset", "default", |m| {
                        m.settings.size = 16;
                        m.settings.font.clear();
                    }))
                    .child(close),
            )
        }
        Panel::Line => {
            let label = if m.tab().writing() { "Line number" } else { "Page number" };
            let number = field("query", label, &m.search.query, |m, s| m.search.query = s.into()).on_submit(|m, _| m.find(Task::Line));
            panel.child(bar.child(number).child(button("Go", "go", |m| m.find(Task::Line)).fill(token::WELL)).child(close))
        }
        Panel::Find | Panel::Replace => {
            // The fields come first and in one column, so that Tab goes from one to the other.
            let query = field("query", "Find", &m.search.query, |m, s| {
                m.search.query = s.into();
                m.look(true);
            })
            .select_all_on_focus();
            let mut find = line().w_full().h(40.0);
            find = find.child(line().pad_x(6.0).min_w(if compact { 0.0 } else { 76.0 }).children(hits(m).map(quiet)));
            if !matches!(m.tab().show, Show::Grid(_)) {
                find = find
                    .child(parts::tool(Icon::ChevronUp, "Previous match (Shift+F3)", |m: &mut App| m.find(Task::Previous)))
                    .child(parts::tool(Icon::ChevronDown, "Next match (F3)", |m: &mut App| m.find(Task::Next)));
            }
            let mut extra = None;
            if m.tab().writing() {
                let option = |label: &str, tip: &'static str, on: bool, press: fn(&mut App)| {
                    let press = move |m: &mut App| {
                        press(m);
                        m.look(true);
                    };
                    parts::chosen(button(label, tip, press).label(tip).tooltip(tip), on)
                };
                let mut options = line()
                    .child(option("Aa", "Match case", m.search.case, |m| m.search.case = !m.search.case))
                    .child(option("Word", "Whole words", m.search.word, |m| m.search.word = !m.search.word))
                    .child(option(".*", "Regular expression", m.search.regex, |m| m.search.regex = !m.search.regex));
                if p == Panel::Find {
                    options = options.child(action("Replace", Replace));
                }
                if compact {
                    extra = Some(options.pad_x(10.0).h(34.0));
                } else {
                    find = find.child(options);
                }
            }
            let mut fields = col().w(wide).child(line().w_full().h(40.0).child(query.on_submit(|m, _| m.find(Task::Next))));
            let mut buttons = col().w(0.0).grow(1.0).child(find.child(row().grow(1.0)).child(close));
            if p == Panel::Replace {
                let with = field("replace", "Replace with", &m.search.replacement, |m, s| m.search.replacement = s.into())
                    .on_submit(|m, _| m.find(Task::Replace));
                fields = fields.child(line().w_full().h(38.0).align(Align::Start).child(with));
                buttons = buttons.child(
                    line()
                        .h(30.0)
                        .pad_x(4.0)
                        .gap(8.0)
                        .child(button("Replace", "replace-one", |m| m.find(Task::Replace)).fill(token::WELL))
                        .child(button("Replace all", "replace-all", |m| m.find(Task::All)).fill(token::WELL)),
                );
            }
            panel.child(row().w_full().pad_x(10.0).gap(4.0).child(fields).child(buttons)).children(extra)
        }
    }
}
fn question<const N: usize>(words: &str, answers: [View; N]) -> View {
    let answers = line().w_full().scroll(Axis::Horizontal).gap(6.0).children(answers).child(button("Cancel", "cancel", App::dismiss));
    col()
        .w_full()
        .pad(14.0)
        .gap(10.0)
        .fill(parts::SIDE)
        .child(text(words.to_owned()).wrap(2).font(TextRole::Headline))
        .child(answers)
}
/// How many times what is searched for was found, and which one is shown.
fn hits(m: &App) -> Option<String> {
    if m.search.query.is_empty() {
        return None;
    }
    let (at, all, more) = match &m.tab().show {
        Show::Page(p) => (p.hit, p.hits.len(), false),
        Show::Pdf(p) => {
            let p = p.borrow();
            (p.find.at, p.find.hits.len(), p.progress().is_some())
        }
        Show::Text => {
            let now = m.matched.as_ref().filter(|(id, version, _)| (*id, *version) == (m.tab().id, m.tab().version));
            return now.map(|(.., said)| said.clone());
        }
        _ => return None,
    };
    Some(match (all, more) {
        (0, true) => "Looking…".into(),
        (0, false) => "Not found".into(),
        (_, true) => format!("{} of {all}…", at + 1),
        _ => format!("{} of {all}", at + 1),
    })
}

fn notice(m: &App) -> View {
    let mut bar = line().w_full().pad_x(14.0).pad_y(5.0).fill(parts::CHOSEN).child(
        text(m.notice.clone()).font(TextRole::Callout).wrap(2).tooltip(m.notice.clone()).min_w(0.0).grow(1.0),
    );
    if m.tab().dirty && !m.tab().note {
        bar = bar.child(action("Save as…", SaveAs));
    }
    bar.child(parts::tool(Icon::Close, "Dismiss message", |m: &mut App| m.notice.clear()))
}
/// Where in a very long text the part being edited is.
fn sections(m: &App) -> View {
    let t = m.tab();
    let range = &t.section.bytes;
    let place = format!("Line {}  ·  {}", count(t.section.line as usize + 1), glaze_app::files::size(t.doc.text.len() as u64));
    line()
        .w_full()
        .h(30.0)
        .pad_x(10.0)
        .child(parts::enabled(action("Previous part", Section(false)).tooltip("Ctrl+Page Up"), range.start > 0))
        .child(quiet(place).grow(1.0).text_align(el::TextAlign::Center))
        .child(parts::enabled(action("Next part", Section(true)).tooltip("Ctrl+Page Down"), range.end < t.doc.text.len()))
}

// The document.

fn body(m: &App) -> View {
    let t = m.tab();
    let comparing = m.panel == Some(Panel::Disk) && m.comparison.is_some();
    if (m.closing || !t.writing() || comparing)
        && let Some(e) = &t.edit
    {
        e.hide();
    }
    let whole = |v: View| v.w(0.0).grow(1.0).h_full();
    if comparing && let Some(diff) = &m.comparison {
        return whole(el::text_area("comparison").label("Changes on disk").value(diff.clone()).read_only().family("Consolas").pad(16.0));
    }
    if m.closing {
        return whole(parts::empty(Icon::File, "Keeping what you wrote…", "", None));
    }
    if m.loading > 0 && t.id == 0 && t.doc.path.is_none() {
        return whole(parts::empty(Icon::File, "Opening…", "", None));
    }
    // What is chosen in a table or on a page of a PDF is copied from here.
    let copies = |v: View| {
        v.on_key(|m: &mut App, key, tx| {
            let a = match key {
                _ if !tx.modifiers().ctrl => return Handled::No,
                KeyCode(65) => All,
                KeyCode(67) => Copy,
                _ => return Handled::No,
            };
            m.action(a);
            Handled::Yes
        })
    };
    match &t.show {
        Show::Text => whole(writing(m)),
        Show::Page(p) => page::view(m, t.id, p),
        Show::Grid(g) => whole(copies(grid::view(g))),
        Show::Pdf(p) => copies(pdf::view(m, p)),
        Show::Locked(typed, wrong) => whole(locked(typed, *wrong)),
    }
}
fn locked(typed: &str, wrong: bool) -> View {
    let password = field("password", "Password", typed, |m, s| {
        if let Show::Locked(typed, wrong) = &mut m.current().show {
            *typed = s.into();
            *wrong = false;
        }
    })
    .secure()
    .on_submit(|m, _| m.unlock());
    let ask = col()
        .w(300.0)
        .gap(10.0)
        .child(row().w_full().gap(8.0).child(password).child(main("Open", "unlock", App::unlock).h(32.0)))
        .child(text(if wrong { "That isn’t the password. Try again." } else { " " }).font(TextRole::Footnote).color(parts::DANGER));
    parts::empty(Icon::Lock, "This document has a password", "", Some(ask))
}
fn writing(m: &App) -> View {
    let t = m.tab();
    let size = m.settings.size as f32 * m.zoom as f32 / 100.0;
    let part = &t.doc.text[t.section.bytes.clone()];
    let mut body = row().fill(parts::PAPER).clip();
    if m.settings.numbers && !t.formats() {
        let scale = m.window.scale();
        let lines = t.edit.as_ref().map_or_else(
            || {
                let count = part.lines().take(120).count();
                (0..count).map(|i| (i as isize + 1, ((10.0 + i as f32 * size * 1.25) * scale) as i32)).collect()
            },
            |e| e.lines(m.window.size().1 * scale),
        );
        body = body.child(col().w(52.0).h_full().clip().children(lines.into_iter().map(|(n, y)| {
            text((n + t.section.line).to_string())
                .absolute(0.0, y as f32 / scale)
                .w(46.0)
                .text_align(el::TextAlign::End)
                .text_size(size.min(14.0))
                .color(token::TERTIARY)
        })));
    }
    let edit = if let Some(editor) = t.edit.clone() {
        let (font, size, zoom, wrap) = (m.settings.font.clone(), m.settings.size, m.zoom, m.settings.wrap);
        el::paint(move |frame, r, _| editor.place(r, frame.theme, &font, size, zoom, wrap))
            .windowed()
            .role(Role::MultilineTextInput)
            .label(t.name())
    } else {
        // Without a window of Windows' own there is no editor: show the text's beginning.
        let sample = &part[..part.floor_char_boundary(SAMPLE)];
        let mut field = el::text_area("document").label("Document").focus_ring(false).value(sample.to_owned()).text_size(size).pad(16.0).on_input(|m: &mut App, s| {
            let t = m.current();
            if t.doc.text.len() > SAMPLE {
                return;
            }
            t.doc.text = Arc::new(s.into());
            t.section.bytes = 0..s.len();
            t.changed();
            m.refresh();
        });
        match &*m.settings.font {
            "" if t.formats() => {}
            "" => field = field.family("Consolas"),
            font => field = field.family(font.to_owned()),
        }
        field
    };
    body.child(edit.w(0.0).grow(1.0).h_full())
}

// Under the document.

fn status(m: &App) -> View {
    let t = m.tab();
    let narrow = m.room() < NARROW;
    let (chars, words) = t.count;
    let bar = line().w_full().h(parts::ROW).pad_x(10.0);
    let small = |label: &str, key: &str, tip: &'static str, press: fn(&mut App)| {
        line()
            .key(key.to_owned())
            .h(28.0)
            .pad_x(5.0)
            .radius(6.0)
            .role(Role::Button)
            .label(format!("{tip}: {label}"))
            .tooltip(tip)
            .on_press(press)
            .child(quiet(label.to_owned()))
    };
    let mut said = String::new();
    let mut bar = match &t.show {
        Show::Text => {
            let (line, column) = t.edit.as_ref().map_or((1, 1), |e| e.position());
            let place = format!("Ln {}, Col {column}", count((line + t.section.line) as usize));
            let selected = t.edit.as_ref().map_or(0, |e| e.selected_count());
            said = if selected > 0 {
                format!("{} selected of {}", count(selected), count(chars))
            } else if narrow || t.notepad() {
                counted(chars, "character", "characters")
            } else {
                format!("{}    {}", counted(words, "word", "words"), counted(chars, "character", "characters"))
            };
            bar.child(small(&place, "position", "Go to line", |m| m.action(Line)))
        }
        Show::Page(_) => {
            if words > 0 {
                let time = match words.div_ceil(220) {
                    minutes @ ..90 => format!("{minutes} min"),
                    minutes => format!("{} hours", count((minutes + 30) / 60)),
                };
                said = format!("{}    {time} to read", counted(words, "word", "words"));
            }
            bar
        }
        Show::Grid(g) => {
            said = g.status();
            bar
        }
        Show::Pdf(p) => {
            let p = p.borrow();
            let page = format!("Page {} of {}", p.rows.top() + 1, p.sizes.len());
            if let Some(looked) = p.progress().filter(|_| m.panel == Some(Panel::Find)) {
                said = format!("Reading page {} of {}", looked + 1, p.sizes.len());
            }
            bar.child(small(&page, "position", "Go to page", |m| m.action(Line)))
        }
        Show::Locked(..) => bar,
    };
    if t.kind.reads() {
        let mode = if t.writing() { "Writing" } else { "Reading" };
        let tip = if t.writing() { "Read (Ctrl+E)" } else { "Write (Ctrl+E)" };
        bar = bar.child(parts::chosen(small(mode, "mode", tip, |m| m.action(Read)), t.writing()));
    }
    bar = bar.child(quiet(said.clone()).label(said.clone()).tooltip(said).pad_x(4.0).min_w(0.0).grow(1.0));
    if t.note && !m.window.is_headless() {
        let kept = match (t.saving || t.dirty, &t.doc.path) {
            (true, _) => "Saving…",
            (false, Some(_)) => "Saved",
            _ => "",
        };
        bar = bar.child(quiet(kept).pad_x(8.0));
    }
    if !matches!(t.show, Show::Grid(_) | Show::Locked(..)) {
        let zoom = |by| move |m: &mut App| m.action(Zoom(by));
        bar = bar
            .children((!narrow).then(|| parts::tool(Icon::Remove, "Zoom out (Ctrl+-)", zoom(-10)).size(28.0).color(token::SECONDARY)))
            .child(small(&format!("{}%", m.zoom), "zoom", "Reset zoom", |m| m.action(Zoom(0))))
            .children((!narrow).then(|| parts::tool(Icon::Add, "Zoom in (Ctrl++)", zoom(10)).size(28.0).color(token::SECONDARY)));
    }
    if !t.writing() || t.note {
        return bar.children((m.window.size().0 < 450.0).then(|| more(m)));
    }
    let endings = m.menu == Some(OpenMenu::Endings);
    let ending = small(t.doc.ending.name(), "ending", "Line endings", |m| toggle(m, OpenMenu::Endings)).overlay(endings.then(|| {
        let mut list = menu();
        for ending in [Ending::Crlf, Ending::Lf, Ending::Cr] {
            list = list.item(MenuItem::new(ending.name()).radio(t.doc.ending == ending).on_press(move |m: &mut App| {
                let t = m.current();
                if t.doc.ending != ending {
                    t.doc.ending = ending;
                    t.changed();
                }
            }));
        }
        list.overlay()
    }));
    let encodings = m.menu == Some(OpenMenu::Encoding);
    let encoding = small(t.doc.encoding.name(), "encoding", "Encoding", |m| toggle(m, OpenMenu::Encoding)).overlay(encodings.then(|| {
        let mut list = menu();
        for encoding in Encoding::ALL {
            list = list.item(MenuItem::new(encoding.name()).radio(t.doc.encoding == encoding).on_press(move |m: &mut App| {
                let t = m.current();
                if t.doc.encoding != encoding {
                    t.doc.encoding = encoding;
                    t.doc.unmarked = false;
                    t.changed();
                }
            }));
        }
        list.overlay()
    }));
    bar.child(ending).child(encoding).children((!t.notepad() && m.window.size().0 < 450.0).then(|| more(m)))
}
