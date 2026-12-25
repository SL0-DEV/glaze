//! The standalone Studio frame: sidebar, fixed band, interactive stage and docked inspector.
//! All editors are the shared panel pages. Navigation and stage zoom never edit documents.

use crate::panel::tokens::radius;
use glaze_ui::controls::{Align, Behavior, Font, Glyph, ScrollArea, Target, key};
use glaze_ui::{Chrome, DisplayList, Rect, Role};
use serde_json::Value;

use crate::actions::{Action, Bar};
use crate::app::{App, Overlay};
use crate::docs::DocId;
use crate::panel::{Command, Page};
use crate::theme::glyph;
use crate::ui::B;

// Placement replaces /window on close; frame preferences also survive older placement writers.
const SIDEBAR_SETTING: &str = "/frame/sidebar_collapsed";
pub const INSPECTOR_SETTING: &str = "/frame/inspector_width";
/// The sidebar with words beside its icons, and narrow, with small ones under them.
const SIDEBAR: f32 = 208.0;
const RAIL: f32 = 80.0;
/// The tab strip's height under the page bar, in DIPs.
const TAB_STRIP: f32 = 44.0;
const COLLAPSE_TIME: std::time::Duration = std::time::Duration::from_millis(160);

#[derive(Debug, Default)]
pub struct State {
    sidebar: Option<Transition>,
    pub inspector_drag: Option<f32>,
    /// The place that was open before Settings; its sidebar and Back lead there.
    pub place: std::cell::Cell<Page>,
}

#[derive(Debug)]
struct Transition {
    start: std::time::Instant,
    from: f32,
    to: f32,
}

fn collapsed(app: &App) -> bool {
    app.get(DocId::Studio, SIDEBAR_SETTING)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Zero while a wallpaper is edited: the canvas has the room, and Back leads out.
fn sidebar_width(app: &App) -> f32 {
    if crate::builder::is_page(crate::panel::current_page(app)) {
        return 0.0;
    }
    if (app.size.0 as f32) < app.px(1100.0) {
        return RAIL;
    }
    if let Some(animation) = app.panel.as_ref().and_then(|s| s.window.sidebar.as_ref()) {
        let t = (animation.start.elapsed().as_secs_f32() / COLLAPSE_TIME.as_secs_f32()).min(1.0);
        return animation.from + (animation.to - animation.from) * (1.0 - (1.0 - t).powi(3));
    }
    if collapsed(app) { RAIL } else { SIDEBAR }
}

pub fn toggle_sidebar(app: &mut App) {
    let from = sidebar_width(app);
    let collapse = !collapsed(app);
    app.apply(
        "Sidebar",
        vec![crate::docs::Op {
            doc: DocId::Studio,
            path: SIDEBAR_SETTING.into(),
            value: Some(serde_json::json!(collapse)),
        }],
    );
    if collapsed(app) != collapse {
        return;
    }
    let animate = !app.fixture
        && app
            .get(DocId::Bars, "/animation/reduceMotion")
            .and_then(Value::as_str)
            != Some("always");
    app.panel.as_mut().unwrap().window.sidebar = animate.then(|| Transition {
        start: std::time::Instant::now(),
        from,
        to: if collapse { RAIL } else { SIDEBAR },
    });
    app.dirty = true;
}

pub fn animation_deadline(app: &App) -> Option<std::time::Instant> {
    if let Some(at) = crate::editing::plugins::pairing::deadline(app) { return Some(at); }
    if let Some(at) = crate::panel::first_run::deadline(app) {
        return Some(at);
    }
    let animation = app.panel.as_ref()?.window.sidebar.as_ref()?;
    Some(
        (std::time::Instant::now() + std::time::Duration::from_millis(16))
            .min(animation.start + COLLAPSE_TIME),
    )
}

pub fn tick(app: &mut App) {
    crate::editing::plugins::pairing::tick(app);
    crate::panel::first_run::tick(app);
    if let Some(state) = app.panel.as_mut()
        && let Some(animation) = &state.window.sidebar
    {
        if animation.start.elapsed() >= COLLAPSE_TIME {
            state.window.sidebar = None;
        }
        app.dirty = true;
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Regions {
    pub sidebar: Rect,
    pub main: Rect,
    pub bar: Rect,
    pub body: Rect,
    pub stage: Option<Rect>,
    pub inspector: Option<Rect>,
    pub rail: bool,
}

/// Pages with a live interactive workbench canvas beside the right inspector.
pub fn has_stage(page: Page) -> bool {
    matches!(
        page,
        Page::Root
            | Page::Look
            | Page::Windows
            | Page::Widgets
            | Page::Widget
            | Page::Bars
            | Page::Top
            | Page::Dock
            | Page::BarDesign
            | Page::Module
            | Page::AddModule
            | Page::Panels
            | Page::BarPanel
            | Page::Create
            | Page::Effects
            | Page::Shader
    )
}

/// Spatial desktop pages that also offer direct on-desktop arrangement mode.
pub fn on_desktop(page: Page) -> bool {
    matches!(
        page,
        Page::Widgets | Page::Widget | Page::Bars | Page::Top | Page::Dock | Page::Module
    )
}

/// Settings pages share one column, and the sidebar lists them instead of the places.
pub fn is_settings(page: Page) -> bool {
    settings_group(page).is_some()
}

/// How wide a page's column may grow: rows stay close to their values, and wide pages
/// (master-detail, theme cards, the start of a new wallpaper) take the whole width.
fn reading_width(app: &App, page: Page) -> f32 {
    if wide(page) || page == Page::Themes || page == Page::Create && crate::builder::starting(app) {
        f32::MAX
    } else if is_settings(page) {
        app.px(760.0)
    } else {
        app.px(920.0)
    }
}

/// Where a page's column sits in `area` (x and width): settings in the middle, so every one of
/// their pages lines up; other reading pages only once the window is wide.
pub fn column(app: &App, area: Rect, page: Page) -> (f32, f32) {
    let settings = is_settings(page);
    let pad = if settings { app.px(24.0) } else { app.px(16.0) };
    let room = (area.width() - pad * 2.0).max(1.0);
    let width = room.min(reading_width(app, page));
    let spare = if settings || !has_stage(page) && area.width() > app.px(1200.0) {
        ((room - width) / 2.0).round()
    } else {
        0.0
    };
    (area.left + pad + spare, width)
}

/// Master-detail pages: list or grid at left, selected item's details pane at right.
fn wide(page: Page) -> bool {
    matches!(page, Page::Wallpapers | Page::Connections)
}

/// The details pane beside a master-detail page's list or grid.
pub fn detail_width(app: &App, area: Rect) -> f32 {
    (area.width() * 0.36).clamp(app.px(340.0), app.px(480.0))
}

pub fn inspector_width(app: &App) -> f32 {
    // Keep the inspector crisp and scannable so the live stage gets generous workspace room.
    let default = (app.size.0 as f32 / app.scale * 0.30).clamp(340.0, 440.0);
    let width = app.panel.as_ref().and_then(|s| s.window.inspector_drag)
        .or_else(|| app.get(DocId::Studio, INSPECTOR_SETTING).and_then(Value::as_f64).map(|v| v as f32))
        .filter(|width| width.is_finite()).unwrap_or(default);
    let max = (app.size.0 as f32 / app.scale - sidebar_width(app) - 360.0).clamp(300.0, 720.0);
    app.px(width.clamp(300.0, max))
}

pub fn regions(app: &App) -> Regions {
    let (w, h) = (app.size.0 as f32, app.size.1 as f32);
    let side = app.px(sidebar_width(app));
    let rail = side < app.px(180.0);
    let main = Rect::new(side, 0.0, w - side, h);
    let bar = Rect::new(side, 0.0, main.width(), app.px(48.0));
    let page = crate::panel::current_page(app);
    let strip = tabs(page).map_or(0.0, |_| app.px(TAB_STRIP));
    let body = Rect::new(side, bar.bottom + strip, main.width(), h - bar.bottom - strip);
    let staged = has_stage(page) && !(crate::builder::is_page(page) && crate::builder::starting(app));
    let inspector = staged.then(|| {
        Rect::new(
            main.right - inspector_width(app),
            body.top,
            inspector_width(app),
            body.height(),
        )
    });
    let stage = inspector.map(|inspector| {
        Rect::new(
            side + app.px(18.0),
            body.top + app.px(16.0),
            inspector.left - side - app.px(36.0),
            body.height() - app.px(32.0),
        )
    });
    Regions {
        sidebar: Rect::new(0.0, 0.0, side, h),
        main,
        bar,
        body,
        stage,
        inspector,
        rail,
    }
}

/// The page host: a responsive right inspector, or a full-width reading/master-detail area.
pub fn content_regions(app: &App) -> (Rect, Option<Rect>) {
    let r = regions(app);
    let page = crate::panel::current_page(app);
    let content = r.inspector.unwrap_or_else(|| {
        if is_settings(page) {
            r.body
        } else {
            let width = r.body.width() - app.px(32.0);
            Rect::new(
                r.body.left + app.px(16.0),
                r.body.top + app.px(12.0),
                width,
                r.body.height() - app.px(12.0),
            )
        }
    });
    (content, r.stage)
}

pub struct Built {
    pub list: DisplayList,
    pub semantics: Vec<(glaze_ui::HitId, glaze_ui::Semantics)>,
    pub targets: Vec<Target<Action>>,
    pub scrolls: Vec<ScrollArea>,
    pub chrome: Vec<(Rect, Chrome)>,
    pub regions: Vec<Rect>,
    pub overlay_from: usize,
}

pub fn build(app: &App, ui: &mut glaze_ui::Ui) -> Built {
    let page = crate::panel::prepare_page(app);
    if page == Page::FirstRun && matches!(app.overlay, Some(Overlay::FirstRun { .. })) {
        return onboarding(app, ui);
    }
    let settings = is_settings(page);
    if !settings {
        app.panel.as_ref().unwrap().window.place.set(nav_place(app));
    }
    let r = regions(app);
    let (host, _) = content_regions(app);
    let p = crate::panel::palette_for(app);
    let ty = app.theme.ty.clone();
    let mut b = crate::ui::builder(&mut ui.text, &p, &ty, app.scale, &app.input);
    b.fill(
        Rect::new(0.0, 0.0, app.size.0 as f32, app.size.1 as f32),
        0.0,
        app.frost.unwrap_or(p.chrome),
    );
    let workspace = if app.frost.is_some() { crate::panel::tokens::lift(p.dark) } else { p.bg };
    b.fill(r.main, 0.0, workspace);
    // Crisp 1px structural divider between sidebar and main workspace.
    let has_sidebar = r.sidebar.width() > 0.0;
    if has_sidebar {
        b.vline(r.sidebar.right - 1.0, 0.0, r.sidebar.bottom, p.line);
        sidebar(app, &mut b, r);
    }
    let mut chrome = vec![
        (r.bar, Chrome::Caption),
        (
            Rect::new(0.0, 0.0, r.sidebar.width(), app.px(48.0)),
            Chrome::Caption,
        ),
    ];
    page_bar(app, &mut b, r, &mut chrome);
    if let Some((list, open)) = tabs(page) {
        let start = if settings { column(app, host, page).0 } else { r.bar.left + app.px(16.0) };
        tab_strip(
            &mut b,
            Rect::new(r.bar.left, r.bar.bottom, r.bar.width(), r.body.top - r.bar.bottom),
            start,
            list,
            open,
        );
    } else {
        b.hline(r.bar.left, r.bar.right, r.bar.bottom - 1.0, p.line);
    }
    let mut focus_regions = vec![r.sidebar, r.bar];
    if let Some(viewport) = r.stage {
        let before = b.targets.len();
        let stage_key = key("window-stage");
        // Allow the stage's outermost controls to paint their keyboard rings into the gutter.
        let margin = b.px(6.0);
        b.scroll(stage_key, viewport.inflate(margin), app.nav.scroll(stage_key), Action::None, |b, top| {
            let shifted = Rect::new(
                viewport.left,
                top + margin,
                viewport.width(),
                viewport.height(),
            );
            crate::panel::workbench::stage(app, b, shifted, page) + margin
        });
        if b.targets.len() > before {
            focus_regions.push(viewport);
        }
    }
    if let Some(inspector) = r.inspector {
        b.vline(inspector.left, inspector.top, inspector.bottom, p.line);
    }
    if wide(page) {
        // Master-detail split: list/grid on the left, live details pane on the right.
        let detail = detail_width(app, host);
        let list = Rect::new(
            host.left,
            host.top,
            (host.width() - detail - b.px(16.0)).max(1.0),
            host.height(),
        );
        crate::panel::content(app, &mut b, list, page);
        let pane = Rect::new(
            list.right + b.px(16.0),
            host.top + b.px(8.0),
            detail,
            (host.height() - b.px(24.0)).max(1.0),
        );
        let detail_page = if page == Page::Connections {
            Page::Connection
        } else {
            Page::Wallpaper
        };
        crate::panel::pane(app, &mut b, pane, detail_page);
    } else {
        crate::panel::content(app, &mut b, host, page);
    }
    if let Some(inspector) = r.inspector {
        let handle = Rect::new(inspector.left - b.px(4.0), inspector.top, b.px(8.0), inspector.height());
        let k = key("inspector-resize");
        if b.hovered(k) || app.panel.as_ref().unwrap().window.inspector_drag.is_some() {
            b.fill(
                Rect::new(inspector.left, inspector.top, b.px(2.0), inspector.height()),
                0.0,
                p.edge,
            );
        }
        b.hit(k, handle, Role::Button, "Resize inspector", Action::Panel(Command::ResizeInspector), Behavior::Drag);
    }
    focus_regions.push(host);
    crate::panel::pages::toast(
        app,
        &mut b,
        if r.inspector.is_some() { host } else { r.body },
    );
    if app.overlay.is_none() {
        crate::panel::color_card::draw(app, &mut b, Rect::new(0.0, 0.0, app.size.0 as f32, app.size.1 as f32));
    }
    let overlay_from = if matches!(
        app.overlay,
        Some(Overlay::PluginConsent | Overlay::PluginUninstall(_))
    ) {
        b.targets.len()
    } else if app.overlay.is_some() {
        0
    } else {
        usize::MAX
    };
    match &app.overlay {
        Some(Overlay::T3Pair) => {
            chrome.clear();
            crate::editing::plugins::pairing::draw(app, &mut b);
        }
        Some(Overlay::PluginConsent) => crate::editing::plugins::consent(app, &mut b),
        Some(Overlay::PluginUninstall(id)) => {
            crate::editing::plugins::uninstall_sheet(app, &mut b, id)
        }
        _ => {}
    }
    if r.rail && has_sidebar && app.overlay.is_none() { sidebar_tooltip(app, &mut b, r); }
    crate::panel::choosers::finish(app);
    Built {
        list: b.list,
        semantics: b.semantics,
        targets: b.targets,
        scrolls: b.scrolls,
        chrome,
        regions: focus_regions,
        overlay_from,
    }
}

/// First run takes the whole screen: Studio is placed over the main display (main.rs) and the
/// onboarding draws edge to edge, always dark, like Windows' own setup.
fn onboarding(app: &App, ui: &mut glaze_ui::Ui) -> Built {
    let full = Rect::new(0.0, 0.0, app.size.0 as f32, app.size.1 as f32);
    let p = crate::panel::tokens::palette(true);
    let ty = app.theme.ty.clone();
    let mut b = crate::ui::builder(&mut ui.text, &p, &ty, app.scale, &app.input);
    crate::panel::first_run::fullscreen(app, &mut b, full);
    crate::panel::pages::toast(app, &mut b, full);
    crate::panel::choosers::finish(app);
    Built {
        list: b.list,
        semantics: b.semantics,
        targets: b.targets,
        scrolls: b.scrolls,
        chrome: Vec::new(),
        regions: vec![full],
        overlay_from: 0,
    }
}

const PLACES: [Page; 7] = [
    Page::Root,
    Page::Themes,
    Page::Wallpapers,
    Page::Look,
    Page::Widgets,
    Page::Bars,
    Page::Connections,
];

/// Settings in the sidebar: a name (and a short one for the narrow sidebar), an icon and its
/// pages. Several pages are tabs.
struct Group {
    name: &'static str,
    short: &'static str,
    glyph: Glyph,
    pages: &'static [(Page, &'static str)],
}

const SETTINGS: [Group; 7] = [
    Group { name: "General", short: "General", glyph: glyph::SLIDERS, pages: &[(Page::General, "General"), (Page::Time, "Time & calendar")] },
    Group { name: "Desktop", short: "Desktop", glyph: glyph::DESKTOP, pages: &[(Page::DesktopMenu, "Right-click menu"), (Page::Arrange, "Moving windows"), (Page::Extras, "Extras")] },
    Group { name: "Apps", short: "Apps", glyph: glyph::WIDGETS, pages: &[(Page::Replace, "In place of Windows"), (Page::Files, "Files & search"), (Page::Capture, "Capture")] },
    Group { name: "Performance", short: "Performance", glyph: glyph::GAUGE, pages: &[(Page::Performance, "Performance")] },
    Group { name: "AI & agents", short: "AI & agents", glyph: glyph::SHADER, pages: &[(Page::Assistant, "AI & agents")] },
    Group { name: "Privacy & backup", short: "Privacy", glyph: glyph::EYE, pages: &[(Page::Privacy, "Privacy"), (Page::Backup, "Backup")] },
    Group { name: "Help", short: "Help", glyph: glyph::INFO, pages: &[(Page::Troubleshoot, "Troubleshoot"), (Page::Keyboard, "Shortcuts"), (Page::About, "About")] },
];

/// The group a settings page is in; the list itself counts as the first.
fn settings_group(page: Page) -> Option<&'static Group> {
    if page == Page::Settings { return Some(&SETTINGS[0]); }
    SETTINGS.iter().find(|group| group.pages.iter().any(|(tab, _)| *tab == page))
}

fn window_title(page: Page) -> &'static str {
    match page {
        Page::Root => "Your desktop",
        Page::Wallpapers => "Wallpapers",
        _ => page.title(),
    }
}

fn page_glyph(page: Page) -> Glyph {
    match page {
        Page::Root => glyph::MONITOR,
        Page::Themes => glyph::THEMES,
        Page::Wallpapers => glyph::WALLPAPERS,
        Page::Look | Page::Windows => glyph::LOOK,
        Page::Widgets => glyph::WIDGETS,
        Page::Bars => glyph::BARS,
        Page::Connections => glyph::INTEGRATIONS,
        _ => glyph::SETTINGS,
    }
}

fn sidebar(app: &App, b: &mut B, r: Regions) {
    let p = *b.p;
    let pad = b.px(if r.rail { 6.0 } else { 12.0 });
    let x = pad;
    let width = r.sidebar.width() - 2.0 * pad;
    let mark = Rect::new(
        if r.rail { x + (width - b.px(20.0)) / 2.0 } else { x + b.px(4.0) },
        b.px(14.0),
        b.px(20.0),
        b.px(20.0),
    );
    b.fill(mark, b.px(radius::SMALL), p.solid);
    b.icon(mark, glyph::WALLPAPERS, 12.0, p.on_solid);
    if !r.rail {
        let font = b.font(Font::Strong);
        // Larger text grows down from its top, so it starts higher to stay beside the icon.
        b.text_at(mark.right + b.px(8.0), b.px(14.0 - 10.0 * (b.t.text_scale - 1.0)), "Studio", &font, p.ink1);
    }
    let search = Rect::new(x, b.px(52.0), width, b.px(32.0));
    b.fill(search, b.control_radius(search), p.panel);
    b.stroke(search, b.control_radius(search), b.px(1.0), p.line);
    b.icon(
        if r.rail { search } else { Rect::new(x + b.px(8.0), search.top, b.px(20.0), search.height()) },
        glyph::SEARCH,
        15.0,
        p.ink3,
    );
    if !r.rail {
        let font = b.font(Font::Body);
        b.text_in(
            Rect::new(
                x + b.px(34.0),
                search.top,
                width - b.px(96.0),
                search.height(),
            ),
            "Search",
            &font,
            p.ink3,
            Align::Start,
        );
        b.keys(
            search.right - b.px(58.0 + 18.0 * (b.t.text_scale - 1.0)),
            search.top + b.px(6.0),
            &["Ctrl", "K"],
        );
    }
    b.hit(
        key("sidebar-search"),
        search,
        Role::Button,
        "Search everything (Ctrl+K)",
        Action::Panel(Command::Open(Page::Search)),
        Behavior::Click,
    );
    b.focus_ring(key("sidebar-search"), search, b.control_radius(search));
    let status_height = b.px(if r.rail { 46.0 } else { 34.0 * b.t.text_scale + 12.0 });
    let status = Rect::new(x, r.sidebar.bottom - status_height - b.px(12.0), width, status_height);
    let nav = Rect::new(x, b.px(96.0), width, status.top - b.px(108.0));
    let nav_key = key("window-sidebar-links");
    b.scroll(
        nav_key,
        nav,
        app.nav.scroll(nav_key),
        Action::None,
        |b, top| {
            let row_height = if r.rail { b.px(30.0 + 18.0 * b.t.text_scale) } else { b.px(32.0 * b.t.text_scale) };
            let step = row_height + b.px(2.0);
            let mut y = top;
            let mut item = |b: &mut B, item: NavItem| {
                nav_item(b, Rect::new(x, y, width, row_height), item, r.rail);
                y += step;
            };
            let line = |b: &mut B, y: f32| b.hline(x + b.px(4.0), x + width - b.px(4.0), y, p.line);
            let page = crate::panel::current_page(app);
            // Settings takes the sidebar over; its first row leads back out.
            if let Some(open) = settings_group(page) {
                let place = app.panel.as_ref().unwrap().window.place.get();
                item(b, NavItem {
                    key: key("settings-back"), glyph: glyph::CHEVRON_LEFT, name: &format!("Back to {}", window_title(place)), short: "Back",
                    current: None, action: Action::Panel(Command::Open(place)),
                });
                y += b.px(8.0);
                line(b, y - b.px(5.0));
                for group in &SETTINGS {
                    let first = group.pages[0].0;
                    nav_item(b, Rect::new(x, y, width, row_height), NavItem {
                        key: key(("nav-page", first)), glyph: group.glyph, name: group.name, short: group.short,
                        current: Some(group.name == open.name), action: Action::Panel(Command::Open(first)),
                    }, r.rail);
                    y += step;
                }
                return y;
            }
            let active = nav_place(app);
            let place = |page: Page| NavItem {
                key: key(("nav-page", page)), glyph: page_glyph(page), name: window_title(page),
                short: if page == Page::Root { "Desktop" } else { window_title(page) },
                current: Some(page == active), action: Action::Panel(Command::Open(page)),
            };
            for page in PLACES {
                item(b, place(page));
            }
            y += b.px(8.0);
            line(b, y - b.px(5.0));
            nav_item(b, Rect::new(x, y, width, row_height), place(Page::Settings), r.rail);
            y + step
        },
    );
    status_block(app, b, status, r.rail);
}

fn nav_place(app: &App) -> Page {
    let mut active = crate::panel::current_page(app);
    if active == Page::Windows {
        active = Page::Look;
    }
    while !PLACES.contains(&active) {
        active = active.parent().unwrap_or(Page::Root);
    }
    active
}

/// Whether a page is one of a set of tabs (the tab names it).
pub fn tabbed(page: Page) -> bool {
    tabs(page).is_some()
}

/// Sibling pages shown as tabs under the page bar, and the one that is open.
fn tabs(page: Page) -> Option<(&'static [(Page, &'static str)], Page)> {
    const LOOK_TABS: [(Page, &str); 2] = [(Page::Look, "Desktop"), (Page::Windows, "Windows")];
    if matches!(page, Page::Look | Page::Windows) {
        return Some((&LOOK_TABS, page));
    }
    let group = settings_group(page).filter(|group| group.pages.len() > 1)?;
    Some((group.pages, page))
}

/// The tab strip under the page bar (Look: Desktop | Windows, and most of Settings).
fn tab_strip(b: &mut B, rect: Rect, start: f32, tabs: &[(Page, &str)], open: Page) {
    let font = b.font(Font::Body);
    let mut x = start;
    let h = b.px(30.0);
    let y = rect.top + (rect.height() - h) / 2.0;
    let rad = b.px(radius::CONTROL);
    for (page, label) in tabs {
        let w = b.measure(label, &font).0 + b.px(24.0);
        let r = Rect::new(x, y, w, h);
        let k = key(("page-tab", *page));
        let on = *page == open;
        if on {
            b.fill(r, rad, b.p.selected);
            b.stroke(r, rad, b.px(1.0), b.p.edge);
        } else {
            b.wash(k, r, rad);
        }
        let style = crate::panel::controls::font(b, 13.0, if on { 600 } else { 500 });
        b.text_in(r, label, &style, if on || b.hovered(k) { b.p.ink1 } else { b.p.ink3 }, Align::Center);
        b.hit_checked(k, r, Role::Tab, label, Some(on), Action::Panel(Command::Open(*page)), Behavior::Click);
        b.focus_ring(k, r, rad);
        x = r.right + b.px(6.0);
    }
    b.hline(rect.left, rect.right, rect.bottom - 1.0, b.p.line);
}

struct NavItem<'a> {
    key: glaze_ui::controls::Key,
    glyph: Glyph,
    name: &'a str,
    /// The name under the icon in the narrow sidebar, and beside it when text is large.
    short: &'a str,
    /// None for a row that only leads somewhere.
    current: Option<bool>,
    action: Action,
}

fn nav_item(b: &mut B, rect: Rect, item: NavItem, rail: bool) {
    let p = *b.p;
    let current = item.current == Some(true);
    let k = item.key;
    let radius = b.control_radius(rect);
    if current {
        b.fill(rect, radius, p.selected);
        if !rail {
            b.fill(
                Rect::new(rect.left, rect.top + b.px(7.0), b.px(3.0), rect.height() - b.px(14.0)),
                b.px(1.5),
                p.solid,
            );
        }
    } else {
        b.wash(k, rect, radius);
    }
    let lit = current || b.hovered(k);
    let icon_ink = if lit { p.ink1 } else { p.ink3 };
    let ink = if lit { p.ink1 } else { p.ink2 };
    let weight = if current { 600 } else { 500 };
    if rail {
        b.icon(Rect::new(rect.left, rect.top + b.px(6.0), rect.width(), b.px(20.0)), item.glyph, 16.0, icon_ink);
        let font = crate::panel::controls::font(b, 10.5, weight);
        b.text_in(Rect::new(rect.left, rect.top + b.px(27.0), rect.width(), rect.height() - b.px(31.0)), item.short, &font, ink, Align::Center);
    } else {
        b.icon(Rect::new(rect.left + b.px(10.0), rect.top, b.px(16.0), rect.height()), item.glyph, 15.0, icon_ink);
        let font = crate::panel::controls::font(b, 13.0, weight);
        let room = rect.width() - b.px(38.0);
        let name = if b.measure(item.name, &font).0 > room { item.short } else { item.name };
        b.text_in(Rect::new(rect.left + b.px(36.0), rect.top, room, rect.height()), name, &font, ink, Align::Start);
    }
    let role = if item.current.is_some() { Role::Tab } else { Role::Button };
    b.hit_checked(k, rect, role, item.name, item.current, item.action, Behavior::Click);
    b.focus_ring(k, rect, radius);
}

fn sidebar_tooltip(app: &App, b: &mut B, r: Regions) {
    let Some((index, target)) = app
        .input
        .hover
        .and_then(|k| b.targets.iter().enumerate().find(|(_, t)| t.key == k))
    else {
        return;
    };
    // The places have their names under the icons.
    let named = matches!(&target.action, Action::Panel(Command::Open(page)) if *page != Page::Search);
    if named || target.rect.right > r.sidebar.right || target.rect.top < b.px(48.0) {
        return;
    }
    let Some(label) = b
        .list
        .hits
        .iter()
        .find(|h| h.id == index as u32 + 1)
        .map(|h| h.label.to_string())
    else {
        return;
    };
    let top = target.rect.top;
    let font = b.font(Font::Caption);
    let width = b.measure(&label, &font).0 + b.px(20.0);
    let rect = Rect::new(r.sidebar.right + b.px(8.0), top, width, b.px(30.0));
    b.fill(rect, b.px(radius::CONTROL), b.p.fill);
    b.stroke(rect, b.px(radius::CONTROL), b.px(1.0), b.p.line);
    b.text_in(rect, &label, &font, b.p.ink1, Align::Center);
}

/// The sidebar's foot: what's playing, or what needs attention, with its one action.
fn status_block(app: &App, b: &mut B, rect: Rect, rail: bool) {
    let p = *b.p;
    let health = crate::panel::pages::health(app);
    let wallpaper = app
        .library
        .active()
        .map_or("No wallpaper", |i| app.library.items[i].name.as_str());
    b.fill(rect, b.px(radius::MEDIUM), if health.attention { p.selected } else { p.panel });
    let border = match health.state {
        "Playing" => p.line,
        "Paused" => crate::panel::tokens::status_warn(p.dark).with_alpha(0.6),
        _ => crate::panel::tokens::status_err(p.dark).with_alpha(0.7),
    };
    b.stroke(rect, b.px(radius::MEDIUM), b.px(1.0), border);
    let button_rect = Rect::new(
        rect.right - b.px(34.0),
        rect.top + (rect.height() - b.px(28.0)) / 2.0,
        b.px(28.0),
        b.px(28.0),
    );
    if !rail {
        let dot_size = b.px(8.0);
        let dot_rect = Rect::new(
            rect.left + b.px(12.0),
            rect.top + (rect.height() - dot_size) / 2.0,
            dot_size,
            dot_size,
        );
        let dot_color = match health.state {
            "Playing" => crate::panel::tokens::status_ok(p.dark),
            "Paused" => crate::panel::tokens::status_warn(p.dark),
            _ => crate::panel::tokens::status_err(p.dark),
        };
        b.fill(dot_rect, dot_size / 2.0, dot_color);
        let strong = b.font(Font::Heading);
        let caption = b.font(Font::Caption);
        let tw = button_rect.left - rect.left - b.px(34.0);
        b.text_in(
            Rect::new(rect.left + b.px(30.0), rect.top + b.px(6.0), tw, b.px(18.0 * b.t.text_scale)),
            health.state,
            &strong,
            p.ink1,
            Align::Start,
        );
        b.text_in(
            Rect::new(
                rect.left + b.px(30.0),
                rect.top + b.px(6.0 + 18.0 * b.t.text_scale),
                tw,
                b.px(16.0 * b.t.text_scale),
            ),
            if health.attention && health.state != "Paused" { health.label } else { wallpaper },
            &caption,
            p.ink3,
            Align::Start,
        );
    }
    let button_rect = if rail {
        Rect::new(
            rect.left + (rect.width() - b.px(28.0)) / 2.0,
            button_rect.top,
            b.px(28.0),
            b.px(28.0),
        )
    } else {
        button_rect
    };
    let icon = match health.action {
        Action::Restart(_) => glyph::RESET,
        Action::Pause if !health.attention => glyph::PAUSE,
        _ => glyph::PLAY,
    };
    b.icon_button(key("status-action"), button_rect, icon, health.label, false, true, health.action);
}

fn parent(app: &App, page: Page) -> Option<Page> {
    match page {
        Page::Windows => Some(Page::Look),
        // The sidebar already says Settings, and the title says which part.
        page if is_settings(page) => None,
        Page::Module | Page::AddModule | Page::BarDesign => Some(match app.nav.bar {
            Some(Bar::Dock) => Page::Dock,
            Some(Bar::Top) => Page::Top,
            None => Page::Bars,
        }),
        _ => page.parent(),
    }
}

fn page_title(app: &App, page: Page) -> String {
    if page == Page::Widget
        && let Some(instance) =
            crate::editing::widgets::layout(app).get(app.nav.widget.as_deref().unwrap_or(""))
    {
        return app
            .registry
            .get(&instance.widget)
            .map_or(instance.widget.clone(), |w| w.manifest.name.clone());
    }
    if page == Page::Wallpaper
        && let Some(wallpaper) = app.nav.wallpaper.and_then(|i| app.library.items.get(i))
    {
        return wallpaper.name.clone();
    }
    if page == Page::Module
        && let Some(name) = crate::panel::editors::selected_module_name(app)
    {
        return name;
    }
    settings_group(page).map_or(window_title(page), |group| group.name).to_owned()
}

/// Pages you drilled into get one back button, before the breadcrumbs. Tabs don't.
pub fn header_back(app: &App) -> bool {
    let page = crate::panel::current_page(app);
    !PLACES.contains(&page) && !is_settings(page) && !tabbed(page)
}

fn page_bar(app: &App, b: &mut B, r: Regions, chrome: &mut Vec<(Rect, Chrome)>) {
    let p = *b.p;
    let bar = r.bar;
    let caps = caption_buttons(app, b, bar, chrome);
    let y = bar.top + (bar.height() - b.px(28.0)) / 2.0;
    let mut right = caps - b.px(8.0);
    for (id, icon, label, enabled, action) in [
        (
            "window-search",
            glyph::SEARCH,
            "Search (Ctrl+K)",
            true,
            Action::Panel(Command::Open(Page::Search)),
        ),
        (
            "window-history",
            glyph::CLOCK,
            "History (Ctrl+H)",
            true,
            Action::Panel(Command::Open(Page::History)),
        ),
        (
            "window-peek",
            glyph::EYE,
            "Hold to peek (Ctrl+D)",
            app.system.running(),
            Action::Panel(Command::Peek),
        ),
        (
            "redo",
            glyph::REDO,
            "Redo (Ctrl+Y)",
            app.docs.can_redo(),
            Action::Redo,
        ),
        (
            "undo",
            glyph::UNDO,
            "Undo (Ctrl+Z)",
            app.docs.can_undo(),
            Action::Undo,
        ),
    ] {
        right -= b.px(28.0);
        b.icon_button(
            key(id),
            Rect::new(right, y, b.px(28.0), b.px(28.0)),
            icon,
            label,
            false,
            enabled,
            action,
        );
        if id == "window-peek"
            && enabled
            && let Some(target) = b.targets.last_mut()
        {
            target.behavior = Behavior::Drag;
        }
    }
    let page = crate::panel::current_page(app);
    // Paused, off or a stopped part: said on every page, with its fix one click away.
    let health = crate::panel::pages::health(app);
    if health.attention && page != Page::Root {
        let label = format!("{} · {}", health.state, health.label);
        let w = b.measure(&label, &b.font(Font::Body)).0 + b.px(44.0);
        right -= w + b.px(10.0);
        crate::panel::controls::button(b, Rect::new(right, y, w, b.px(28.0)), &label, Some(glyph::ALERT), true, true, health.action);
    }
    // Spatial desktop pages offer optional on-desktop arrangement without dominating every toolbar.
    if on_desktop(page) {
        let label = "Arrange on desktop";
        let w = b.measure(label, &b.font(Font::Body)).0 + b.px(24.0);
        right -= w + b.px(10.0);
        crate::panel::controls::button(b, Rect::new(right, y, w, b.px(28.0)), label, None, false, true, Action::Panel(Command::EditDesktop(true)));
    }
    let status = crate::panel::save_status(app, page);
    let caption = b.font(Font::Caption);
    let sw = b.measure(status, &caption).0 + b.px(12.0);
    right -= sw;
    b.text_in(
        Rect::new(right, bar.top, sw, bar.height()),
        status,
        &caption,
        p.ink3,
        Align::Start,
    );
    b.announce(status, app.docs.version);
    let end = right - b.px(12.0);
    let mut x = bar.left + b.px(12.0);
    if r.sidebar.width() > 0.0 {
        let toggle = Rect::new(x, y, b.px(28.0), b.px(28.0));
        let k = key("sidebar-toggle");
        b.wash(k, toggle, b.px(radius::CONTROL));
        let icon = Rect::new(x + b.px(6.0), y + b.px(7.0), b.px(16.0), b.px(14.0));
        let ink = if b.hovered(k) { p.ink1 } else { p.ink3 };
        b.stroke(icon, b.px(2.0), b.px(1.75), ink);
        b.vline(icon.left + b.px(5.0), icon.top, icon.bottom, ink);
        b.hit(k, toggle, Role::Button, if collapsed(app) { "Expand sidebar (Ctrl+B)" } else { "Collapse sidebar (Ctrl+B)" }, Action::Panel(Command::Sidebar), Behavior::Click);
        b.focus_ring(k, toggle, b.px(radius::CONTROL));
        x += b.px(36.0);
    }
    if header_back(app) {
        b.icon_button(key("window-back"), Rect::new(x, y, b.px(28.0), b.px(28.0)), glyph::CHEVRON_LEFT, "Back", false, true, Action::Panel(Command::Back));
        x += b.px(32.0);
    }
    let mut crumbs = vec![page];
    let mut next = parent(app, page);
    while let Some(level) = next.filter(|level| *level != Page::Root) {
        crumbs.push(level);
        next = parent(app, level);
    }
    crumbs.reverse();
    for (index, level) in crumbs.iter().enumerate() {
        let current = index + 1 == crumbs.len();
        let title = page_title(app, *level);
        let font = b.font(if current { Font::Strong } else { Font::Caption });
        let width = (b.measure(&title, &font).0 + b.px(12.0)).min((end - x).max(0.0));
        let rect = Rect::new(x, y, width, b.px(28.0));
        if current {
            b.text_in(rect, &title, &font, p.ink1, Align::Start);
        } else {
            let k = key(("breadcrumb", level));
            b.wash(k, rect, b.px(radius::SMALL));
            b.text_in(rect, &title, &font, p.ink3, Align::Start);
            b.hit(
                k,
                rect,
                Role::Button,
                &format!("Go to {title}"),
                Action::Panel(Command::Open(*level)),
                Behavior::Click,
            );
            b.focus_ring(k, rect, b.px(radius::SMALL));
        }
        x += width;
        if !current {
            b.icon(
                Rect::new(x, y, b.px(16.0), b.px(28.0)),
                glyph::CHEVRON_RIGHT,
                11.0,
                p.ink3,
            );
            x += b.px(16.0);
        }
    }
}

fn caption_buttons(app: &App, b: &mut B, bar: Rect, chrome: &mut Vec<(Rect, Chrome)>) -> f32 {
    let p = *b.p;
    let (w, h) = (b.px(32.0), b.px(30.0));
    let y = bar.top + (bar.height() - h) / 2.0;
    let maximized = app.window.is_some_and(|hwnd| {
        // SAFETY: a read-only query.
        unsafe { windows::Win32::UI::WindowsAndMessaging::IsZoomed(hwnd) }.as_bool()
    });
    let mut x = bar.right - b.px(8.0) - w * 3.0 - b.px(4.0);
    let left = x;
    for (g, label, action, part) in [
        (
            glyph::MINIMIZE,
            "Minimize",
            Action::Minimize,
            Chrome::Minimize,
        ),
        (
            if maximized {
                glyph::RESTORE
            } else {
                glyph::MAXIMIZE
            },
            if maximized { "Restore" } else { "Maximize" },
            Action::Maximize,
            Chrome::Maximize,
        ),
        (glyph::CAPTION_CLOSE, "Close", Action::Close, Chrome::Close),
    ] {
        let r = Rect::new(x, y, w, h);
        let k = key(("caption", label));
        b.wash(k, r, b.px(radius::SMALL));
        b.icon(r, g, 10.0, if b.hovered(k) { p.ink1 } else { p.ink2 });
        b.hit(
            k,
            r,
            Role::Button,
            label,
            action,
            glaze_ui::controls::Behavior::Click,
        );
        b.focus_ring(k, r, b.px(radius::SMALL));
        chrome.push((r, part));
        x += w + b.px(2.0);
    }
    left
}

/// A sheet over the page: scrim, the centered panel with its title and close button. Returns
/// the content rect.
pub fn sheet(app: &App, b: &mut B, title: &str, width: f32, height: f32) -> Rect {
    let r = regions(app);
    let full = Rect::new(0.0, 0.0, app.size.0 as f32, app.size.1 as f32);
    b.scrim(key("sheet-scrim"), full, Action::Dismiss);
    let w = width.min(r.main.width() - b.px(48.0));
    let h = height.min(app.size.1 as f32 - b.px(96.0));
    let rect = Rect::new(
        r.main.left + (r.main.width() - w) / 2.0,
        b.px(96.0).min((app.size.1 as f32 - h) / 2.0),
        w,
        h,
    );
    b.elevated(rect, b.px(b.kit.radius.card));
    // Clicks inside the sheet don't reach the scrim.
    b.hit(
        key("sheet-body"),
        rect,
        Role::Dialog,
        title,
        Action::None,
        glaze_ui::controls::Behavior::Click,
    );
    let style = b.font(Font::Title1);
    b.text_in(
        Rect::new(
            rect.left + b.px(24.0),
            rect.top + b.px(18.0),
            w - b.px(80.0),
            b.px(28.0),
        ),
        title,
        &style,
        b.p.ink1,
        Align::Start,
    );
    b.icon_button(
        key("sheet-close"),
        Rect::new(
            rect.right - b.px(48.0),
            rect.top + b.px(16.0),
            b.px(32.0),
            b.px(32.0),
        ),
        glyph::CLOSE,
        "Close",
        false,
        true,
        Action::Dismiss,
    );
    Rect::new(
        rect.left + b.px(24.0),
        rect.top + b.px(60.0),
        w - b.px(48.0),
        h - b.px(60.0),
    )
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn pages_fit_every_window_size_and_settings_line_up() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let out = std::env::var_os("GLAZE_STUDIO_LAYOUT_SHOTS").map(std::path::PathBuf::from);
        for size in [(960, 640), (1280, 800), (1920, 1080), (2560, 1440)] {
            for dark in [true, false] {
                for (page, name) in [
                    (Page::Settings, "settings"),
                    (Page::General, "general"),
                    (Page::Performance, "performance"),
                    (Page::Time, "time"),
                    (Page::Capture, "capture"),
                    (Page::Privacy, "privacy"),
                    (Page::Extras, "extras"),
                    (Page::Assistant, "assistant"),
                    (Page::Backup, "backup"),
                    (Page::Files, "files"),
                    (Page::Replace, "replace"),
                    (Page::Keyboard, "keyboard"),
                    (Page::Troubleshoot, "troubleshoot"),
                    (Page::About, "about"),
                    (Page::Themes, "themes"),
                    (Page::Look, "look"),
                    (Page::Windows, "windows"),
                    (Page::Wallpapers, "wallpapers"),
                    (Page::Bars, "bars"),
                    (Page::Top, "top"),
                    (Page::Dock, "dock"),
                    (Page::Widgets, "widgets"),
                    (Page::Widget, "widget"),
                    (Page::DesktopMenu, "desktop-menu"),
                    (Page::Arrange, "arrange"),
                    (Page::Connections, "connections"),
                ] {
                    let mut app = crate::goldens::window_app(dark, &ui, size);
                    app.run(Action::Panel(Command::Open(page)));
                    if page == Page::Widget {
                        app.nav.widget = Some("clock-1".into());
                    }
                    let (host, stage) = content_regions(&app);
                    // Reading columns stay readable; wide pages put a details pane beside their grid.
                    assert!(column(&app, host, page).1 <= 1200.0 || wide(page) || page == Page::Themes);
                    if let Some(stage) = stage {
                        assert!(stage.width() > host.width());
                    }
                    let built = build(&app, &mut ui);
                    let scroll = key(("studio-panel", page));
                    for target in built
                        .targets
                        .iter()
                        .filter(|target| target.scroll == Some(scroll))
                    {
                        assert!(
                            target.rect.left >= host.left - 1.0
                                && target.rect.right <= host.right + 1.0,
                            "{name} {size:?}: {:?} outside {host:?}",
                            target.rect
                        );
                    }
                    // Settings are one column in the middle, whichever page is open.
                    if is_settings(page) {
                        let (x, w) = column(&app, host, page);
                        assert_eq!((x, w), column(&app, host, Page::General), "{name} {size:?}");
                        assert!((x + w / 2.0 - (host.left + host.right) / 2.0).abs() <= 1.0);
                    }
                    if let Some(out) = &out {
                        let image =
                            glaze_ui::render(&mut ui, &built.list, size.0, size.1).unwrap();
                        glaze_ui::golden::write(
                            &image,
                            &out.join(format!(
                                "{name}-{}x{}-{}.png",
                                size.0,
                                size.1,
                                if dark { "dark" } else { "light" }
                            )),
                        )
                        .unwrap();
                    }
                }
            }
        }
    }

    #[test]
    fn settings_take_over_the_sidebar_and_back_returns_to_the_place_before() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::window_app(true, &ui, (1280, 800));
        app.run(Action::Panel(Command::Open(Page::Wallpaper)));
        build(&app, &mut ui);
        app.run(Action::Panel(Command::Open(Page::Settings)));
        // Every page is reached from the sidebar and at most one tab.
        let mut reached = std::collections::HashSet::new();
        for group in &SETTINGS {
            let built = build(&app, &mut ui);
            let target = built.targets.iter().find(|t| t.key == key(("nav-page", group.pages[0].0))).unwrap();
            app.run(target.action.clone());
            for (page, _) in group.pages {
                if group.pages.len() > 1 {
                    let built = build(&app, &mut ui);
                    let tab = built.targets.iter().find(|t| t.key == key(("page-tab", *page))).unwrap();
                    app.run(tab.action.clone());
                }
                assert_eq!(crate::panel::current_page(&app), *page);
                reached.insert(*page);
            }
        }
        for section in crate::actions::Section::ALL {
            assert!(reached.contains(&crate::panel::editors::section_page(section)), "{section:?}");
        }
        app.run(Action::Panel(Command::Back));
        assert_eq!(crate::panel::current_page(&app), Page::Wallpapers);
        let built = build(&app, &mut ui);
        assert!(!built.targets.iter().any(|t| t.key == key("settings-back")));
    }
}
