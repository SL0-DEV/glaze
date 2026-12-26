//! "What's new" after an update: an opening and three steps in the first run's own screens. Each
//! new thing has its switch beside it, and nothing changes until one is flipped.

use super::{
    controls::{group, height, info_row, setting, switch_row, text},
    first_run::{centered, ease, photo},
};
use crate::{
    actions::{Action, Bar},
    app::App,
    settings::Setting,
    theme::glyph,
    ui::{B, Col},
};
use glaze_ui::controls::Align;
use glaze_ui::{Rect, Rgba};

/// Advance when a release brings things worth showing to people who already have Glaze.
pub const REVISION: u64 = 3;

/// The steps share the first run's overlay, after its own.
pub const OPENING: u8 = 16;
const WINDOWS: u8 = 17;
const WORDS: u8 = 18;
pub const LAST: u8 = 19;

pub const STEPS: [u8; 3] = [WINDOWS, WORDS, LAST];

pub fn due(docs: &crate::docs::Docs) -> bool {
    docs.get(crate::docs::DocId::Studio, "/whats_new_revision").and_then(serde_json::Value::as_u64).unwrap_or(0) < REVISION
}

pub fn copy(step: u8) -> (&'static str, &'static str) {
    match step {
        OPENING => (
            "What's new in Glaze",
            "Windows that find their place, words you speak instead of type, and your day a click away.",
        ),
        WINDOWS => (
            "In their place",
            "Let windows arrange themselves, or put them where you want with the Windows key.",
        ),
        WORDS => (
            "Less typing",
            "Say it, keep it as a snippet, or draw it on a screenshot. What you say never leaves this PC.",
        ),
        _ => (
            "Closer at hand",
            "The bar and the dock do more where you already are, and the app you use goes first.",
        ),
    }
}

pub fn next_label(step: u8) -> &'static str {
    match step {
        OPENING => "Take a look",
        LAST => "Done",
        _ => "Continue",
    }
}

/// The opening's three pictures.
const FEATURES: [(&str, &str); 3] = [
    ("Windows that arrange themselves", "Side by side, or in a row that scrolls"),
    ("Speak instead of typing", "Hold Ctrl+Win, in any program and many languages"),
    ("Your day in the bar", "Plans, to-dos, music and messages in one place"),
];

/// The opening: the logo, the words, then three pictures and the button, one after another.
pub fn opening(app: &App, b: &mut B, full: Rect, t: f32) {
    let width = (full.width() - b.px(96.0)).min(b.px(1080.0));
    let left = full.left + (full.width() - width) / 2.0;
    let gap = b.px(24.0);
    let tile = (width - gap * 2.0) / 3.0;
    let tall = tile * 10.0 / 16.0 + b.px(64.0);
    let block = b.px(66.0 + 10.0 + 28.0 + 44.0) + tall + b.px(36.0 + 46.0 + 32.0);
    let mut y = full.top + ((full.height() - block) / 2.0).max(b.px(40.0));
    let (heading, sentence) = copy(OPENING);
    let a = ease(t, 0.3, 0.8);
    let rise = b.px(14.0) * (1.0 - a);
    centered(b, Rect::new(left, y + rise, width, b.px(66.0)), heading, 48.0, 700, b.p.ink1.with_alpha(a));
    y += b.px(66.0 + 10.0);
    let a = ease(t, 0.6, 0.8);
    centered(b, Rect::new(left, y + b.px(14.0) * (1.0 - a), width, b.px(28.0)), sentence, 17.0, 400, b.p.ink2.with_alpha(a));
    y += b.px(28.0 + 44.0);
    for i in 0..3 {
        let a = ease(t, 1.1 + i as f32 * 0.15, 0.7);
        let r = Rect::new(left + i as f32 * (tile + gap), y + b.px(18.0) * (1.0 - a), tile, tall);
        feature(app, b, r, a, i);
    }
    y += tall + b.px(36.0);
    if t >= 2.0 {
        let (w, h) = (b.px(196.0), height(b, 46.0));
        let at = Rect::new(full.left + (full.width() - w) / 2.0, y.min(full.bottom - h - b.px(48.0)), w, h);
        super::controls::button(b, at, next_label(OPENING), None, true, true, Action::FirstRunNext);
        centered(b, Rect::new(left, at.bottom + b.px(10.0), width, b.px(22.0)), "Nothing changes until you switch it on", 12.0, 400, b.p.ink3);
    }
}

/// One of the opening's tiles: a picture that wipes in from the top, a name and one line.
fn feature(app: &App, b: &mut B, r: Rect, alpha: f32, index: usize) {
    if alpha <= 0.0 {
        return;
    }
    let pic = Rect::new(r.left, r.top, r.width(), r.width() * 10.0 / 16.0);
    let (name, line) = FEATURES[index];
    let start = b.list.ops.len();
    super::controls::card_picture(b, pic, false, |b, r| match index {
        0 => windows_picture(app, b, r),
        1 => words_picture(app, b, r),
        _ => day_picture(app, b, r),
    });
    if alpha < 1.0 {
        let ops = b.list.ops.split_off(start);
        b.list.ops.push(glaze_ui::Op::Clipped {
            rect: Rect::new(pic.left, pic.top, pic.width(), pic.height() * alpha),
            ops: ops.into(),
        });
    }
    let top = super::controls::card_label_top(b, pic) + b.px(4.0);
    let line_h = height(b, 22.0);
    text(b, Rect::new(r.left, top, r.width(), line_h), name, 15.0, 600, b.p.ink1.with_alpha(alpha), Align::Start);
    text(b, Rect::new(r.left, top + line_h, r.width(), line_h), line, 13.0, 400, b.p.ink2.with_alpha(alpha), Align::Start);
}

pub fn choices(app: &App, b: &mut B, c: &mut Col, step: u8) {
    let offer = |b: &mut B, c: &mut Col, id: &'static str| {
        let s = Setting::get(id).unwrap();
        setting(app, b, c, id, s.label, s.hint);
    };
    match step {
        WINDOWS => {
            let arranged = super::editors::tiling(app, b, c);
            group(b, c, "With the Windows key", |b, c| {
                offer(b, c, "arrange_drag");
                // Windows that arrange themselves have arrows of their own.
                if !arranged {
                    offer(b, c, "arrange_keys");
                }
            });
            group(b, c, "Already yours", |b, c| {
                info_row(b, c, glyph::LAYERS, "Window layouts", "Type \"layout\" in the launcher to save which windows are where, and to bring them back");
                info_row(b, c, glyph::EYE, "A window that stays on top", "Small and live: right-click an app in the dock, or choose Live in Capture");
            });
        }
        WORDS => {
            group(b, c, "", |b, c| {
                for id in ["dictation_shortcut", "capture_markup", "capture_shelf"] {
                    offer(b, c, id);
                }
            });
            group(b, c, "Already yours", |b, c| {
                info_row(b, c, glyph::KEYBOARD, "Snippets that unfold", "Give one a short like ;addr and type that anywhere. In Studio, under Bars, Start menu");
                info_row(b, c, glyph::SEARCH, "Words inside pictures and PDFs", "Type a word from a screenshot in the launcher or in Photos, or text: and a word in Files");
                info_row(b, c, glyph::VIDEO, "Recordings, written down", "Right-click a sound or video file in Files");
                info_row(b, c, glyph::CALENDAR, "Plans by typing them", "\"dentist friday 15:30\" in the launcher, or \"tea 5 min\" for a timer");
            });
        }
        LAST => {
            group(b, c, "", |b, c| {
                let on = super::editors::module_shown(app, "live", Bar::Top);
                switch_row(b, c, "What matters now, in the top bar", "The song, a timer, a message or the next plan. A click opens your day", on,
                    Some(Action::Panel(super::Command::ConnectionModule("live".into(), Bar::Top, !on))));
                offer(b, c, "dock_app_wheel");
                offer(b, c, "dock_folders");
            });
            group(b, c, "Already on", |b, c| offer(b, c, "foreground_first"));
            group(b, c, "Already yours", |b, c| {
                info_row(b, c, glyph::SOUND, "Sound, Wi-Fi and screens in place", "Change a device in quick settings, or arrange your screens by dragging them");
                info_row(b, c, glyph::SEARCH, "Alt+Tab finds a window", "Type a few letters of its name while it is open");
                info_row(b, c, glyph::UNDO, "Files takes things back", "Ctrl+Z after a rename, a move or a copy, and names are changed where they stand");
                info_row(b, c, glyph::CHECK, "Scrolling that keeps up", "As far as in your browser, and as smooth as your screen");
            });
        }
        _ => {}
    }
}

// Pictures ----------------------------------------------------------------------------------
// Drawn in units of a 330-wide picture, so they look the same on every screen.

const PLATE: Rgba = Rgba::new(0.07, 0.08, 0.10, 0.88);
const LIFT: Rgba = Rgba::new(1.0, 1.0, 1.0, 0.09);
const EDGE: Rgba = Rgba::new(1.0, 1.0, 1.0, 0.12);
const INK: Rgba = Rgba::new(1.0, 1.0, 1.0, 0.94);
const DIM: Rgba = Rgba::new(1.0, 1.0, 1.0, 0.58);

/// A label inside a picture, `size` in the picture's own units.
fn label(b: &mut B, r: Rect, words: &str, size: f32, ink: Rgba, align: Align, unit: f32) {
    text(b, r, words, size * unit / b.s, 500, ink, align);
}

fn plate(b: &mut B, r: Rect, radius: f32, unit: f32) {
    b.fill(r, radius * unit, PLATE);
    b.stroke(r, radius * unit, unit, EDGE);
}

/// A Glaze app's own icon.
pub(super) fn icon(app: &App, b: &mut B, r: Rect, program: &str) {
    let side = r.width().ceil() as u32;
    let image = if app.fixture {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../assets/logo/png/{program}-256.png"));
        app.images.borrow_mut().get(&file, (side, side))
    } else {
        let file = std::env::current_exe().unwrap_or_default().with_file_name(format!("glaze-{program}.exe"));
        super::icons::image_at(app, &file.to_string_lossy(), side)
    };
    match image {
        Some(image) => crate::stage::image_cover(b, r, &image, 1.0),
        None => b.fill(r, r.width() * 0.25, LIFT),
    }
}

/// Another wallpaper, as the content of a window.
fn page(app: &App, b: &mut B, r: Rect, index: usize) {
    let shown = super::first_run::wallpapers(app);
    b.fill(r, 0.0, LIFT);
    if let Some(&i) = shown.get(index % shown.len().max(1)) {
        photo(app, b, r, i);
    }
}

/// Lines of writing: how long each is, of `r`'s width.
fn writing(b: &mut B, r: Rect, lengths: &[f32], unit: f32) {
    for (line, length) in lengths.iter().enumerate() {
        let thick = if line == 0 { 5.0 } else { 3.0 } * unit;
        let ink = if line == 0 { INK } else { DIM };
        b.fill(Rect::new(r.left, r.top + line as f32 * 13.0 * unit, r.width() * length, thick), thick / 2.0, ink);
    }
}

/// Three windows that share the screen, the one in use with a frame.
fn windows_picture(app: &App, b: &mut B, r: Rect) {
    super::specimens::backdrop(app, b, r);
    let u = r.width() / 330.0;
    let screen = r.inflate(-14.0 * u);
    let (gap, side) = (7.0 * u, screen.width() * 0.56);
    let right = Rect::new(screen.left + side + gap, screen.top, screen.width() - side - gap, screen.height());
    let half = (right.height() - gap) / 2.0;
    let main = Rect::new(screen.left, screen.top, side, screen.height());
    let above = Rect::new(right.left, right.top, right.width(), half);
    let below = Rect::new(right.left, right.top + half + gap, right.width(), half);
    for (window, lines) in [(main, &[0.55, 1.0, 0.92, 1.0, 0.4][..]), (below, &[0.6, 1.0, 0.8][..])] {
        plate(b, window, 9.0, u);
        writing(b, Rect::new(window.left + 14.0 * u, window.top + 18.0 * u, window.width() - 28.0 * u, 0.0), lines, u);
    }
    let picture = Rect::new(main.left + 14.0 * u, main.top + 88.0 * u, main.width() - 28.0 * u, main.height() - 102.0 * u);
    page(app, b, picture, 2);
    plate(b, above, 9.0, u);
    page(app, b, above.inflate(-9.0 * u), 3);
    b.stroke(main.inflate(1.5 * u), 10.0 * u, 1.5 * u, INK);
}

/// Words that appear where somebody types, and the pill that listens.
fn words_picture(app: &App, b: &mut B, r: Rect) {
    super::specimens::backdrop(app, b, r);
    let u = r.width() / 330.0;
    let note = Rect::new(r.left + (r.width() - 244.0 * u) / 2.0, r.top + 24.0 * u, 244.0 * u, 104.0 * u);
    plate(b, note, 11.0, u);
    for (i, line) in ["Let's meet at the harbour at six,", "and bring the photos from"].into_iter().enumerate() {
        label(b, Rect::new(note.left + 18.0 * u, note.top + (20.0 + i as f32 * 24.0) * u, note.width() - 36.0 * u, 22.0 * u), line, 13.0, INK, Align::Start, u);
    }
    let written = b.measure("and bring the photos from", &super::controls::font(b, 13.0 * u / b.s, 500)).0;
    b.fill(Rect::new(note.left + 21.0 * u + written, note.top + 47.0 * u, 1.5 * u, 17.0 * u), 0.0, INK);
    let pill = Rect::new(r.left + (r.width() - 128.0 * u) / 2.0, r.bottom - 58.0 * u, 128.0 * u, 36.0 * u);
    plate(b, pill, 18.0, u);
    b.fill(Rect::new(pill.left + 14.0 * u, pill.top + 14.0 * u, 8.0 * u, 8.0 * u), 4.0 * u, Rgba::new(1.0, 0.35, 0.32, 1.0));
    for (i, tall) in [6.0, 12.0, 20.0, 14.0, 22.0, 10.0, 17.0, 24.0, 13.0, 8.0, 15.0, 6.0].into_iter().enumerate() {
        let bar = Rect::new(pill.left + (34.0 + i as f32 * 7.0) * u, pill.top + (18.0 - tall / 2.0) * u, 3.0 * u, tall * u);
        b.fill(bar, 1.5 * u, INK);
    }
}

/// The top bar with its pill, and the day under it.
fn day_picture(app: &App, b: &mut B, r: Rect) {
    super::specimens::backdrop(app, b, r);
    let u = r.width() / 330.0;
    b.fill(Rect::new(r.left, r.top, r.width(), 24.0 * u), 0.0, PLATE);
    let pill = Rect::new(r.left + (r.width() - 116.0 * u) / 2.0, r.top + 4.0 * u, 116.0 * u, 16.0 * u);
    b.fill(pill, 8.0 * u, Rgba::new(1.0, 1.0, 1.0, 0.16));
    b.icon(Rect::new(pill.left + 6.0 * u, pill.top, 12.0 * u, pill.height()), glyph::CALENDAR, 9.0 * u / b.s, INK);
    label(b, Rect::new(pill.left + 22.0 * u, pill.top, 88.0 * u, pill.height()), "Standup in 10 min", 9.0, INK, Align::Start, u);
    let panel = Rect::new(r.left + (r.width() - 196.0 * u) / 2.0, r.top + 32.0 * u, 196.0 * u, r.height() - 44.0 * u);
    plate(b, panel, 13.0, u);
    let row = |line: f32, tall: f32| Rect::new(panel.left + 14.0 * u, panel.top + line * u, panel.width() - 28.0 * u, tall * u);
    label(b, row(9.0, 16.0), "Friday", 12.0, INK, Align::Start, u);
    label(b, row(9.0, 16.0), "09:50", 12.0, INK, Align::End, u);
    for (i, (what, when)) in [("Standup", "10:00"), ("Dentist", "15:30")].into_iter().enumerate() {
        let r = row(32.0 + i as f32 * 19.0, 17.0);
        b.fill(Rect::new(r.left, r.top + 3.0 * u, 2.5 * u, 11.0 * u), 1.0 * u, INK);
        label(b, Rect::new(r.left + 9.0 * u, r.top, r.width(), r.height()), what, 10.5, INK, Align::Start, u);
        label(b, r, when, 9.5, DIM, Align::End, u);
    }
    for (i, (what, done)) in [("Water the plants", false), ("Buy milk", true)].into_iter().enumerate() {
        let r = row(76.0 + i as f32 * 19.0, 17.0);
        let ring = Rect::new(r.left, r.top + 3.5 * u, 10.0 * u, 10.0 * u);
        if done { b.fill(ring, 5.0 * u, DIM) } else { b.stroke(ring, 5.0 * u, u, DIM) }
        label(b, Rect::new(r.left + 17.0 * u, r.top, r.width() - 17.0 * u, r.height()), what, 10.5, if done { DIM } else { INK }, Align::Start, u);
    }
    let field = row(121.0, 20.0);
    b.stroke(field, 10.0 * u, u, EDGE);
    label(b, Rect::new(field.left + 9.0 * u, field.top, field.width(), field.height()), "Add a plan, a to-do or a timer", 9.5, DIM, Align::Start, u);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Overlay;
    use crate::docs::DocId;

    #[test]
    fn an_update_shows_what_is_new_once_and_changes_only_what_is_switched_on() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::window_app(true, &ui, (1280, 800));
        assert!(due(&app.docs));
        app.overlay = Some(Overlay::FirstRun { step: OPENING, starter: None, taskbar: 0 });
        app.panel.as_mut().unwrap().page = super::super::Page::FirstRun;
        let before = [DocId::Config, DocId::Bars, DocId::Widgets].map(|doc| app.docs.doc(doc).raw.clone());
        for step in STEPS {
            // Enter is the main button.
            crate::goldens::shot(&mut app, &mut ui);
            app.key_with(0x0D, (false, false, false));
            assert!(matches!(app.overlay, Some(Overlay::FirstRun { step: s, .. }) if s == step));
        }
        app.run(Action::Panel(super::super::Command::FirstRunBack));
        assert!(matches!(app.overlay, Some(Overlay::FirstRun { step: WORDS, .. })));
        app.run(Action::FirstRunNext);
        app.run(Action::FirstRunNext);
        assert!(app.overlay.is_none() && !due(&app.docs));
        assert_eq!(before, [DocId::Config, DocId::Bars, DocId::Widgets].map(|doc| app.docs.doc(doc).raw.clone()));
        // About shows it again.
        app.run(Action::Panel(super::super::Command::Introduce(OPENING)));
        assert!(matches!(app.overlay, Some(Overlay::FirstRun { step: OPENING, .. })));
    }
}
