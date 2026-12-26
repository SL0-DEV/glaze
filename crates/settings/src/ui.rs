//! What pages are made of: headings, cards of rows, and the control at the end of a row.
use crate::{
    app::{App, Subpage},
    find, pages,
    setting::{Group, Kind, Setting, Value},
};
use glaze_app::{
    glaze_ui::{
        Role, TextRole,
        el::{self, Align, Axis, El, Justify, Overlay, TextAlign, col, icon, row, text, token},
        icons::Icon,
    },
    kit::{AlertDialog, Button, ButtonKind, SearchField, Select, Slider, Switch},
    parts,
};
use glaze_config::programs::Page;
use std::sync::Arc;
use windows::{
    Win32::{
        Foundation::HWND,
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::HSTRING,
};

pub type V = El<App>;
pub type Dialog = Overlay<App>;

/// Below this the sidebar shows only its icons.
const NARROW: f32 = 760.0;
const COLUMN: f32 = 744.0;
const RAIL: f32 = 212.0;
const ICON_RAIL: f32 = 52.0;
/// A page in the sidebar: all of them fit into a window of the usual height.
const LINE: f32 = 34.0;
/// Between a card's edge and what is in it, and between the sheet's edge and the cards.
const INSET: f32 = 16.0;
const MARGIN: f32 = 28.0;
pub const SEARCH: &str = "search";

/// The key of a row's control.
pub fn control(row: &str) -> String {
    format!("set/{row}")
}

/// Opens something the way the Run box does.
pub fn shell_open(owner: HWND, target: &str, arguments: &str) {
    // SAFETY: the strings outlive the call, and the window is this app's own.
    let done = unsafe {
        ShellExecuteW(Some(owner), None, &HSTRING::from(target), &HSTRING::from(arguments), None, SW_SHOWNORMAL)
    };
    if done.0 as usize <= 32 {
        log::warn!("opening {target}: {}", done.0 as usize);
    }
}

/// A window with little room beside the words of a row.
pub fn narrow(app: &App) -> bool {
    app.window.size().0 < NARROW
}

pub fn window(app: &App) -> V {
    let narrow = narrow(app);
    let search = SearchField::new("")
        .placeholder("Find a setting")
        .key(SEARCH)
        .value(app.search.clone())
        .on_input(|app: &mut App, text| app.search = text.into())
        .on_submit(|app: &mut App, _| find::first(app))
        .build()
        .w(if narrow { 180.0 } else { 300.0 });
    let body = row().h_full().child(sidebar(app, narrow)).child(parts::sheet(content(app), true));
    let mut page = parts::page(&app.window, parts::TitleBar::new("Settings").centre(search), body);
    if let Some(ask) = &app.ask {
        let act = ask.act.clone();
        page = page.overlay(
            AlertDialog::new(ask.title.clone(), ask.body.clone(), |app: &mut App| app.ask = None)
                .confirm(ask.yes.clone(), move |app: &mut App| act(app))
                .build(),
        );
    }
    for dialog in pages::dialogs(app) {
        page = page.overlay(dialog);
    }
    page
}

fn sidebar(app: &App, narrow: bool) -> V {
    let wide = if narrow { ICON_RAIL } else { RAIL };
    let mut side = parts::sidebar(wide).min_w(wide).pad(if narrow { 8.0 } else { 10.0 }).gap(1.0);
    for page in Page::ALL {
        let (name, glyph) = (pages::name(page), pages::glyph(page));
        let here = page == app.page && app.search.is_empty() && app.subpage.is_none();
        side = side.child(if narrow {
            parts::chosen(parts::tool(glyph, name, move |app: &mut App| app.go(page)), here).w_full()
        } else {
            parts::place(glyph, name, None, here, move |app: &mut App| app.go(page))
        }.h(LINE));
        let (subpage, icon, press): (_, _, fn(&mut App)) = match page {
            Page::Apps => (Subpage::WindowsApps, Icon::Grid, |app| app.windows_apps(false)),
            Page::Privacy => (Subpage::Security, pages::security::SHIELD, App::security),
            _ => continue,
        };
        let name = subpage.title();
        let here = app.subpage == Some(subpage) && app.search.is_empty();
        side = side.child(if narrow {
            parts::chosen(parts::tool(icon, name, press), here).w_full()
        } else {
            parts::place(icon, name, None, here, press)
        }.h(LINE));
    }
    side
}

fn content(app: &App) -> V {
    let (title, parts) = if app.search.is_empty() {
        (app.title(), pages::view(app))
    } else {
        ("Found", vec![find::results(app)])
    };
    let mut page = col().w_full().max_w(COLUMN).gap(24.0).child(
        text(title).font(TextRole::Title1).color(token::LABEL).role(Role::Heading).level(1),
    );
    if let Some(notice) = &app.notice {
        page = page.child(problem(notice));
    }
    col()
        .key(format!("page/{title}/{}", app.subpage == Some(Subpage::WindowsApps) && app.state.windows.replaced))
        .h_full()
        .scroll(Axis::Vertical)
        .align(Align::Center)
        .pad_x(if narrow(app) { INSET } else { MARGIN })
        .pad_y(24.0)
        .child(page.children(parts))
}

/// What went wrong, where the person is looking.
fn problem(message: &str) -> V {
    row()
        .key("problem")
        .w_full()
        .pad_x(16.0)
        .pad_y(12.0)
        .gap(12.0)
        .align(Align::Center)
        .radius(token::RADIUS_CARD)
        .fill(token::CARD)
        .role(Role::Alert)
        .label(message.to_owned())
        .child(icon(Icon::Warning).size(18.0).color(parts::DANGER))
        .child(text(message.to_owned()).wrap(4).grow(1.0).min_w(0.0).color(token::LABEL))
        .child(parts::tool(Icon::Close, "Dismiss", |app: &mut App| app.notice = None))
}

/// A heading over a card.
pub fn heading(title: &str) -> V {
    text(title.to_owned())
        .font(TextRole::Headline)
        .color(token::SECONDARY)
        .role(Role::Heading)
        .label(title.to_owned())
        .level(2)
}

/// Rows on one card. Nothing without rows.
pub fn group(title: &str, rows: impl IntoIterator<Item = V>) -> Option<V> {
    let mut rows = rows.into_iter();
    let card = col().w_full().pad_y(6.0).radius(token::RADIUS_CARD).fill(token::CARD).clip().child(rows.next()?).children(rows);
    let part = col().w_full().gap(10.0);
    // A page can have several groups without a title, so those go by their place.
    let part = if title.is_empty() { part } else { part.key(format!("group/{title}")).child(row().pad_x(INSET).child(heading(title))) };
    Some(part.child(card))
}

/// One line of a card: what it is, and its control.
pub struct Row {
    key: String,
    label: Arc<str>,
    detail: Arc<str>,
    lead: Option<V>,
    /// Under the line, across the card.
    below: Option<V>,
    /// After the control.
    more: Option<V>,
}
impl Row {
    pub fn new(label: impl Into<Arc<str>>) -> Self {
        let label = label.into();
        Self { key: label.to_string(), label, detail: "".into(), lead: None, below: None, more: None }
    }
    /// For rows whose names can repeat.
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }
    pub fn detail(mut self, detail: impl Into<Arc<str>>) -> Self {
        self.detail = detail.into();
        self
    }
    pub fn icon(self, glyph: Icon) -> Self {
        self.lead(icon(glyph).size(20.0).color(token::SECONDARY))
    }
    pub fn lead(mut self, lead: V) -> Self {
        self.lead = Some(lead);
        self
    }
    pub fn below(mut self, below: V) -> Self {
        self.below = Some(below);
        self
    }

    /// A small tool after the control, such as one that unfolds what is below.
    pub fn more(mut self, tool: V) -> Self {
        self.more = Some(tool);
        self
    }

    /// With the control at its end.
    pub fn end(self, app: &App, control: V) -> V {
        self.build(app, Some(control))
    }
    /// With nothing at its end.
    pub fn plain(self, app: &App) -> V {
        self.build(app, None)
    }
    fn build(self, app: &App, control: Option<V>) -> V {
        let rail = if narrow(app) { ICON_RAIL } else { RAIL };
        let room = (app.window.size().0 - rail - parts::SHEET_GAP - 2.0 * MARGIN).min(COLUMN) - 300.0;
        let wide = (self.label.chars().count() + self.detail.chars().count()) as f32 * 7.5;
        let inline = wide <= room && !self.detail.is_empty();
        let mut words = if inline { row().align(Align::Center).gap(12.0) } else { col().gap(2.0) };
        words = words.grow(1.0).min_w(90.0).child(text(self.label).wrap(2).color(token::LABEL));
        if !self.detail.is_empty() {
            let detail = text(self.detail).font(TextRole::Callout).wrap(4).color(token::SECONDARY);
            words = words.child(if inline { detail.grow(1.0).min_w(0.0) } else { detail });
        }
        let line = row()
            .w_full()
            .min_h(46.0)
            .pad_x(INSET)
            .pad_y(7.0)
            .gap(12.0)
            .align(Align::Center)
            .children(self.lead)
            .child(words)
            .children(control)
            .children(self.more);
        let mut whole = col().key(format!("row/{}", self.key)).w_full().child(line);
        if let Some(below) = self.below {
            whole = whole.child(col().w_full().pad_x(INSET).child(below).child(el::el().h(12.0)));
        }
        if app.found.as_deref() == Some(self.key.as_str()) {
            whole = whole
                .fill(parts::CHOSEN)
                .on_timeout(std::time::Duration::from_secs(3), |app: &mut App| app.found = None);
        }
        whole
    }

    pub fn switch(self, app: &App, on: bool, set: impl Fn(&mut App, bool) + 'static) -> V {
        let switch = Switch::new(self.label.clone(), on).key(control(&self.key)).on_toggle(move |app: &mut App| set(app, !on));
        self.end(app, switch.build())
    }
    /// A slider from 0 to 1, with its value in words when there are any.
    pub fn level(self, app: &App, value: f32, step: f32, shown: &str, set: impl Fn(&mut App, f32) + 'static) -> V {
        let slider = Slider::new(self.label.clone(), value).step(step).key(control(&self.key)).on_change(set).build();
        let mut end = row().gap(12.0).align(Align::Center);
        if !shown.is_empty() {
            end = end.child(
                text(shown.to_owned()).font(TextRole::Callout).w(56.0).text_align(TextAlign::End).color(token::SECONDARY),
            );
        }
        let width = if narrow(app) { 150.0 } else { 210.0 };
        self.end(app, end.child(slider.w(width)))
    }
    pub fn choice(
        self,
        app: &App,
        options: impl IntoIterator<Item = impl Into<Arc<str>>>,
        at: usize,
        set: impl Fn(&mut App, usize) + 'static,
    ) -> V {
        let select = select(app, control(&self.key), self.label.clone(), options, at, set);
        self.end(app, select)
    }
    pub fn button(self, app: &App, label: &str, press: impl Fn(&mut App) + 'static) -> V {
        let button = button(label, press).key(control(&self.key));
        self.end(app, button)
    }
    /// A fact, in text that can be selected and copied.
    pub fn fact(self, app: &App, value: impl Into<Arc<str>>) -> V {
        let most = if narrow(app) { 260.0 } else { 380.0 };
        let value = text(value).wrap(3).max_w(most).text_align(TextAlign::End).color(token::SECONDARY).selectable();
        self.end(app, value)
    }
    /// The whole row leads somewhere.
    pub fn link(self, app: &App, glyph: Icon, press: impl Fn(&mut App) + 'static) -> V {
        let (key, label) = (control(&self.key), self.label.clone());
        self.end(app, icon(glyph).size(16.0).color(token::TERTIARY)).role(Role::Button).label(label).key(key).on_press(press)
    }
}

/// A menu button that shows one of a few.
pub fn select(
    app: &App,
    key: String,
    label: impl Into<Arc<str>>,
    options: impl IntoIterator<Item = impl Into<Arc<str>>>,
    at: usize,
    set: impl Fn(&mut App, usize) + 'static,
) -> V {
    let own = key.clone();
    Select::new(
        label,
        options,
        at,
        app.open.as_ref() == Some(&key),
        move |app: &mut App, open| app.open = open.then(|| own.clone()),
        move |app: &mut App, at| {
            app.open = None;
            set(app, at);
        },
    )
    .key(key)
    .build()
}

pub fn button(label: &str, press: impl Fn(&mut App) + 'static) -> V {
    Button::new(label.to_owned()).kind(ButtonKind::Gray).on_press(press).build()
}
pub fn main_button(label: &str, press: impl Fn(&mut App) + 'static) -> V {
    Button::new(label.to_owned()).on_press(press).build()
}
pub fn buttons(all: impl IntoIterator<Item = V>) -> V {
    row().gap(8.0).align(Align::Center).children(all)
}
/// A quiet line of text on a page.
pub fn note(words: impl Into<Arc<str>>) -> V {
    row().w_full().pad_x(INSET).child(text(words).font(TextRole::Callout).wrap(4).min_w(0.0).grow(1.0).color(token::SECONDARY))
}
/// In the place of a card whose contents are still being read.
pub fn waiting(words: &str) -> V {
    row()
        .w_full()
        .h(58.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .radius(token::RADIUS_CARD)
        .fill(token::CARD)
        .child(text(words.to_owned()).color(token::SECONDARY))
}

/// To the page of Windows' own Settings that alone can do something.
pub fn windows(app: &App, label: &str, detail: &str, page: &'static str) -> V {
    Row::new(label.to_owned()).detail(detail.to_owned()).link(app, Icon::External, move |app| app.windows_page(page))
}

/// A row with a long list behind it: typing finds the few that show, `found` picks one.
pub fn finder(
    app: &App,
    label: &'static str,
    now: &str,
    open: &str,
    hint: &str,
    all: &[(String, String)],
    pick: fn(&mut App, &str),
) -> Vec<V> {
    let key = control(label);
    let row = Row::new(label).detail(now.to_owned());
    if app.open.as_ref() != Some(&key) {
        return vec![row.button(app, open, move |app| {
            app.typed.clear();
            app.window.focus(key.clone());
            app.open = Some(key.clone());
        })];
    }
    let field = SearchField::new("")
        .placeholder(hint.to_owned())
        .key(key)
        .value(app.typed.clone())
        .on_input(|app: &mut App, text| app.typed = text.into())
        .build()
        .w(230.0);
    let mut rows = vec![row.end(app, buttons([field, button("Done", |app| app.open = None)]))];
    let asked = app.typed.trim().to_lowercase();
    if asked.is_empty() {
        return rows;
    }
    let found = all.iter().filter(|(id, name)| name.to_lowercase().contains(&asked) || id.eq_ignore_ascii_case(&asked));
    rows.extend(found.take(8).map(|(id, name)| {
        let id = id.clone();
        Row::new(name.clone()).key(format!("{label}/{id}")).link(app, Icon::ChevronRight, move |app| {
            app.open = None;
            pick(app, &id);
        })
    }));
    if rows.len() == 1 {
        rows.push(Row::new("Nothing is called that").key(format!("{label}/none")).plain(app));
    }
    rows
}

/// A setting's row, once it is read and only on a PC that has it.
pub fn line(app: &App, setting: &'static Setting) -> Option<V> {
    let line = Row::new(setting.label).detail(setting.detail);
    Some(match (setting.kind, *app.values.get(setting.id)?) {
        (_, Value::On(on)) => line.switch(app, on, move |app, on| app.set(setting, Value::On(on))),
        (Kind::Level(_, _, steps), Value::Level(level)) => {
            line.level(app, level, 1.0 / steps as f32, "", move |app, level| app.set(setting, Value::Level(level)))
        }
        (Kind::Choice(options, ..), Value::Choice(at)) => {
            line.choice(app, options.iter().copied(), at, move |app, at| app.set(setting, Value::Choice(at)))
        }
        _ => return None,
    })
}

/// A page's settings as cards, in their order.
pub fn groups(app: &App, groups: &'static [Group]) -> impl Iterator<Item = V> {
    groups.iter().filter_map(|part| group(part.title, part.settings.iter().filter_map(|setting| line(app, setting))))
}
