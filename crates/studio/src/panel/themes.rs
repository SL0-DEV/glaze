//! Ready-made themes: one click sets the colors, glass and shape of the bars, widgets, menus,
//! windows and apps, and the wallpaper the theme was made for. Pointing at a card previews it on
//! the desktop. A theme only writes the look (and the wallpaper), so which bars and widgets are
//! there, the font and the icons stay as they are; Look then fine-tunes the result.
//! The themes themselves are in `glaze_config::themes`.

use glaze_config::look::Style::{Liquid, Oneui};
use glaze_config::themes::{THEMES, Theme, color};
use glaze_config::{Color, Look};
use glaze_ui::color_row::popover::Hsv;
use glaze_ui::controls::{Align, Behavior, key};
use glaze_ui::{Rect, Rgba, Role};
use serde_json::{Value, json};

use super::Page;
use super::controls::{button, card_label_top, card_picture, card_selection, applied_badge, chips, font, height, page_title, text};
use super::tokens::radius;
use crate::actions::Action;
use crate::app::App;
use crate::docs::{DocId, Op, apply_op};
use crate::theme::glyph;
use crate::ui::{B, Col};

fn ink(rgb: u32, alpha: f32) -> Rgba {
    Rgba::rgb8(color(rgb).0, alpha)
}

fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (a.luminance() + 0.05, b.luminance() + 0.05);
    a.max(b) / a.min(b)
}

/// The wallpaper `theme` was made for in the library, when it is there.
fn wallpaper_index(theme: &Theme, app: &App) -> Option<usize> {
    app.library.items.iter().position(|w| w.id == theme.wallpaper && w.origin == crate::library::Origin::Bundled && w.error.is_none())
}

/// Two themes out of the wallpaper on the desktop: its own hue for the surfaces, and its most
/// striking color, made light or dark enough to read on them.
fn from_wallpaper(app: &App) -> Option<[Theme; 2]> {
    let i = app.library.active()?;
    let found = {
        let state = app.panel.as_ref()?;
        let mut cache = state.themes.colors.borrow_mut();
        let dir = &app.library.items[i].dir;
        if cache.as_ref().is_none_or(|(of, _)| of != dir) {
            let image = super::specimens::wallpaper_image(app, &app.library.items[i])?;
            *cache = Some((dir.clone(), super::color_card::picture_colors(&image, 5)));
        }
        cache.as_ref()?.1.clone()
    };
    let hues: Vec<Hsv> = found.iter().map(|rgb| Hsv::from_rgb(*rgb)).collect();
    let vivid = *hues.iter().max_by(|a, b| (a.saturation * a.value).total_cmp(&(b.saturation * b.value)))?;
    let packed = |hue: f32, saturation: f32, value: f32| {
        let [r, g, b] = Hsv { hue, saturation, value, ..vivid }.rgb();
        u32::from_be_bytes([0, r, g, b])
    };
    let base = hues.first().copied().unwrap_or(vivid);
    let gray = base.saturation.min(1.0);
    let make = |dark: bool| {
        let shade = |value: f32, most: f32| packed(base.hue, gray.min(most), value);
        let surface = if dark { shade(0.15, 0.45) } else { shade(0.97, 0.05) };
        // A dark picture still has a hue: bring it up, then step toward white or black until it
        // can carry a control on the surface.
        let readable = |mut hsv: Hsv| {
            hsv.value = hsv.value.max(0.68);
            if hsv.saturation > 0.12 {
                hsv.saturation = hsv.saturation.max(0.5);
            }
            (0..=20).map(|step| {
                let t = step as f32 / 20.0;
                if dark {
                    packed(hsv.hue, hsv.saturation * (1.0 - t * 0.7), hsv.value + (1.0 - hsv.value) * t)
                } else {
                    packed(hsv.hue, hsv.saturation + (1.0 - hsv.saturation) * t * hsv.saturation, hsv.value * (1.0 - t * 0.8))
                }
            }).find(|rgb| contrast(color(*rgb), color(surface)) >= 4.5).unwrap_or(if dark { 0xffffff } else { 0x202020 })
        };
        let mut more = [readable(vivid); 4];
        for (slot, hsv) in more.iter_mut().zip(hues.iter().filter(|hsv| **hsv != vivid)) {
            *slot = readable(*hsv);
        }
        Theme {
            id: if dark { "yours-dark" } else { "yours-light" },
            name: if dark { "Your Wallpaper, Dark" } else { "Your Wallpaper, Light" },
            style: Liquid,
            surface,
            title: if dark { shade(0.11, 0.45) } else { shade(0.93, 0.07) },
            line: if dark { shade(0.32, 0.35) } else { shade(0.82, 0.10) },
            text: if dark { shade(0.96, 0.04) } else { shade(0.14, 0.35) },
            accent: readable(vivid),
            more,
            clarity: 0.3,
            corners: 20.0,
            wallpaper: "",
        }
    };
    Some([make(true), make(false)])
}

/// The theme as agents see it.
pub fn about(app: &App, theme: &Theme) -> Value {
    let mut about = json!({
        "id": theme.id, "name": theme.name, "appearance": if theme.dark() { "dark" } else { "light" },
        "style": theme.style, "surface": color(theme.surface).hex(), "highlight": color(theme.accent).hex(),
    });
    if let Some(i) = wallpaper_index(&theme, app) {
        about["wallpaper"] = json!(app.library.items[i].name);
    }
    about
}

/// Every theme this PC can use, the ones out of its own wallpaper first.
pub fn all(app: &App) -> Vec<Theme> {
    from_wallpaper(app).into_iter().flatten().chain(THEMES.iter().copied()).collect()
}

/// The theme an agent or a card names: by id, else by name.
pub fn find(app: &App, asked: &str) -> Option<Theme> {
    let asked = asked.trim();
    all(app).into_iter().find(|theme| theme.id.eq_ignore_ascii_case(asked) || theme.name.eq_ignore_ascii_case(asked))
}

fn look(app: &App) -> Look {
    app.get(DocId::Config, "/look").and_then(|look| serde_json::from_value(look.clone()).ok()).unwrap_or_default()
}

/// The id of the theme on the desktop, when it is one of these.
pub fn current(app: &App) -> Option<&'static str> {
    let look = look(app);
    all(app).into_iter().find(|theme| theme.on(&look)).map(|theme| theme.id)
}

/// What using `theme` writes. `wallpaper`: also put its wallpaper on every display.
pub fn ops(app: &App, theme: &Theme, wallpaper: bool) -> Vec<Op> {
    let op = |path: &str, value: Value| Op { doc: DocId::Config, path: path.into(), value: Some(value) };
    let mut ops = vec![op("/look", serde_json::to_value(theme.look(&look(app))).expect("a look is plain JSON"))];
    if let Some(i) = wallpaper_index(&theme, app).filter(|_| wallpaper) {
        ops.extend(crate::editing::wallpapers::placing_on(app, &app.library.items[i].apply_as, None));
        if !app.wallpaper_enabled() {
            ops.push(op("/wallpaper_enabled", json!(true)));
        }
    }
    ops
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Filter {
    #[default]
    All,
    Dark,
    Light,
    Glass,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Puts a theme on the desktop, by id.
    Use(&'static str),
    Filter(Filter),
    /// Whether themes leave the wallpaper alone.
    Keep(bool),
}

#[derive(Debug, Default)]
pub struct State {
    filter: Filter,
    keep: bool,
    /// The wallpaper's colors, by its folder.
    colors: std::cell::RefCell<Option<(std::path::PathBuf, Vec<[u8; 3]>)>>,
}

fn keep(app: &App) -> bool {
    app.panel.as_ref().is_some_and(|panel| panel.themes.keep)
}

pub fn run(app: &mut App, command: Command) {
    let Some(panel) = &mut app.panel else { return };
    match command {
        Command::Filter(filter) => panel.themes.filter = filter,
        Command::Keep(keep) => panel.themes.keep = keep,
        Command::Use(id) => {
            super::pick_client::end_preview();
            let Some(theme) = find(app, id) else { return };
            let ops = ops(app, &theme, !keep(app));
            let before = app.docs.undo_count();
            app.apply(&format!("Use {}", theme.name), ops);
            if app.docs.undo_count() > before {
                glaze_telemetry::used(glaze_telemetry::Feature::Theme);
                app.toast_undo(format!("Using {}", theme.name));
            }
        }
    }
    app.dirty = true;
}

/// Shows a theme on the whole desktop without changing any file.
pub fn preview(app: &App, id: &str) -> bool {
    let Some(theme) = find(app, id) else { return false };
    let mut changes = ops(app, &theme, !keep(app));
    changes.extend(crate::look::projection_after(&app.docs, &changes));
    let [config, bars, widgets] = [DocId::Config, DocId::Bars, DocId::Widgets].map(|doc| {
        let mut raw = app.docs.doc(doc).raw.clone();
        for op in changes.iter().filter(|op| op.doc == doc) {
            apply_op(&mut raw, op);
        }
        raw
    });
    let shown = wallpaper_index(&theme, app).filter(|_| !keep(app)).or_else(|| app.library.active());
    let wallpaper = shown.map(|i| &app.library.items[i]);
    let value = wallpaper.map(|w| super::saving::theme_value(app, w));
    super::pick_client::preview_snapshot(
        app, &config, &bars, &widgets, value.as_deref().unwrap_or(&Value::Null), wallpaper.map(|w| w.dir.as_path()),
    )
}

pub fn view(app: &App, b: &mut B, c: &mut Col) {
    let Some(panel) = &app.panel else { return };
    let h = height(b, 32.0);
    let tune_w = b.measure("Fine-tune", &font(b, 13.0, 500)).0 + b.px(48.0);
    let tune = Rect::new(c.right() - tune_w, c.y, tune_w, h);
    button(b, tune, "Fine-tune", Some(glyph::SLIDERS), false, true, Action::Panel(super::Command::Open(Page::Look)));
    page_title(app, b, c, "Themes", "One click changes the wallpaper, bars, widgets, windows and apps.");
    crate::ui::anchor(app, "themes", c.view, c.y);
    let labels = ["With its wallpaper", "Keep my wallpaper"];
    let w = b.segmented_width(&labels).min(c.w);
    // Beside the filters where there is room, else above them.
    let beside = c.w - w >= b.px(300.0 * b.t.text_scale);
    let r = Rect::new(if beside { c.right() - w } else { c.x }, c.y, w, height(b, 30.0));
    b.segmented(key("themes-wallpaper"), r, &labels, Some(usize::from(panel.themes.keep)), "Wallpaper", true, |i| {
        Action::Panel(super::Command::Themes(Command::Keep(i == 1)))
    });
    if !beside {
        c.y = r.bottom + b.px(10.0);
    }
    let filters = [(Filter::All, "All"), (Filter::Dark, "Dark"), (Filter::Light, "Light"), (Filter::Glass, "Glass")]
        .map(|(filter, label)| (label.to_owned(), panel.themes.filter == filter, Action::Panel(super::Command::Themes(Command::Filter(filter)))));
    chips(b, c, "themes-filter", filters.into());
    let shown: Vec<_> = all(app).into_iter().filter(|theme| match panel.themes.filter {
        Filter::All => true,
        Filter::Dark => theme.dark(),
        Filter::Light => !theme.dark(),
        Filter::Glass => theme.style == Liquid,
    }).collect();
    cards(app, b, c, &shown, 280.0);
    let full = c.w;
    c.w = c.w.min(b.px(760.0));
    crate::ui::anchor(app, "presets", c.view, c.y);
    super::presets::view(app, b, c);
    c.w = full;
}

/// A few themes for the home page, with the way to all of them.
pub fn strip(app: &App, b: &mut B, c: &mut Col) {
    super::controls::cards_section(b, c, "Themes", |b, c| {
        let look = look(app);
        let mut few: Vec<_> = THEMES.iter().copied().take(8).collect();
        // The one in use comes first, so the home page shows it.
        if let Some(on) = all(app).into_iter().find(|theme| theme.on(&look)) {
            few.retain(|theme| theme.id != on.id);
            few.insert(0, on);
        }
        few.truncate(6);
        cards(app, b, c, &few, 150.0);
        super::editors::action_button(b, c, "All themes", Action::Panel(super::Command::Open(Page::Themes)));
    });
}

/// `least`: how narrow a card may get.
fn cards(app: &App, b: &mut B, c: &mut Col, themes: &[Theme], least: f32) {
    let look = look(app);
    let gap = b.px(16.0);
    let columns = ((c.w + gap) / (b.px(least * b.t.text_scale.min(1.4)) + gap)).floor().max(1.0) as usize;
    let width = (c.w - gap * (columns - 1) as f32) / columns as f32;
    let picture = width * 9.0 / 16.0;
    let row = picture + b.px(8.0) + height(b, 42.0) + b.px(16.0);
    for (n, theme) in themes.iter().enumerate() {
        let at = Rect::new(c.x + (n % columns) as f32 * (width + gap), c.y + (n / columns) as f32 * row, width, picture);
        card(app, b, at, theme, theme.on(&look));
    }
    c.y += themes.len().div_ceil(columns) as f32 * row;
}

fn card(app: &App, b: &mut B, r: Rect, theme: &Theme, on: bool) {
    let k = key(("theme", theme.id));
    let action = Action::Panel(super::Command::Themes(Command::Use(theme.id)));
    let hit = Rect::new(r.left, r.top, r.width(), r.height() + b.px(8.0) + height(b, 42.0));
    let wallpaper = wallpaper_index(&theme, app).filter(|_| !keep(app));
    let mut said = String::from(if theme.dark() { "Dark" } else { "Light" });
    if let Some(i) = wallpaper {
        said = format!("{said} \u{b7} {}", app.library.items[i].name);
    }
    super::choosers::preview_row(app, b, k, hit, action.clone());
    b.hit_checked(k, hit, Role::RadioButton, &format!("{}: {said}", theme.name), Some(on), action, Behavior::Click);
    if b.clip_rect().is_some_and(|clip| hit.bottom < clip.top || hit.top > clip.bottom) {
        return;
    }
    card_picture(b, r, b.hovered(k), |b, r| {
        if let Some(i) = wallpaper.or_else(|| app.library.active()) {
            super::editors::wallpapers::thumbnail(app, b, r, i);
        }
        miniature(b, r, theme);
    });
    b.focus_ring(k, hit, b.px(radius::CARD));
    if on {
        card_selection(b, r);
        applied_badge(b, r);
    }
    let top = card_label_top(b, r);
    let (dot, step) = (b.px(10.0), b.px(14.0));
    let dots = step * 5.0;
    text(b, Rect::new(r.left, top, (r.width() - dots - b.px(8.0)).max(1.0), height(b, 22.0)), theme.name, 13.0, 600, b.p.ink1, Align::Start);
    text(b, Rect::new(r.left, top + height(b, 21.0), r.width(), height(b, 19.0)), &said, 12.0, 400, b.p.ink3, Align::Start);
    for (n, rgb) in std::iter::once(theme.accent).chain(theme.more).enumerate() {
        let at = Rect::new(r.right - dots + n as f32 * step + (step - dot), top + (height(b, 22.0) - dot) / 2.0, dot, dot);
        b.fill(at, dot / 2.0, ink(rgb, 1.0));
    }
}

/// The desktop in small: a bar, an app's window, two widgets and a dock in the theme's colors.
fn miniature(b: &mut B, r: Rect, theme: &Theme) {
    let u = r.width() / 320.0;
    let at = |x: f32, y: f32, w: f32, h: f32| Rect::new(r.left + x * u, r.top + y * u, w * u, h * u);
    // The wallpaper isn't blurred here, so the glass is a little denser than on the desktop.
    let glass = ink(theme.surface, (1.0 - theme.clarity * 0.7).min(0.97));
    let strong = |alpha: f32| ink(theme.text, alpha);
    let round = theme.corners * 0.42 * u;
    let floating = matches!(theme.style, Liquid | Oneui);
    let label = |b: &mut B, r: Rect, words: &str, size: f32, weight: u16, align: Align| {
        let size = size * u / b.px(1.0) / b.t.text_scale;
        text(b, r, words, size, weight, strong(1.0), align);
    };

    let bar = if floating { at(6.0, 5.0, 308.0, 13.0) } else { at(0.0, 0.0, 320.0, 13.0) };
    b.fill(bar, if floating { round.min(6.5 * u) } else { 0.0 }, glass);
    let middle = bar.top + bar.height() / 2.0;
    let mark = |b: &mut B, x: f32, w: f32, rgb: Rgba| b.fill(Rect::new(r.left + x * u, middle - 1.5 * u, w * u, 3.0 * u), 1.5 * u, rgb);
    mark(b, 13.0, 3.0, ink(theme.accent, 1.0));
    mark(b, 20.0, 22.0, strong(0.75));
    mark(b, 47.0, 14.0, strong(0.4));
    label(b, Rect::new(bar.left, bar.top, bar.width(), bar.height()), "9:41", 7.0, 600, Align::Center);
    for (n, rgb) in theme.more[..3].iter().enumerate() {
        mark(b, 285.0 + n as f32 * 7.0, 3.0, ink(*rgb, 1.0));
    }

    // An app's window: title bar, sidebar with the chosen row, text and a button.
    let window = at(24.0, 32.0, 172.0, 104.0);
    let corner = round.min(8.0 * u);
    b.fill(window.inflate(0.75 * u), corner + 0.75 * u, ink(theme.line, 1.0));
    b.fill(window, corner, ink(theme.title, 1.0));
    b.fill(at(70.0, 44.0, 126.0, 92.0), corner, ink(theme.surface, 1.0));
    for (n, y) in [50.0, 61.0, 72.0, 83.0].into_iter().enumerate() {
        if n == 1 {
            b.fill(at(29.0, y - 3.5, 37.0, 10.0), 3.0 * u, ink(theme.accent, 0.26));
        }
        b.fill(at(33.0, y, 3.0, 3.0), 1.5 * u, ink(theme.more[n], 1.0));
        b.fill(at(39.0, y, [18.0, 22.0, 15.0, 20.0][n], 3.0), 1.5 * u, strong(if n == 1 { 0.95 } else { 0.55 }));
    }
    b.fill(at(79.0, 54.0, 52.0, 5.0), 2.5 * u, strong(0.95));
    for (y, w) in [(66.0, 104.0), (73.0, 92.0), (80.0, 98.0)] {
        b.fill(at(79.0, y, w, 3.0), 1.5 * u, strong(0.45));
    }
    for (n, rgb) in theme.more.iter().enumerate() {
        b.fill(at(79.0 + n as f32 * 18.0, 91.0, 14.0, 14.0), (theme.corners * 0.2).min(5.0) * u, ink(*rgb, 1.0));
    }
    b.fill(at(79.0, 115.0, 34.0, 12.0), (theme.corners * 0.42).min(6.0) * u, ink(theme.accent, 1.0));
    b.fill(at(118.0, 115.0, 30.0, 12.0), (theme.corners * 0.42).min(6.0) * u, ink(theme.line, 0.8));

    // Widgets: the time, and the week as bars.
    b.fill(at(212.0, 32.0, 84.0, 48.0), round, glass);
    label(b, at(212.0, 37.0, 84.0, 24.0), "9:41", 21.0, 600, Align::Center);
    b.fill(at(236.0, 66.0, 36.0, 3.0), 1.5 * u, strong(0.5));
    b.fill(at(212.0, 88.0, 84.0, 48.0), round, glass);
    for (n, tall) in [12.0, 20.0, 15.0, 27.0, 18.0, 23.0].into_iter().enumerate() {
        let rgb = if n == 3 { ink(theme.accent, 1.0) } else { strong(0.32) };
        b.fill(at(223.0 + n as f32 * 11.0, 127.0 - tall, 6.0, tall), 2.0 * u, rgb);
    }

    let dock = at(106.0, 152.0, 108.0, 21.0);
    b.fill(dock, round.min(10.5 * u), glass);
    for (n, rgb) in std::iter::once(theme.accent).chain(theme.more).chain([theme.text]).enumerate() {
        b.fill(at(112.0 + n as f32 * 16.5, 156.0, 13.0, 13.0), (theme.corners * 0.25).clamp(2.0, 6.0) * u, ink(rgb, 1.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let ui = glaze_ui::Ui::new().unwrap();
        crate::goldens::window_app(true, &ui, (1280, 800))
    }

    #[test]
    fn a_theme_is_one_undo_step_and_keeps_what_is_the_persons_own() {
        let mut app = app();
        app.set(&crate::actions::Edit::new(DocId::Config, "/look/text/font", "Font"), json!("Segoe UI"));
        let (bars, widgets) = (app.docs.doc(DocId::Bars).raw["top"].clone(), app.docs.doc(DocId::Widgets).raw["instances"].clone());
        for theme in THEMES.iter().copied() {
            let i = wallpaper_index(&theme, &app).unwrap_or_else(|| panic!("{}: {:?} is not bundled", theme.name, theme.wallpaper));
            let picture = app.library.items[i].apply_as.clone();
            let (steps, before) = (app.docs.undo_count(), app.docs.doc(DocId::Config).raw.clone());
            run(&mut app, Command::Use(theme.id));
            assert_eq!(app.docs.undo_count(), steps + 1, "{}", theme.name);
            assert_eq!(current(&app), Some(theme.id));
            assert_eq!(app.get(DocId::Config, "/theme"), Some(&json!(picture)));
            assert_eq!(app.get(DocId::Config, "/look/text/font"), Some(&json!("Segoe UI")));
            assert!(look(&app).validate().is_ok());
            assert_eq!(app.docs.doc(DocId::Bars).raw["top"], bars);
            assert_eq!(app.docs.doc(DocId::Widgets).raw["instances"], widgets);
            app.run(Action::Undo);
            assert_eq!(app.docs.doc(DocId::Config).raw, before);
        }
        run(&mut app, Command::Keep(true));
        let wallpaper = app.get(DocId::Config, "/theme").cloned();
        run(&mut app, Command::Use("nord"));
        assert_eq!(app.get(DocId::Config, "/theme").cloned(), wallpaper);
    }

    /// Writes the page's pictures for review; whole-page baselines would keep every wallpaper twice.
    #[test]
    #[ignore = "writes review pictures to GLAZE_STUDIO_WINDOW_SHOTS"]
    fn render_themes_review() {
        let out = std::path::PathBuf::from(std::env::var_os("GLAZE_STUDIO_WINDOW_SHOTS").unwrap());
        let mut ui = glaze_ui::Ui::new().unwrap();
        for (name, dark, size, page, scroll) in [
            ("themes-dark", true, (1920, 1080), Page::Themes, 0.0),
            ("themes-dark-2", true, (1920, 1080), Page::Themes, 900.0),
            ("themes-end", true, (1920, 1080), Page::Themes, 1900.0),
            ("themes-light", false, (1280, 800), Page::Themes, 0.0),
            ("home", true, (1920, 1080), Page::Root, 0.0),
            ("displays", true, (1280, 800), Page::Wallpapers, 0.0),
        ] {
            let mut app = crate::goldens::window_app(dark, &ui, size);
            app.run(Action::Panel(crate::panel::Command::Open(page)));
            if name == "themes-dark" {
                run(&mut app, Command::Use("clear-day"));
            }
            if name == "displays" {
                app.run(Action::UseWallpaperOn(wallpaper_index(&find(&app, "nord").unwrap(), &app).unwrap(), 1));
            }
            app.nav.scroll.insert(key(("studio-panel", page)), scroll);
            crate::goldens::shot(&mut app, &mut ui);
            glaze_ui::golden::write(&crate::goldens::shot(&mut app, &mut ui), &out.join(format!("{name}.png"))).unwrap();
        }
    }

    /// Text, the highlight color and glass over the theme's own wallpaper all have to read well.
    #[test]
    fn every_theme_can_be_read() {
        let app = app();
        let mut ids = std::collections::HashSet::new();
        for theme in all(&app) {
            let [surface, title, text, accent] = [theme.surface, theme.title, theme.text, theme.accent].map(color);
            assert!(ids.insert(theme.id), "{} is there twice", theme.id);
            assert!(contrast(text, surface) >= 4.5, "{}: text {:.1}", theme.name, contrast(text, surface));
            assert!(contrast(text, title) >= 4.5, "{}: title {:.1}", theme.name, contrast(text, title));
            assert!(contrast(accent, surface) >= 3.0, "{}: accent {:.1}", theme.name, contrast(accent, surface));
            let under = wallpaper_index(&theme, &app).or_else(|| app.library.active())
                .and_then(|i| super::super::specimens::wallpaper_color_of(&app, &app.library.items[i]))
                .map(|c| Color([c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8)));
            let look = theme.look(&Look::default());
            assert_eq!(look.scheme_over(None, under), look.appearance, "{}: glass over its wallpaper", theme.name);
        }
        assert!(ids.contains("yours-dark") && ids.contains("yours-light"));
    }
}
