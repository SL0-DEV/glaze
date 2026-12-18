//! Presets: bundled setup files, the same `{"glaze_setup": 1, …}` a person can export, that
//! set the wallpaper, look, bars and widgets in one choice (Settings › General). Pointing at
//! one, or selecting it, previews it on every display without changing files; Use applies it
//! as one undo step. This PC's taskbar, pinned apps, power settings and connections stay.

use glaze_ui::Rect;
use glaze_ui::controls::{Align, Behavior, key};
use std::sync::Arc;

use super::Command;
use super::controls::{button, font, group, height, text};
use super::history::Desktop;
use super::tokens::radius;
use crate::actions::Action;
use crate::app::App;
use crate::ui::{B, Col};

/// The bundled setups, in the order Studio lists them.
const FILES: [&str; 3] = [
    include_str!("../../presets/quiet-glass.json"),
    include_str!("../../presets/night-desk.json"),
    include_str!("../../presets/windows-refreshed.json"),
];

/// A preset Studio can offer: one whose wallpaper is installed and whose parts parse.
pub struct Preset {
    pub name: String,
    pub summary: String,
    pub desktop: Desktop,
}

/// The presets this PC can use, by their index in `FILES`.
pub fn all(app: &App) -> Vec<(usize, Preset)> {
    FILES
        .iter()
        .enumerate()
        .filter_map(|(index, text)| Some((index, read(app, text)?)))
        .collect()
}

fn read(app: &App, text: &str) -> Option<Preset> {
    let file: serde_json::Value = serde_json::from_str(text).ok()?;
    file.get("glaze_setup")?.as_u64()?;
    Some(Preset {
        name: file.get("name")?.as_str()?.to_owned(),
        summary: file.get("summary").and_then(|v| v.as_str()).unwrap_or("").to_owned(),
        desktop: Desktop::from_setup(app, &file)?,
    })
}

fn get(app: &App, index: usize) -> Option<Preset> {
    read(app, FILES.get(index)?)
}

/// Shows preset `index` on the desktop (pointing, focus or selection).
pub fn preview(app: &App, index: usize) -> bool {
    get(app, index).is_some_and(|preset| preset.desktop.preview(app))
}

/// Selects preset `index`: its row offers Use, and the desktop keeps showing it.
pub fn select(app: &App, index: usize) {
    if let Some(panel) = &app.panel {
        panel.preset.set(Some(index));
    }
    preview(app, index);
    super::choosers::track_preview(app, key(("panel-preset", index)), Action::Panel(Command::Preset(index)));
}

/// Drops the selection and puts the saved desktop back. True when something was selected.
pub fn cancel(app: &App) -> bool {
    let selected = app.panel.as_ref().and_then(|panel| panel.preset.take());
    if selected.is_some() {
        super::pick_client::end_preview();
    }
    selected.is_some()
}

/// Uses preset `index`: wallpaper, look, bars and widgets in one undo step.
pub fn apply(app: &mut App, index: usize) {
    cancel(app);
    let Some(preset) = get(app, index) else { return };
    match preset.desktop.ops(app) {
        Ok(ops) => {
            let before = app.docs.undo_count();
            app.apply(&format!("Use {}", preset.name), ops);
            if app.docs.undo_count() > before {
                app.toast_undo(format!("Using {}", preset.name));
            }
        }
        Err(error) => app.alert(format!("Couldn't use {}: {error:#}", preset.name)),
    }
}

/// The Presets group: a row per preset with a picture of its whole desktop. The selected row
/// gets Use; pointing at any row previews it on the desktop.
pub fn view(app: &App, b: &mut B, c: &mut Col) {
    let presets = all(app);
    if presets.is_empty() {
        return;
    }
    let selected = app.panel.as_ref().and_then(|panel| panel.preset.get());
    let mut visible = std::collections::HashSet::new();
    group(b, c, "Presets", |b, c| {
        for (index, preset) in &presets {
            let index = *index;
            let row_h = height(b, 84.0);
            let r = b.list_row_area(Rect::new(c.x, c.y, c.w, row_h));
            let k = key(("panel-preset", index));
            let action = Action::Panel(Command::Preset(index));
            super::choosers::preview_row(app, b, k, r, action.clone());
            let on = selected == Some(index);
            if on {
                b.fill(r, b.px(radius::CONTROL), b.p.selected);
            } else {
                b.wash(k, r, b.px(radius::CONTROL));
            }
            let pic = Rect::new(c.x, c.y + (row_h - b.px(61.0)) / 2.0, b.px(108.0), b.px(61.0));
            picture(app, b, pic, index, &preset.desktop, &mut visible);
            let x = pic.right + b.px(12.0);
            let use_w = if on { b.measure("Use", &font(b, 13.0, 500)).0 + b.px(36.0) } else { 0.0 };
            let w = (c.right() - x - use_w - b.px(8.0)).max(0.0);
            let top = c.y + (row_h - height(b, 48.0)) / 2.0;
            text(b, Rect::new(x, top, w, height(b, 26.0)), &preset.name, 13.0, if on { 600 } else { 500 }, b.p.ink1, Align::Start);
            text(b, Rect::new(x, top + height(b, 26.0), w, height(b, 20.0)), &preset.summary, 12.0, 400, b.p.ink3, Align::Start);
            b.hit_checked(k, r, glaze_ui::Role::RadioButton, &format!("{}: {}", preset.name, preset.summary), Some(on), action, Behavior::Click);
            b.focus_ring(k, r, b.px(radius::CONTROL));
            if on {
                let bh = height(b, 32.0);
                let at = Rect::new(c.right() - use_w - b.px(8.0), c.y + (row_h - bh) / 2.0, use_w, bh);
                button(b, at, "Use", None, true, true, Action::Panel(Command::UsePreset(index)));
            }
            b.hline(c.x, c.right(), c.y + row_h - 1.0, b.p.line.with_alpha(0.45));
            c.y += row_h;
        }
    });
    if let Some(panel) = &app.panel {
        panel.preset_pictures.borrow_mut().retain(|key, _| visible.contains(key));
    }
}

/// A preset's desktop picture, drawn only while visible and kept while it stays so.
fn picture(
    app: &App,
    b: &mut B,
    r: Rect,
    index: usize,
    desktop: &Desktop,
    visible: &mut std::collections::HashSet<(usize, (u32, u32))>,
) {
    b.fill(r, b.px(radius::SMALL), b.p.fill);
    if b.clip_rect().is_some_and(|clip| !r.intersects(&clip)) {
        return;
    }
    let size = (r.width().ceil().max(1.0) as u32, r.height().ceil().max(1.0) as u32);
    visible.insert((index, size));
    let Some(panel) = &app.panel else { return };
    let cached = panel.preset_pictures.borrow().get(&(index, size)).cloned();
    let picture: Option<Arc<glaze_ui::Image>> = cached.or_else(|| {
        let picture = super::history::desktop_thumbnail(app, desktop, 0, size)?;
        panel.preset_pictures.borrow_mut().insert((index, size), picture.clone());
        Some(picture)
    });
    if let Some(picture) = picture {
        crate::stage::image_round(b, r, &picture, 1.0, b.px(6.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docs::DocId;

    #[test]
    fn every_bundled_preset_loads_and_applies_as_one_undo_step() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::window_app(true, &ui, (1280, 800));
        assert_eq!(all(&app).len(), FILES.len(), "every preset's wallpaper is bundled and its parts parse");
        let pinned = app.docs.doc(DocId::Bars).raw["dock"]["pinned"].clone();
        let gpu = app.docs.doc(DocId::Config).raw["engine"].clone();
        for (index, preset) in all(&app) {
            let steps = app.docs.undo_count();
            apply(&mut app, index);
            assert_eq!(app.docs.undo_count(), steps + 1, "{}", preset.name);
            let config = &app.docs.doc(DocId::Config).raw;
            assert_eq!(Some(&config["theme"]), preset.desktop.wallpaper().map(serde_json::Value::from).as_ref());
            // A preset changes the desktop, not this PC's settings or pinned apps.
            assert_eq!(config["engine"], gpu);
            assert_eq!(app.docs.doc(DocId::Bars).raw["dock"]["pinned"], pinned);
            app.run(Action::Undo);
            assert_eq!(app.docs.undo_count(), steps);
        }
    }
}
