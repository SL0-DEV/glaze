use crate::panel::tokens::radius;
use glaze_ui::controls::{Align, Behavior, key};
use glaze_ui::{Rect, Role};
use serde_json::{Value, json};

use super::*;
use crate::actions::{Filter, MenuItem, Source, menu_icon};
use crate::app::Overlay;
use crate::docs::token;
use crate::editing::online::Do;
use crate::editing::wallpapers::{is_favourite, is_shown, shown_where};
use crate::library::{Kind, Origin, WORKSHOP};

/// A wallpaper's picture filling `r`, or a mark while it loads.
pub(in crate::panel) fn thumbnail(app: &App, b: &mut B, r: Rect, i: usize) {
    let wallpaper = &app.library.items[i];
    b.fill(r, b.px(radius::CONTROL), b.p.fill);
    if wallpaper.error.is_some() && wallpaper.origin != Origin::Workshop {
        b.icon(r, glyph::ALERT, 22.0, b.p.ink3);
        return;
    }
    if b.clip_rect()
        .is_some_and(|clip| r.bottom < clip.top || r.top > clip.bottom)
    {
        return;
    }
    let image = wallpaper
        .preview
        .as_ref()
        .or(wallpaper.video.as_ref())
        .and_then(|path| {
            app.images
                .borrow_mut()
                .get(path, (r.width() as u32, r.height() as u32))
        });
    match image {
        Some(image) => crate::stage::image_round(b, r, &image, 1.0, b.px(8.0)),
        None => b.icon(r, glyph::WALLPAPERS, 22.0, b.p.ink3),
    }
}

/// Whether a wallpaper belongs to the page that is open: Glaze's own are there to discover, until
/// they were used, chosen as a favorite or fetched.
fn on_page(app: &App, w: &crate::library::Wallpaper) -> bool {
    let glazes = w.origin == Origin::Bundled;
    if app.nav.discover {
        return glazes;
    }
    let recent = || app.get(DocId::Studio, "/recent_wallpapers").and_then(Value::as_array)
        .is_some_and(|all| all.iter().any(|name| name.as_str() == Some(&w.apply_as)));
    !glazes || w.active || w.fetched > 0 || is_favourite(app, w) || recent()
}

/// Whether the library shows a wallpaper under the chosen chip and the search.
fn matches_filter(app: &App, w: &crate::library::Wallpaper, query: &str) -> bool {
    !w.hidden
        && on_page(app, w)
        && match &app.nav.filter {
            Filter::All => true,
            Filter::Live => w.kind.is_some_and(Kind::live),
            Filter::Favourites => is_favourite(app, w),
            Filter::Yours => w.category() == "Yours",
            Filter::Category(name) => w.category() == name,
        }
        && format!("{} {} {}", w.name, w.category(), w.detail()).to_lowercase().contains(query)
}

/// The chips over the grid: only those with something behind them.
fn filters(app: &App) -> Vec<(Filter, String)> {
    let mut all = vec![(Filter::All, "All".to_owned())];
    if app.nav.discover {
        all.push((Filter::Live, "Live".into()));
        for w in app.library.items.iter().filter(|w| !w.hidden && w.origin == Origin::Bundled) {
            if !all.iter().any(|(_, name)| name == w.category()) {
                all.push((Filter::Category(w.category().into()), w.category().into()));
            }
        }
        return all;
    }
    if app.library.items.iter().any(|w| !w.hidden && is_favourite(app, w)) {
        all.push((Filter::Favourites, "Favorites".into()));
    }
    for (category, filter) in [("Yours", Filter::Yours), (WORKSHOP, Filter::Category(WORKSHOP.into()))] {
        if app.library.items.iter().any(|w| !w.hidden && w.category() == category) {
            all.push((filter, category.into()));
        }
    }
    if all.len() > 1 { all } else { Vec::new() }
}

/// Everything that starts a new wallpaper.
fn add_menu() -> Vec<MenuItem> {
    vec![
        MenuItem::new("Picture or video\u{2026}", Action::AddSource(Source::File)).icon(menu_icon::PHOTO),
        MenuItem::new("Folder as a slideshow\u{2026}", Action::AddSource(Source::Folder)).icon(menu_icon::FOLDER),
        MenuItem::new("Web page\u{2026}", Action::AddSource(Source::Web)).icon(menu_icon::GLOBE),
        MenuItem::new("App\u{2026}", Action::AddSource(Source::App)).icon(menu_icon::APP),
        MenuItem::Separator,
        MenuItem::new("Create from scratch", Action::Panel(Command::Builder(crate::builder::Command::New))).icon(menu_icon::EDIT),
    ]
}

/// What can be done with one wallpaper: the card's "\u{2026}" and its right-click menu.
pub fn card_menu(app: &App, i: usize) -> Vec<MenuItem> {
    let w = &app.library.items[i];
    let usable = w.error.is_none();
    let applied = is_shown(app, i) && app.wallpaper_enabled();
    let mut rows = vec![
        MenuItem::new("Use", Action::UseWallpaper(i)).enabled(usable && !applied),
    ];
    if app.monitors.len() > 1 {
        let on = if app.wallpaper_enabled() { crate::editing::wallpapers::displays_of(app, i) } else { Vec::new() };
        rows.extend(crate::panel::controls::display_order(app).into_iter().map(|d| {
            MenuItem::choice(&format!("Use on the {} display", crate::panel::controls::display_name(app, d).to_lowercase()), on.contains(&d), Action::UseWallpaperOn(i, d))
                .enabled(usable)
        }));
        rows.push(MenuItem::Separator);
    }
    // Only yours once it has been used.
    if w.origin != Origin::Workshop {
        rows.extend([
            MenuItem::new("Edit", Action::Panel(Command::Builder(crate::builder::Command::Edit(i))))
                .enabled(crate::builder::cannot_edit(w).is_none()),
            MenuItem::new("Duplicate", Action::CopyWallpaper(i)).enabled(usable && w.missing == 0),
        ]);
    }
    rows.extend([
        MenuItem::new(if is_favourite(app, w) { "Remove from favorites" } else { "Add to favorites" }, Action::Favourite(i)),
        MenuItem::Separator,
        MenuItem::new("Details", Action::Panel(Command::Wallpaper(i))),
        MenuItem::new("Show in folder", Action::Reveal(w.dir.clone())),
    ]);
    if usable && w.editable() {
        rows.push(MenuItem::new("Look it brings\u{2026}", Action::Panel(Command::WallpaperLook(i))));
    }
    if w.fetched > 0 {
        rows.extend([MenuItem::Separator,
            MenuItem::new(&format!("Free {}", glaze_theme::media::size_label(w.fetched)), Action::RemoveFiles(i))
                .enabled(!crate::editing::wallpapers::in_use(app, i))]);
    }
    if w.editable() {
        rows.extend([MenuItem::Separator, MenuItem::new("Delete", Action::RemoveWallpaper(i)).enabled(!w.active && shown_where(app, i).is_none())]);
    }
    rows
}

/// How often the wallpaper changes by itself: minutes, and what the menu and its button say.
pub const EVERY: [(u64, &str); 6] = [
    (0, "Never"),
    (15, "Every 15 minutes"),
    (60, "Every hour"),
    (180, "Every 3 hours"),
    (720, "Every 12 hours"),
    (1440, "Every day"),
];

fn every(app: &App) -> u64 {
    app.get(DocId::Config, "/rotation/every").and_then(|v| v.as_u64()).unwrap_or(0)
}

/// Another interval, written by hand, is shown as it is.
fn every_label(minutes: u64) -> String {
    EVERY.iter().find(|(m, _)| *m == minutes)
        .map_or_else(|| format!("Every {minutes} minutes"), |(_, label)| (*label).to_owned())
}

fn rotation_menu(app: &App) -> Vec<MenuItem> {
    let set = |path: &str, label: &str, value| Action::Set(Edit::new(DocId::Config, path, label), value);
    let now = every(app);
    let mut rows: Vec<_> = EVERY.iter()
        .map(|&(m, label)| MenuItem::choice(label, m == now, set("/rotation/every", "Change wallpapers", json!(m))))
        .collect();
    if now > 0 {
        let all = app.get(DocId::Config, "/rotation/from").and_then(|v| v.as_str()) == Some("all");
        let shuffle = app.get(DocId::Config, "/rotation/shuffle").and_then(|v| v.as_bool()).unwrap_or(true);
        rows.extend([
            MenuItem::Separator,
            MenuItem::choice("From favorites", !all, set("/rotation/from", "Change wallpapers", json!("favorites"))),
            MenuItem::choice("From all wallpapers", all, set("/rotation/from", "Change wallpapers", json!("all"))),
            MenuItem::Separator,
            MenuItem::choice("Random order", shuffle, set("/rotation/shuffle", "Change wallpapers", json!(!shuffle))),
        ]);
    }
    rows.extend([MenuItem::Separator, MenuItem::new("Next wallpaper", Action::NextWallpaper)]);
    rows
}

pub fn list(app: &App, b: &mut B, c: &mut Col) {
    let windowed = app.panel.as_ref().is_some_and(|state| state.windowed);
    let h = height(b, 32.0);
    let add_width = b.measure("Add", &crate::panel::controls::font(b, 13.0, 500)).0 + b.px(48.0);
    let add = Rect::new(c.right() - add_width, c.y, add_width, h);
    button(b, add, "Add", Some(glyph::ADD), true, true, Action::Menu(add_menu()));
    let label = match every(app) {
        0 => "Rotate".to_owned(),
        minutes => every_label(minutes),
    };
    let rotate_width = b.measure(&label, &crate::panel::controls::font(b, 13.0, 500)).0 + b.px(48.0);
    let rotate = Rect::new(add.left - b.px(8.0) - rotate_width, c.y, rotate_width, h);
    button(b, rotate, &label, Some(glyph::ROTATE), false, true, Action::Menu(rotation_menu(app)));
    let top = c.y;
    page_title(app, b, c, "Wallpapers", "");
    // Where they are: on the title's row when there is room, else under it.
    let places = ["On this PC", "Discover"];
    let title_width = b.measure("Wallpapers", &crate::panel::controls::font(b, 20.0, 700)).0 + b.px(16.0);
    let places_width = b.segmented_width(&places);
    let beside = b.t.text_scale <= 1.0 && c.x + title_width + places_width + b.px(16.0) <= rotate.left;
    let place = if beside {
        Rect::new(c.x + title_width, top, places_width, h)
    } else {
        let y = c.y.max(add.bottom + b.px(8.0));
        c.y = y + h + b.px(8.0);
        Rect::new(c.x, y, c.w, h)
    };
    b.segmented(key("panel-wallpaper-place"), place, &places, Some(usize::from(app.nav.discover)), "Where the wallpapers are", true,
        |i| Action::Online(Do::Open(i == 1)));
    let inline = beside && rotate.left - place.right >= b.px(240.0);
    let search = if inline {
        let w = (rotate.left - place.right - b.px(24.0)).min(b.px(280.0));
        Rect::new(rotate.left - b.px(8.0) - w, top, w, h)
    } else {
        let r = Rect::new(c.x, c.y.max(add.bottom + b.px(8.0)), c.w, h);
        c.y = r.bottom + b.px(8.0);
        r
    };
    crate::ui::text_field(app, b, search, FieldId::WallpaperSearch, Some(glyph::SEARCH),
        if app.nav.discover { "Search wallpapers online" } else { "Search" }, "", "Search wallpapers");
    b.stroke(search, b.control_radius(search), b.px(1.0), b.p.edge);
    if let Some(name) = crate::builder::parked(app) {
        unfinished(b, c, &name);
    }
    show_on(app, b, c);
    let choices: Vec<_> = filters(app).into_iter()
        .map(|(filter, label)| (label, app.nav.filter == filter, Action::WallpaperFilter(filter))).collect();
    if !choices.is_empty() {
        crate::panel::controls::chips(b, c, "panel-wallpaper-filter", choices);
    }
    let query = app.text(&FieldId::WallpaperSearch).to_lowercase();
    let shown: Vec<_> = app.library.items.iter().enumerate()
        .filter(|(_, w)| matches_filter(app, w, &query)).map(|(i, _)| i).collect();
    if app.nav.discover {
        discover(app, b, c, &shown);
        return;
    }
    // Going back to Windows' own background is a choice like any other, so it is a card too.
    let windows = app.nav.filter == Filter::All && query.is_empty();
    if shown.is_empty() && !windows {
        notice(b, c, "Nothing on this PC matches.");
        let w = c.w.min(b.px(180.0));
        button(b, Rect::new(c.x, c.y, w, h), "Look online", Some(glyph::SEARCH), false, true, Action::Online(Do::Open(true)));
        c.y += h + b.px(12.0);
        return;
    }
    grid(app, b, c, &shown, windows);
    if windowed && windows {
        let h = height(b, 20.0);
        text(b, Rect::new(c.x, c.y + b.px(4.0), c.w, h), "Drop a picture, a video or a folder here to use it.", 12.0, 400, b.p.ink3, Align::Start);
        c.y += h + b.px(12.0);
    }
}

/// Wallpapers to get: Glaze's own picks first, then pictures from a website.
fn discover(app: &App, b: &mut B, c: &mut Col, picks: &[usize]) {
    use crate::editing::online;
    use crate::panel::controls::section;
    if !picks.is_empty() {
        section(b, c, "Picked by Glaze");
        grid(app, b, c, picks, false);
    }
    if !online::has_pictures(app) {
        let h = height(b, 32.0);
        section(b, c, "More that move");
        notice(b, c, "Wallpaper Engine\u{2019}s Workshop has over a million. Those you subscribe to on Steam show up under On this PC.");
        let label = "Browse the Workshop";
        let w = b.measure(label, &crate::panel::controls::font(b, 13.0, 500)).0 + b.px(52.0);
        button(b, Rect::new(c.x, c.y, w, h), label, Some(glyph::SCENE), false, true, online::workshop(app));
        c.y += h + b.px(16.0);
        return;
    }
    let state = &app.online;
    let from = online::source(app);
    let labels = online::SOURCES.map(|(.., label)| label);
    let top = c.y;
    section(b, c, "From the internet");
    let (w, h) = (b.segmented_width(&labels), height(b, 28.0));
    b.segmented(key("panel-wallpaper-source"), Rect::new(c.right() - w, top + b.px(6.0), w, h), &labels, Some(from), "Pictures from", true,
        |i| Action::Online(Do::From(i)));
    c.y = c.y.max(top + b.px(6.0) + h + b.px(8.0));
    notice(b, c, if from == 0 {
        "Wikimedia Commons\u{2019} featured pictures. Anyone may use them, with credit."
    } else {
        "Shared by the people of wallhaven.cc. The rights stay with the artists, so keep them on your own desktop."
    });
    online_grid(app, b, c);
    if let Some(problem) = &state.problem {
        notice(b, c, problem);
    }
    let (label, action) = match () {
        _ if state.searching => return,
        _ if state.more => ("Show more", Do::More),
        _ if state.problem.is_some() && state.found.is_empty() => ("Try again", Do::Again),
        _ => return,
    };
    let w = c.w.min(b.px(180.0));
    let h = height(b, 32.0);
    button(b, Rect::new(c.x + (c.w - w) / 2.0, c.y, w, h), label, None, false, true, Action::Online(action));
    c.y += h + b.px(16.0);
}

/// Cards of the pictures found, and empty ones for those still being looked for.
fn online_grid(app: &App, b: &mut B, c: &mut Col) {
    let state = &app.online;
    let cells = cells(app, b, c, height(b, 18.0));
    let waiting = if state.searching { cells.columns * 2 } else { 0 };
    for (n, found) in state.found.iter().enumerate() {
        online_card(app, b, cells.at(n), n, found);
    }
    for n in 0..waiting {
        let r = cells.at(state.found.len() + n);
        b.fill(r, b.px(radius::CARD), b.p.fill.with_alpha(b.p.fill.a * 0.6));
    }
    c.y = cells.end(state.found.len() + waiting);
}

fn online_card(app: &App, b: &mut B, r: Rect, n: usize, found: &crate::editing::online::Found) {
    let item = &found.item;
    let here = crate::editing::online::here(app, item);
    let applied = here.is_some_and(|i| is_shown(app, i)) && app.wallpaper_enabled();
    let (k, more_key) = (key(("panel-online", n)), key(("panel-online-more", n)));
    let hit = Rect::new(r.left, r.top, r.width(), r.height() + b.px(8.0) + height(b, 40.0));
    crate::panel::controls::card_picture(b, r, b.hovered(k), |b, r| {
        b.fill(r, b.px(radius::CONTROL), b.p.fill);
        let seen = b.clip_rect().is_none_or(|clip| r.bottom >= clip.top && r.top <= clip.bottom);
        let image = found.preview.as_ref().filter(|_| seen)
            .and_then(|path| app.images.borrow_mut().get(path, (r.width() as u32, r.height() as u32)));
        if let Some(image) = image {
            crate::stage::image_round(b, r, &image, 1.0, b.px(8.0));
        }
    });
    b.hit_checked(k, hit, Role::RadioButton, &format!("{}, by {}", item.title, item.author), Some(applied), Action::Online(Do::Use(n)), Behavior::Click);
    b.focus_ring(k, hit, b.px(radius::CARD));
    if applied {
        crate::panel::controls::card_selection(b, r);
    }
    let getting = crate::editing::online::getting_label(app, item);
    let size = item.pixels.map(|(w, h)| format!("{w} \u{d7} {h}")).unwrap_or_default();
    card_label(b, r, &item.title, getting.as_deref().or(here.map(|_| "On this PC")).unwrap_or(&size));
    let credit = Rect::new(r.left, crate::panel::controls::card_label_top(b, r) + height(b, 20.0), r.width(), height(b, 18.0));
    text(b, credit, &format!("{} \u{b7} {}", item.author, item.licence), 12.0, 400, b.p.ink3, Align::Start);
    let near = app.input.pointer.is_some_and(|point| hit.contains(point)) || [k, more_key].iter().any(|key| app.input.focus == Some(*key));
    if near {
        let size = b.px(28.0);
        let more = Rect::new(r.right - size - b.px(6.0), r.top + b.px(6.0), size, size);
        let rows = vec![
            MenuItem::new("Use", Action::Online(Do::Use(n))).enabled(!applied),
            if getting.is_some() {
                MenuItem::new("Stop getting it", Action::Online(Do::Stop))
            } else {
                MenuItem::new("Keep for later", Action::Online(Do::Keep(n))).enabled(here.is_none())
            },
            MenuItem::Separator,
            MenuItem::new("Open its page", Action::Open(item.page_url.clone())).icon(menu_icon::GLOBE),
            MenuItem::new("Read its licence", Action::Open(item.licence_url.clone())),
        ];
        corner_button(b, more_key, more, glaze_ui::icons::Icon::More, false, &format!("More for {}", item.title), Action::Menu(rows));
    } else if applied {
        crate::panel::controls::applied_badge(b, r);
    }
}

/// With several displays: which one the cards below are for, each with the wallpaper it has now.
fn show_on(app: &App, b: &mut B, c: &mut Col) {
    if app.monitors.len() < 2 {
        return;
    }
    let order = crate::panel::controls::display_order(app);
    let on: Vec<_> = order.iter().map(|&d| crate::editing::wallpapers::on_display(app, d).filter(|_| app.wallpaper_enabled())).collect();
    let same = on.windows(2).all(|pair| pair[0] == pair[1]);
    let name = |i: Option<usize>| i.map_or("Windows background", |i| app.library.items[i].name.as_str());
    let tiles = std::iter::once((None, "All displays".to_owned(), on[0].filter(|_| same), if same { name(on[0]) } else { "One on each" }))
        .chain(order.iter().zip(&on).map(|(&d, &i)| (Some(d), crate::panel::controls::display_name(app, d), i, name(i))));
    let (gap, h) = (b.px(8.0), height(b, 56.0));
    let count = order.len() + 1;
    let fit = ((c.w + gap) / (b.px(168.0) + gap)).floor().clamp(1.0, count as f32) as usize;
    let w = ((c.w - gap * (fit - 1) as f32) / fit as f32).min(b.px(250.0));
    c.y += b.px(4.0);
    b.group(key("panel-wallpaper-display"), |b| {
        for (n, (display, title, wallpaper, says)) in tiles.enumerate() {
            let r = Rect::new(c.x + (n % fit) as f32 * (w + gap), c.y + (n / fit) as f32 * (h + gap), w, h);
            let k = key(("panel-wallpaper-display", n));
            let chosen = app.nav.wallpaper_display == display;
            b.fill(r, b.px(radius::CONTROL), if chosen { b.p.selected } else { b.p.panel });
            if !chosen {
                b.wash(k, r, b.px(radius::CONTROL));
            }
            b.stroke(r, b.px(radius::CONTROL), b.px(if chosen { 1.5 } else { 1.0 }), if chosen { b.p.ink1 } else { b.p.line });
            let inset = b.px(6.0);
            let tall = b.px(44.0);
            let picture = Rect::new(r.left + inset, r.top + (h - tall) / 2.0, tall * 1.6, tall);
            match wallpaper {
                Some(i) => thumbnail(app, b, picture, i),
                None => {
                    b.fill(picture, b.px(radius::SMALL), b.p.fill);
                    b.icon(picture, glyph::DESKTOP, 18.0, b.p.ink2);
                }
            }
            let x = picture.right + b.px(10.0);
            let room = (r.right - inset - x).max(1.0);
            let top = r.top + (h - height(b, 38.0)) / 2.0;
            text(b, Rect::new(x, top, room, height(b, 20.0)), &title, 13.0, 600, b.p.ink1, Align::Start);
            text(b, Rect::new(x, top + height(b, 19.0), room, height(b, 18.0)), says, 12.0, 400, b.p.ink3, Align::Start);
            b.hit_checked(k, r, Role::RadioButton, &format!("Choose for {title}: {says}"), Some(chosen),
                Action::Panel(Command::WallpaperDisplay(display)), Behavior::Click);
            b.focus_ring(k, r, b.px(radius::CONTROL));
        }
    });
    c.y += count.div_ceil(fit) as f32 * (h + gap) + b.px(4.0);
}

/// The wallpaper that was left before it was saved, with the way back to it.
fn unfinished(b: &mut B, c: &mut Col, name: &str) {
    let r = Rect::new(c.x, c.y, c.w, height(b, 48.0));
    b.fill(r, b.px(radius::CARD), b.p.panel);
    b.stroke(r, b.px(radius::CARD), b.px(1.0), b.p.line);
    let (h, y) = (height(b, 30.0), r.top + height(b, 9.0));
    let go = Rect::new(r.right - b.px(116.0), y, b.px(104.0), h);
    let drop = Rect::new(go.left - b.px(96.0), y, b.px(88.0), h);
    text(b, Rect::new(r.left + b.px(14.0), r.top, drop.left - r.left - b.px(22.0), r.height()),
        &format!("\u{201c}{name}\u{201d} isn't saved yet."), 13.0, 500, b.p.ink1, Align::Start);
    button(b, drop, "Discard", None, false, true, Action::Panel(Command::Builder(crate::builder::Command::Discard)));
    button(b, go, "Keep editing", None, true, true, Action::Panel(Command::Open(Page::Create)));
    c.y = r.bottom + b.px(14.0);
}

/// Wallpaper cards, shared with search: a click puts one on the desktop, "\u{2026}" does the rest.
pub(super) fn cards(app: &App, b: &mut B, c: &mut Col, indices: &[usize]) {
    grid(app, b, c, indices, false);
}

fn grid(app: &App, b: &mut B, c: &mut Col, indices: &[usize], windows: bool) {
    let first = usize::from(windows);
    let cells = cells(app, b, c, 0.0);
    if windows {
        windows_card(app, b, cells.at(0));
    }
    for (n, &i) in indices.iter().enumerate() {
        card(app, b, cells.at(n + first), i);
    }
    c.y = cells.end(indices.len() + first);
}

/// Where the pictures of a grid of cards go, each with its name under it.
struct Cells {
    first: Rect,
    gap: f32,
    row: f32,
    columns: usize,
}

impl Cells {
    fn at(&self, n: usize) -> Rect {
        let across = (n % self.columns) as f32 * (self.first.width() + self.gap);
        self.first.offset(across, (n / self.columns) as f32 * self.row)
    }

    /// The bottom of the grid with this many cards.
    fn end(&self, count: usize) -> f32 {
        self.first.top + count.div_ceil(self.columns) as f32 * self.row
    }
}

/// `more` is the height of what stands under the names.
fn cells(app: &App, b: &B, c: &Col, more: f32) -> Cells {
    let windowed = app.panel.as_ref().is_some_and(|state| state.windowed);
    let gap = b.px(12.0);
    let columns = if windowed { ((c.w + gap) / b.px(196.0)).floor().max(2.0) as usize } else { 2 };
    let width = (c.w - gap * (columns - 1) as f32) / columns as f32;
    let picture = width * 9.0 / 16.0;
    let row = picture + b.px(8.0) + height(b, 22.0) + more + b.px(10.0);
    Cells { first: Rect::new(c.x, c.y, width, picture), gap, row, columns }
}

/// The line under a card's picture: its name, and what it is in quieter ink.
fn card_label(b: &mut B, picture: Rect, name: &str, kind: &str) {
    let top = crate::panel::controls::card_label_top(b, picture);
    let h = height(b, 22.0);
    let kind_width = if kind.is_empty() { 0.0 } else {
        b.measure(kind, &crate::panel::controls::font(b, 12.0, 400)).0 + b.px(10.0)
    };
    text(b, Rect::new(picture.left, top, (picture.width() - kind_width).max(1.0), h), name, 13.0, 500, b.p.ink1, Align::Start);
    if !kind.is_empty() {
        text(b, Rect::new(picture.right - kind_width, top, kind_width, h), kind, 12.0, 400, b.p.ink3, Align::End);
    }
}

/// Turns Glaze's wallpaper off, so the picture set in Windows shows.
fn windows_card(app: &App, b: &mut B, r: Rect) {
    let on = !app.wallpaper_enabled();
    let k = key("panel-wallpaper-windows");
    let hit = Rect::new(r.left, r.top, r.width(), r.height() + b.px(8.0) + height(b, 22.0));
    crate::panel::controls::card_picture(b, r, b.hovered(k), |b, r| windows_picture(app, b, r));
    b.hit_checked(k, hit, Role::RadioButton, "Windows background", Some(on),
        Action::Set(Edit::new(DocId::Config, "/wallpaper_enabled", "Windows background"), json!(false)), Behavior::Click);
    b.focus_ring(k, hit, b.px(radius::CARD));
    if on {
        crate::panel::controls::card_selection(b, r);
    }
    card_label(b, r, "Windows background", "Off");
}

/// The picture set in Windows, or a plain mark when there is none to show.
fn windows_picture(app: &App, b: &mut B, r: Rect) {
    let image = (!app.fixture).then(crate::panel::specimens::windows_background).flatten()
        .and_then(|path| app.images.borrow_mut().get(&path, (r.width() as u32, r.height() as u32)));
    match image {
        Some(image) => crate::stage::image_round(b, r, &image, 1.0, b.px(8.0)),
        None => b.icon(r, glyph::DESKTOP, 24.0, b.p.ink3),
    }
}

fn card(app: &App, b: &mut B, r: Rect, i: usize) {
    let w = &app.library.items[i];
    let applied = is_shown(app, i) && app.wallpaper_enabled();
    let k = key(("panel-wallpaper", i));
    let (heart_key, more_key) = (key(("panel-wallpaper-heart", i)), key(("panel-wallpaper-more", i)));
    let hit = Rect::new(r.left, r.top, r.width(), r.height() + b.px(8.0) + height(b, 22.0));
    crate::panel::controls::card_picture(b, r, b.hovered(k), |b, r| thumbnail(app, b, r, i));
    let action = if w.error.is_some() { Action::Panel(Command::Wallpaper(i)) } else { Action::UseWallpaper(i) };
    b.hit_checked(k, hit, Role::RadioButton, &w.name, Some(applied), action, Behavior::Click);
    b.focus_ring(k, hit, b.px(radius::CARD));
    if applied {
        crate::panel::controls::card_selection(b, r);
    }
    let shown_on = shown_where(app, i);
    let getting = getting_label(app, i);
    let size = (w.missing > 0).then(|| glaze_theme::media::size_label(w.missing));
    let kind = if crate::editing::workshop::making(app, w) { "Getting ready\u{2026}" } else { shown_kind(w) };
    card_label(b, r, &w.name, getting.as_deref().or(shown_on.as_deref()).or(size.as_deref()).unwrap_or(kind));
    let loved = is_favourite(app, w);
    let near = app.input.pointer.is_some_and(|point| hit.contains(point))
        || [k, heart_key, more_key].iter().any(|key| app.input.focus == Some(*key));
    let size = b.px(28.0);
    let heart = Rect::new(r.left + b.px(6.0), r.top + b.px(6.0), size, size);
    if near || loved {
        corner_button(b, heart_key, heart, glaze_ui::icons::Icon::Heart, loved,
            &format!("{} {}", if loved { "Remove from favorites:" } else { "Add to favorites:" }, w.name), Action::Favourite(i));
    }
    if near {
        let more = Rect::new(r.right - size - b.px(6.0), heart.top, size, size);
        corner_button(b, more_key, more, glaze_ui::icons::Icon::More, false, &format!("More for {}", w.name), Action::Menu(card_menu(app, i)));
    } else if applied {
        crate::panel::controls::applied_badge(b, r);
    }
}

/// A round button over a card's picture. `on` fills it, like the applied mark.
fn corner_button(b: &mut B, k: glaze_ui::controls::Key, r: Rect, icon: glaze_ui::icons::Icon, on: bool, label: &str, action: Action) {
    let round = r.height() / 2.0;
    b.fill(r, round, if on { b.p.solid } else { b.p.chrome });
    if !on {
        b.wash(k, r, round);
    }
    b.icon(r, glaze_ui::controls::Glyph::from(icon), 14.0, if on { b.p.on_solid } else { b.p.ink1 });
    b.hit(k, r, Role::Button, label, action, Behavior::Click);
    b.focus_ring(k, r, round);
}

/// "Getting 40 %", while a wallpaper's files are on their way.
fn getting_label(app: &App, i: usize) -> Option<String> {
    let getting = crate::editing::wallpapers::getting(app, i).filter(|getting| getting.error.is_none())?;
    Some(format!("Getting {} %", 100 * getting.got / getting.of.max(1)))
}

fn shown_kind(w: &crate::library::Wallpaper) -> &'static str {
    if w.error.is_none() && [".mp4", ".mkv", ".webm", ".mov", ".m4v"].iter().any(|ext| w.name.to_lowercase().ends_with(ext)) {
        Kind::Video.label()
    } else {
        w.kind_label()
    }
}

fn theme_edit(w: &crate::library::Wallpaper, path: &str, label: &str) -> Edit {
    Edit::new(
        DocId::Studio,
        format!("/theme:{}{path}", token(&w.dir.display().to_string())),
        label,
    )
}

pub fn details(app: &App, b: &mut B, c: &mut Col) {
    let windowed = app.panel.as_ref().is_some_and(|state| state.windowed);
    let Some(i) = app
        .nav
        .wallpaper
        .or_else(|| (0..app.library.items.len()).find(|&i| app.wallpaper_enabled() && is_shown(app, i)))
        .filter(|&i| i < app.library.items.len())
    else {
        heading(app, b, c, "Windows background", "Glaze isn\u{2019}t drawing a wallpaper", windowed);
        let r = Rect::new(c.x, c.y + b.px(8.0), c.w, c.w * 9.0 / 16.0);
        b.fill(r, b.px(radius::CONTROL), b.p.fill);
        windows_picture(app, b, r);
        c.y = r.bottom + b.px(12.0);
        return;
    };
    let w = &app.library.items[i];
    let applied = is_shown(app, i) && app.wallpaper_enabled();
    let kind = shown_kind(w);
    heading(app, b, c, &w.name, &if let Some(displays) = shown_where(app, i) {
        format!("{kind} \u{b7} {displays}")
    } else if applied { format!("{kind} \u{b7} On your desktop") } else { format!("{kind} \u{b7} {}", w.category()) }, windowed);
    let pic = Rect::new(c.x, c.y + b.px(8.0), c.w, c.w * 9.0 / 16.0);
    thumbnail(app, b, pic, i);
    c.y = pic.bottom + b.px(12.0);
    // Use, Edit, a heart, and everything else in the "\u{2026}" menu.
    let blocked = crate::builder::cannot_edit(w);
    let h = height(b, 34.0);
    let gap = b.px(8.0);
    let more = Rect::new(c.right() - h, c.y, h, h);
    let heart = Rect::new(more.left - gap - h, c.y, h, h);
    let edit = Action::Panel(Command::Builder(crate::builder::Command::Edit(i)));
    let room = heart.left - gap - c.x;
    if applied {
        // Already on the desktop: that's a state, so Edit is the one action.
        button(b, Rect::new(c.x, c.y, room, h), "Edit", None, false, blocked.is_none(), edit);
    } else {
        let half = (room - gap) / 2.0;
        button(b, Rect::new(c.x, c.y, half, h), "Use", None, true, w.error.is_none(), Action::UseWallpaper(i));
        button(b, Rect::new(c.x + half + gap, c.y, half, h), "Edit", None, false, blocked.is_none(), edit);
    }
    let loved = is_favourite(app, w);
    b.icon_button(key("panel-wallpaper-favourite"), heart, glaze_ui::controls::Glyph::from(glaze_ui::icons::Icon::Heart),
        if loved { "Remove from favorites" } else { "Add to favorites" }, loved, true, Action::Favourite(i));
    let menu = card_menu(app, i).into_iter().filter(|row| !matches!(row, MenuItem::Item { action: Action::UseWallpaper(_) | Action::Favourite(_) | Action::Panel(_), .. })
        || matches!(row, MenuItem::Item { action: Action::Panel(Command::WallpaperLook(_)), .. })).collect();
    b.icon_button(key("panel-wallpaper-more"), more, glaze_ui::controls::Glyph::from(glaze_ui::icons::Icon::More), "More actions", false, true, Action::Menu(menu));
    c.y = more.bottom + b.px(6.0);
    let failed = crate::editing::wallpapers::getting(app, i).and_then(|getting| getting.error.as_deref());
    if let Some(why) = failed {
        notice(b, c, &format!("Its files ({}) didn\u{2019}t arrive: {why}. Glaze keeps trying.", glaze_theme::media::size_label(w.missing)));
    } else if let Some(why) = getting_label(app, i) {
        notice(b, c, &format!("{why} of {}", glaze_theme::media::size_label(w.missing)));
    } else if let Some(why) = blocked {
        notice(b, c, why);
    }
    if w.workshop {
        workshop(app, b, c, i);
    }
    if w.error.is_none() && w.origin != Origin::Workshop {
        let theme = crate::panel::saving::theme_value(app, w);
        let mouse = w.interactive.map(|fallback| {
            theme.pointer("/wallpaper/interactive").and_then(Value::as_bool).unwrap_or(fallback)
        });
        // A built-in one is changed through a copy, so its choices only show there.
        if w.editable() && (w.kind.is_some_and(Kind::uses_fit) || mouse.is_some()) {
            group(b, c, "", |b, c| {
                if w.kind.is_some_and(Kind::uses_fit) {
                    let current = theme.pointer("/wallpaper/fit").and_then(Value::as_str).unwrap_or("cover");
                    select(b, c, "Fit", json!(current), theme_edit(w, "/wallpaper/fit", "Fit"),
                        FITS.iter().map(|(v, l)| (json!(v), (*l).to_owned())).collect());
                }
                if let Some(on) = mouse {
                    toggle(b, c, "React to the mouse", "", on,
                        Action::Toggle(theme_edit(w, "/wallpaper/interactive", "React to the mouse"), on));
                }
            });
        }
        // What decides the look, one click from where it's edited.
        group(b, c, "", |b, c| {
            let (value, caption, action) = match (w.brings_look, w.editable()) {
                (true, true) => ("From this wallpaper", "Your own choices still win", Action::Panel(Command::WallpaperLook(i))),
                (true, false) => ("From this wallpaper", "Your own choices still win", open(Page::Look)),
                (false, _) => ("Yours", "", open(Page::Look)),
            };
            row(b, c, None, "Look", value, caption, None, action);
        });
        if w.kind == Some(Kind::App) && w.editable() {
            group(b, c, "App", |b, c| {
                let args = theme
                    .pointer("/wallpaper/args")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "))
                    .unwrap_or_default();
                field(app, b, c, FieldId::Text(DocId::Studio, format!("/app_args/{}", token(&w.id)).into()),
                    "Arguments", "{hwnd} is the wallpaper window", &args);
            });
        }
    }
    if let Some(credit) = &w.credit {
        let who = [credit.author.as_deref(), credit.license.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" \u{b7} ");
        let note = if credit.noncommercial { "Free for personal use" } else { "" };
        group(b, c, "Credit", |b, c| match &credit.source {
            Some(source) => row(b, c, None, &who, "", note, None, Action::Open(source.clone())),
            None => notice(b, c, &who),
        });
    }
    if w.error.is_none() && w.origin != Origin::Workshop {
        crate::ui::anchor(app, "per_wallpaper", c.view, c.y);
        group(b, c, "Performance", |b, c| {
            let base = format!("/engine/wallpapers/{}", token(&w.id));
            segments(b, c, "Graphics card",
                app.get(DocId::Config, &format!("{base}/gpu")).cloned().unwrap_or(Value::Null),
                Edit::new(DocId::Config, format!("{base}/gpu"), "Wallpaper graphics card"),
                vec![
                    (Value::Null, "Same as Settings".into()),
                    (json!("integrated"), "Integrated".into()),
                    (json!("high-performance"), "High performance".into()),
                    (json!("auto"), "Windows' choice".into()),
                ],
            );
            super::settings::frame_cap(app, b, c, &format!("{base}/fps"), "Same as Settings");
        });
    }
}

/// What its maker lets you set, what of it isn't shown, and the way to its page.
fn workshop(app: &App, b: &mut B, c: &mut Col, i: usize) {
    use glaze_workshop::Control;
    let w = &app.library.items[i];
    let settings = crate::editing::workshop::settings(app, &w.dir);
    if !settings.is_empty() {
        group(b, c, "Its own settings", |b, c| {
            for setting in &settings {
                let edit = crate::editing::workshop::edit(w, setting);
                let label = &setting.label;
                let value = app.pending_value.as_ref().filter(|(pending, _)| pending.path == edit.path).map_or(&setting.value, |(_, value)| value);
                match &setting.control {
                    Control::Switch => {
                        let on = value.as_bool().unwrap_or(false);
                        toggle(b, c, label, "", on, Action::Toggle(edit, on));
                    }
                    Control::Slider { min, max, step } => {
                        let value = value.as_f64().unwrap_or(*min);
                        let places = if *step >= 1.0 { 0 } else { 2 };
                        crate::panel::material::row(b, c, label, value, (*min, *max, *step), &format!("{value:.places$}"), edit);
                    }
                    Control::Choice(options) => select(b, c, label, value.clone(), edit, options.clone()),
                    Control::Color => {
                        let r = Rect::new(c.x, c.y, c.w, height(b, 28.0));
                        text(b, r, label, 13.0, 400, b.p.ink1, Align::Start);
                        c.y = r.bottom;
                        crate::ui::swatches(app, b, c, &edit, Some(value), None, &crate::panel::colors::HIGHLIGHTS);
                    }
                    Control::Text => field(app, b, c, FieldId::Text(DocId::Studio, edit.path.clone()), label, "", value.as_str().unwrap_or("")),
                }
            }
            action_button(b, c, "Reset to its maker\u{2019}s settings", Action::Panel(Command::ResetWorkshop(i)));
        });
    }
    let about = crate::editing::workshop::about(app, &w.dir);
    if about.page.is_none() && about.missing.is_empty() {
        return;
    }
    group(b, c, WORKSHOP, |b, c| {
        if !about.missing.is_empty() {
            crate::panel::controls::info_row(b, c, glyph::ALERT, "Not shown", &about.missing.join(", "));
        }
        if let Some(page) = &about.page {
            row(b, c, None, "Its page in the Workshop", "", "", None, Action::Open(page.clone()));
        }
    });
}

/// The details' name: a page title of its own in the docked panel, quieter beside the grid.
fn heading(app: &App, b: &mut B, c: &mut Col, name: &str, meta: &str, windowed: bool) {
    if !windowed {
        return page_title(app, b, c, name, meta);
    }
    text(b, Rect::new(c.x, c.y, c.w, height(b, 28.0)), name, 18.0, 600, b.p.ink1, Align::Start);
    c.y += height(b, 28.0);
    text(b, Rect::new(c.x, c.y, c.w, height(b, 20.0)), meta, 13.0, 400, b.p.ink3, Align::Start);
    c.y += height(b, 20.0);
}

pub fn can_add(app: &App) -> bool {
    matches!(&app.overlay, Some(Overlay::AddWallpaper { source: Some(Source::Web), .. }) if !app.text(&FieldId::AddUrl).trim().is_empty())
        || matches!(&app.overlay, Some(Overlay::AddWallpaper { picked: Some(path), .. }) if !path.is_empty())
}

pub fn use_now(app: &App) -> bool {
    app.text(&FieldId::Text(DocId::Studio, "/add_use_now".into())) != "false"
}

const FITS: [(&str, &str); 4] = [
    ("cover", "Fill"),
    ("contain", "Fit"),
    ("stretch", "Stretch"),
    ("center", "Center"),
];

pub fn add(app: &App, b: &mut B, c: &mut Col) {
    page_title(app,
        b,
        c,
        "Add a wallpaper",
        "Pictures, live sources and your own apps",
    );
    let (source, picked) = match &app.overlay {
        Some(Overlay::AddWallpaper { source, picked }) => (*source, picked.as_deref()),
        _ => (None, None),
    };
    if source.is_none() {
        group(b, c, "From", |b, c| {
            for (kind, icon, label, caption) in [
                (
                    Source::File,
                    glyph::FILE,
                    "A file",
                    "Picture, video, shader or 3D scene",
                ),
                (
                    Source::Folder,
                    glyph::FOLDER,
                    "A folder",
                    "A slideshow of pictures",
                ),
                (
                    Source::Web,
                    glaze_ui::icons::Icon::Globe.into(),
                    "A web page",
                    "A link or an HTML file",
                ),
                (
                    Source::App,
                    glyph::APP,
                    "An app",
                    "A program drawn as your wallpaper",
                ),
            ] {
                row(
                    b,
                    c,
                    Some(icon),
                    label,
                    "",
                    caption,
                    Some(source == Some(kind)),
                    Action::AddSource(kind),
                );
            }
        });
    }
    if source == Some(Source::Web) {
        group(b, c, "Web page", |b, c| {
            field(
                app,
                b,
                c,
                FieldId::AddUrl,
                "Address",
                "https://example.com",
                "",
            );
            action_button(b, c, "Choose an HTML file", Action::AddChoose(Source::Web));
        });
    }
    if let Some(source) = source {
        group(b, c, "Source", |b, c| {
            let label = match source {
                Source::File => "File",
                Source::Folder => "Folder",
                Source::Web => "Web page",
                Source::App => "App",
            };
            let value = picked.unwrap_or_else(|| app.text(&FieldId::AddUrl));
            notice(b, c, label);
            let shown = if picked.is_some() {
                std::path::Path::new(value)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(value)
            } else {
                value
            };
            notice(b, c, shown);
            let r = Rect::new(c.x, c.y + b.px(4.0), c.w, b.px(30.0));
            button(b, r, "Change", None, false, true, Action::AddBack);
            c.y = r.bottom + b.px(8.0);
            let r = Rect::new(c.x, c.y, c.w, c.w * 0.56);
            source_preview(app, b, r, source, value);
            c.y = r.bottom + b.px(8.0);
        });
    }
    if source.is_some() {
        group(
            b,
            c,
            if source == Some(Source::App) {
                "The app"
            } else {
                "Details"
            },
            |b, c| {
                field(app, b, c, FieldId::AddName, "Name", "My wallpaper", "");
                if source == Some(Source::App) {
                    field(
                        app,
                        b,
                        c,
                        FieldId::AddArgs,
                        "Arguments",
                        "--embed {hwnd}",
                        "",
                    );
                    notice(
                        b,
                        c,
                        "{hwnd} becomes the wallpaper window. The app must support being embedded.",
                    );
                    select(
                        b,
                        c,
                        "Presets",
                        Value::Null,
                        Edit::new(DocId::Studio, "/add_args_preset", "Arguments"),
                        vec![
                            (Value::Null, "Choose a preset".into()),
                            (json!(crate::library::UNITY_ARGS), "Unity player".into()),
                            (json!("--embed {hwnd}"), "Embed window".into()),
                            (json!(""), "No arguments".into()),
                        ],
                    );
                } else if matches!(source, Some(Source::File | Source::Folder)) {
                    let value = app.text(&FieldId::Text(DocId::Studio, "/add_fit".into()));
                    let image = source_image(
                        app,
                        source.unwrap(),
                        picked.unwrap_or_else(|| app.text(&FieldId::AddUrl)),
                        (640, 360),
                    );
                    crate::panel::specimens::fit_tiles(
                        app,
                        b,
                        c,
                        if value.is_empty() { "cover" } else { value },
                        Edit::new(DocId::Studio, "/add_fit", "Fit"),
                        image,
                    );
                }
                let on = use_now(app);
                toggle(
                    b,
                    c,
                    "Use it now",
                    "",
                    on,
                    Action::Set(
                        Edit::new(DocId::Studio, "/add_use_now", "Use it now"),
                        json!(!on),
                    ),
                );
            },
        );
    }
}

fn source_preview(app: &App, b: &mut B, r: Rect, source: Source, value: &str) {
    b.fill(r, b.px(radius::CONTROL), b.p.fill);
    let image = source_image(app, source, value, (r.width() as u32, r.height() as u32));
    if let Some(image) = image {
        if source == Source::App {
            let icon = Rect::new(
                r.left + (r.width() - b.px(48.0)) / 2.0,
                r.top + b.px(22.0),
                b.px(48.0),
                b.px(48.0),
            );
            crate::stage::image_round(b, icon, &image, 1.0, b.px(6.0));
        } else {
            let fit = app.text(&FieldId::Text(DocId::Studio, "/add_fit".into()));
            if fit == "stretch" {
                b.list.ops.push(glaze_ui::Op::RoundedImage {
                    rect: r,
                    image,
                    opacity: 1.0,
                    source: None,
                    radius: b.px(8.0),
                });
            } else if fit == "contain" || fit == "center" {
                let factor = (r.width() / image.width as f32).min(r.height() / image.height as f32);
                let (w, h) = (image.width as f32 * factor, image.height as f32 * factor);
                crate::stage::image_round(
                    b,
                    Rect::new(
                        r.left + (r.width() - w) / 2.0,
                        r.top + (r.height() - h) / 2.0,
                        w,
                        h,
                    ),
                    &image,
                    1.0,
                    b.px(4.0),
                );
            } else {
                crate::stage::image_round(b, r, &image, 1.0, b.px(8.0));
            }
            return;
        }
    } else {
        b.icon(
            Rect::new(r.left, r.top, r.width(), r.height() * 0.65),
            if source == Source::App {
                glyph::APP
            } else if source == Source::Web {
                glyph::WALLPAPERS
            } else {
                glyph::PHOTO
            },
            32.0,
            b.p.ink2,
        );
    }
    text(
        b,
        Rect::new(
            r.left + b.px(12.0),
            r.top + r.height() * 0.65,
            r.width() - b.px(24.0),
            b.px(28.0),
        ),
        if source == Source::App {
            "App window"
        } else if source == Source::Web {
            "Web page"
        } else {
            "Source preview"
        },
        13.0,
        500,
        b.p.ink2,
        Align::Center,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_applies_at_once_and_favourites_and_chips_narrow_the_grid() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::window_app(true, &ui, (1440, 960));
        app.run(Action::Panel(Command::Open(Page::Wallpapers)));
        let cards = |app: &mut App, ui: &mut glaze_ui::Ui| -> Vec<usize> {
            crate::goldens::shot(app, ui);
            app.frame.targets.iter()
                .filter_map(|t| match t.action { Action::UseWallpaper(i) => Some(i), _ => None }).collect()
        };
        let all = cards(&mut app, &mut ui);
        let next = *all.iter().find(|&&i| !app.library.items[i].active).unwrap();
        // Looking at another one's details, then using it: the pane goes back to the applied one.
        app.run(Action::Panel(Command::Wallpaper(all[0])));
        app.run(Action::UseWallpaper(next));
        assert_eq!(app.library.active(), Some(next));
        assert_eq!(app.nav.wallpaper, None);
        app.run(Action::Undo);
        assert_ne!(app.library.active(), Some(next));

        assert!(!filters(&app).iter().any(|(f, _)| *f == Filter::Favourites));
        app.run(Action::Favourite(next));
        app.run(Action::WallpaperFilter(Filter::Favourites));
        assert_eq!(cards(&mut app, &mut ui), [next]);
        let category = app.library.items[next].category().to_owned();
        app.run(Action::WallpaperFilter(Filter::Category(category.clone())));
        let shown = cards(&mut app, &mut ui);
        assert!(shown.len() < all.len() && shown.iter().all(|&i| app.library.items[i].category() == category));
        app.run(Action::Favourite(next));
        assert!(!is_favourite(&app, &app.library.items[next]));
    }
    #[test]
    fn each_display_can_have_its_own_wallpaper_and_all_displays_takes_them_back() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::window_app(true, &ui, (1440, 960));
        // The fixture's main display is the right one.
        let (right, left) = (0, 1);
        let name = |app: &App, i: usize| app.library.items[i].apply_as.clone();
        let set = |app: &App| -> (String, Value) {
            (
                // The fixture spells its own path with a forward slash.
                app.get(DocId::Config, "/theme").and_then(Value::as_str).unwrap().replace("themes/", "themes\\"),
                app.get(DocId::Config, "/display_themes").cloned().unwrap_or(Value::Null),
            )
        };
        let first = app.library.active().unwrap();
        let mut others = (0..app.library.items.len()).filter(|&i| i != first && app.library.items[i].error.is_none());
        let (a, b) = (others.next().unwrap(), others.next().unwrap());
        let on = |app: &mut App, display: Option<usize>, i: usize| {
            app.run(Action::Panel(Command::WallpaperDisplay(display)));
            app.run(Action::UseWallpaper(i));
            assert!(is_shown(app, i));
        };

        on(&mut app, Some(left), a);
        assert_eq!(set(&app), (name(&app, first), json!({ "\\\\.\\DISPLAY2": name(&app, a) })));
        assert_eq!(shown_where(&app, a).as_deref(), Some("Left display"));
        assert_eq!(shown_where(&app, first).as_deref(), Some("Right display"));
        // The other display keeps what it shows when the main one changes.
        on(&mut app, Some(right), b);
        assert_eq!(set(&app), (name(&app, b), json!({ "\\\\.\\DISPLAY2": name(&app, a) })));
        on(&mut app, Some(left), b);
        assert_eq!(set(&app), (name(&app, b), Value::Null), "the same one everywhere needs no exception");
        on(&mut app, Some(right), a);
        assert_eq!(set(&app), (name(&app, a), json!({ "\\\\.\\DISPLAY2": name(&app, b) })), "nor does it follow along");
        on(&mut app, None, a);
        assert_eq!(set(&app), (name(&app, a), Value::Null));
        app.run(Action::Undo);
        assert_eq!(set(&app).1, json!({ "\\\\.\\DISPLAY2": name(&app, b) }));
        assert!(glaze_config::Config::parse(&json!({ "display_themes": set(&app).1 }).to_string()).is_ok());
        // Set by number, before Windows knew the display by a lasting name.
        app.display_ids[left] = "lasting".into();
        assert_eq!(shown_where(&app, b).as_deref(), Some("Left display"));
        on(&mut app, Some(left), a);
        assert_eq!(set(&app).1, Value::Null, "the main one again");
    }
    #[test]
    fn the_rotate_button_says_how_often_and_its_menu_sets_the_rest() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::window_app(true, &ui, (1440, 960));
        app.run(Action::Panel(Command::Open(Page::Wallpapers)));
        // Runs a row of the menu under the button with this label, and returns the rows it had.
        let mut choose = |app: &mut App, button: &str, row: &str| -> usize {
            let built = crate::panel::build(app, &mut ui.text);
            let at = built.list.hits.iter().find(|hit| &*hit.label == button).expect(button).rect;
            let rows = built.targets.iter().find_map(|t| match &t.action {
                Action::Menu(rows) if t.rect == at => Some(rows.clone()),
                _ => None,
            }).expect("a menu");
            let action = rows.iter().find_map(|r| match r {
                MenuItem::Item { label, action, .. } if label == row => Some(action.clone()),
                _ => None,
            }).expect(row);
            app.run(action);
            rows.len()
        };
        let config = |app: &App| {
            serde_json::from_value::<glaze_config::Rotation>(app.get(DocId::Config, "/rotation").unwrap().clone()).unwrap()
        };
        let off = choose(&mut app, "Rotate", "Every hour");
        assert_eq!(config(&app), glaze_config::Rotation { every: 60, ..Default::default() });
        let on = choose(&mut app, "Every hour", "From all wallpapers");
        assert!(on > off, "where from and in what order only matter once it is on");
        choose(&mut app, "Every hour", "Random order");
        assert_eq!(config(&app), glaze_config::Rotation { every: 60, from: glaze_config::RotateFrom::All, shuffle: false });
        choose(&mut app, "Every hour", "Never");
        assert_eq!(config(&app).every, 0);
    }
    #[test]
    fn use_now_changes_the_only_creation_primary_without_saving_a_preference() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(crate::panel::State::default());
        app.size = (480, 760);
        app.run(Action::AddWallpaper);
        app.overlay = Some(Overlay::AddWallpaper {
            source: Some(Source::Web),
            picked: None,
        });
        app.texts
            .insert(FieldId::AddUrl, "https://example.com/wallpaper".into());
        let version = app.docs.version;
        assert!(use_now(&app));
        let built = crate::panel::build(&app, &mut ui.text);
        assert_eq!(
            built
                .targets
                .iter()
                .filter(|t| matches!(t.action, Action::AddCommit(_)))
                .count(),
            1
        );
        assert!(
            built
                .targets
                .iter()
                .any(|t| t.action == Action::AddCommit(true))
        );
        app.run(Action::Set(
            Edit::new(DocId::Studio, "/add_use_now", "Use it now"),
            json!(false),
        ));
        assert!(!use_now(&app));
        let built = crate::panel::build(&app, &mut ui.text);
        assert!(
            built
                .targets
                .iter()
                .any(|t| t.action == Action::AddCommit(false))
        );
        assert_eq!(app.docs.version, version);
        app.run(Action::AddWallpaper);
        assert!(use_now(&app));
    }
}

fn source_image(
    app: &App,
    source: Source,
    value: &str,
    size: (u32, u32),
) -> Option<std::sync::Arc<glaze_ui::Image>> {
    let path = std::path::Path::new(value);
    let file = if source == Source::Folder {
        let mut folders = app.folders.borrow_mut();
        if !folders.contains_key(path) {
            let folder = path.to_owned();
            folders.insert(folder.clone(), None);
            app.work(move || {
                let first = std::fs::read_dir(&folder).into_iter().flatten().flatten()
                    .map(|e| e.path()).filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                        ["png", "jpg", "jpeg", "bmp", "webp"].contains(&e.to_lowercase().as_str())
                    })).min();
                (folder, first)
            }, |app, (folder, first)| {
                app.folders.borrow_mut().insert(folder, first);
            });
        }
        folders.get(path).cloned().flatten()
    } else {
        Some(path.to_path_buf())
    };
    if source == Source::App {
        crate::panel::icons::image(app, value)
    } else {
        file.as_ref()
            .and_then(|p| app.images.borrow_mut().get(p, size))
    }
}
