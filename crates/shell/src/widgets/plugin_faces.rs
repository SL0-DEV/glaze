//! Hook-up for SDK plugin faces (docs/plugins.md): placing a `Widget::Plugin` instance opens its
//! face in the plugin host, the host's cached view lands in the model's `data` for the pure view
//! (`views::plugin`), and clicks go back to the plugin as actions.
use std::time::Instant;

use glaze_ui::Event;
use glaze_widgets::plugins::{FaceStatus, Plugins};
use serde_json::json;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};

use super::Widgets;
use super::model::{Model, Widget, plugin_face};
use super::views::plugin::{Hit, action_at};

/// Use the same design-pixel thresholds as the built-in views, independent of grid cells.
fn size_class(width: f32, height: f32, scale: f32) -> glaze_plugin_sdk::SizeClass {
    use glaze_plugin_sdk::SizeClass;
    match glaze_ui::layout::SizeClass::of(width / scale, height / scale) {
        glaze_ui::layout::SizeClass::Compact => SizeClass::Small,
        glaze_ui::layout::SizeClass::Regular => SizeClass::Medium,
        glaze_ui::layout::SizeClass::Large => SizeClass::Large,
    }
}

/// Seeds a new face; synchronization opens it once its rendered dimensions are available.
pub(super) fn open_plugin_face(_plugins: &mut Plugins, m: &mut Model) {
    if m.kind != Widget::Plugin {
        return;
    }
    let Some(face) = plugin_face(&m.placed) else { return };
    m.data = json!({ "title": face.title, "icon": face.icon, "status": "starting" });
    // The entry's monitor, pixel rectangle and resolved scale exist after placement. Open it
    // in sync_plugin_faces, which also updates the variant after a resize or scale change.
}

/// What a face is opened with: the person's options for it and, under `$time`, how this PC
/// writes hours, so a plugin's times match every other clock (docs/plugins.md, "Options").
pub(super) fn options(mut own: serde_json::Map<String, serde_json::Value>) -> serde_json::Value {
    use glaze_bars::clock;
    let hours = if clock::uses_24_hours() { 24 } else { 12 };
    let time = json!({ "hours": hours, "am": clock::day_period(0), "pm": clock::day_period(12) });
    own.insert("$time".into(), time);
    own.into()
}

impl Widgets {
    /// The settings changed: faces whose options depend on them get theirs again. The plugin
    /// host passes on only what is different.
    pub(super) fn reopen_plugin_faces(&mut self) {
        for entry in self.entries.values_mut().filter(|e| e.model.kind == Widget::Plugin) {
            entry.model.data["opened_settings"] = serde_json::Value::Null;
        }
        self.sync_plugin_faces();
    }

    /// Copies changed views and statuses from the plugin host into their models.
    pub(super) fn sync_plugin_faces(&mut self) {
        for entry in self.entries.values_mut() {
            let m = &mut entry.model;
            if m.kind != Widget::Plugin { continue; }
            let size = size_class(entry.rect.width(), entry.rect.height(), entry.dpi_scale * entry.tokens.scale);
            let size_key = match size {
                glaze_plugin_sdk::SizeClass::Small => "small",
                glaze_plugin_sdk::SizeClass::Medium => "medium",
                glaze_plugin_sdk::SizeClass::Large => "large",
            };
            if m.data["opened_size"].as_str() == Some(size_key)
                && m.data["opened_settings"].as_object() == Some(&m.placed.settings)
                && m.data["opened_widget"].as_str() == Some(&m.placed.widget)
            { continue; }
            let Some(face) = plugin_face(&m.placed) else { continue };
            let settings = m.placed.settings.clone();
            m.data["opened_size"] = size_key.into();
            m.data["opened_widget"] = m.placed.widget.clone().into();
            m.data["opened_settings"] = settings.clone().into();
            m.data["title"] = face.title.into();
            m.data["icon"] = face.icon.into();
            if let Err(e) = self.plugins.open_face(&m.placed.instance, &face.plugin, &face.face, size, options(settings), Instant::now()) {
                log::warn!("{}: {}", m.placed.instance, e.message);
                m.data["status"] = "failed".into();
                m.data["why"] = e.message.into();
                m.dirty = true;
            }
        }
        for instance in self.plugins.take_changed() {
            let Some(entry) = self.entries.get_mut(&instance) else { continue };
            let m = &mut entry.model;
            let status = match self.plugins.face_status(&instance) {
                Some(FaceStatus::Live) => "live",
                Some(FaceStatus::Restarting) => "restarting",
                Some(FaceStatus::Failed(why)) => {
                    m.data["why"] = why.into();
                    "failed"
                }
                Some(FaceStatus::Starting) | None => "starting",
            };
            m.data["status"] = status.into();
            if let Some(face) = self.plugins.face_view(&instance) {
                m.data["face"] = serde_json::to_value(face).unwrap_or_default();
            }
            m.dirty = true;
        }
        self.publish_studio_faces();
    }

    /// Export only already-retained trees for Studio's gallery. This cache never opens a
    /// face or carries its settings; a bounded snapshot is refreshed at most once a second.
    fn publish_studio_faces(&mut self) {
        let now = Instant::now();
        if !self.studio_active || self.studio_faces.is_some_and(|(at, _)| now.duration_since(at).as_secs() < 1) { return; }
        let mut faces = serde_json::Map::new();
        for entry in self.entries.values().filter(|e| e.model.kind == Widget::Plugin) {
            let model = &entry.model;
            if model.data.get("face").is_none_or(serde_json::Value::is_null) { continue; }
            faces.entry(model.placed.widget.clone()).or_insert_with(|| json!({
                "face": model.data["face"], "title": model.data["title"],
                "icon": model.data["icon"], "status": model.data["status"],
            }));
        }
        let Ok(bytes) = serde_json::to_vec(&faces) else { return; };
        if bytes.len() > 1024 * 1024 { return; }
        let stamp = crate::studio_pick::wire::revision(&faces);
        let changed = self.studio_faces.is_none_or(|(_, old)| old != stamp);
        self.studio_faces = Some((now, stamp));
        if changed && let Ok(path) = glaze_widgets::files::local("plugins/studio-faces.json")
            && let Err(error) = glaze_widgets::files::write_atomic(&path, &bytes)
        {
            self.studio_faces = None;
            log::warn!("Studio retained plugin faces: {error:#}");
        }
    }

    pub(super) fn plugin_action(&mut self, ui: &mut glaze_ui::Ui, id: &str, hit: glaze_ui::HitId) {
        let found = self.plugins.face_view(id).map(|face| action_at(face, hit));
        log::debug!("plugin face {id}: hit {hit} -> {found:?}");
        match found.flatten() {
            Some(Hit::Action(action)) => self.plugins.face_action(id, &action, None),
            // Text goes through the shell's RichEdit field; `submit_plugin_field` sends it.
            Some(Hit::Field(action)) => {
                if let Some(entry) = self.entries.get_mut(id) {
                    entry.model.data["field_action"] = action.into();
                }
                self.open_field(ui, id, hit, None);
            }
            Some(Hit::Select { action, options, selected }) => {
                use glaze_ui::menu::{Entry, Menu, screen_at};
                let Some(entry) = self.entries.get(id) else { return };
                let at = (entry.rect.left as i32, entry.rect.bottom as i32);
                let items = options.into_iter().map(|option| Entry::radio(&option.label, (id.to_owned(), action.clone(), option.value.clone()), selected.as_ref() == Some(&option.value))).collect();
                if self.plugin_menu.is_none() {
                    self.plugin_menu = Menu::new("Plugin selection").ok();
                }
                if let Some(menu) = &mut self.plugin_menu
                    && let Err(error) = menu.open(ui, items, at, screen_at(at.0, at.1), &entry.tokens)
                {
                    log::warn!("Plugin selection: {error:#}");
                }
            }
            None => {}
        }
    }

    /// A wheel over plugin widget `id`: the `scroll` pane under the pointer moves, and its
    /// `on_reach_end` goes to the plugin when the scroll heads to the end.
    /// Offers a pointer event to widget `id`'s scrollbars; whether it was theirs.
    pub(super) fn scrollbars(&mut self, id: &str, event: &Event) -> bool {
        use glaze_ui::Touch;
        let Some(entry) = self.entries.get_mut(id) else { return false };
        let touch = if entry.model.kind == Widget::Plugin {
            super::views::plugin::scroll::pointer(id, event, Instant::now())
        } else if entry.model.bar(event, entry.dpi_scale * entry.tokens.scale) {
            Touch::Taken
        } else {
            Touch::None
        };
        if touch != Touch::None {
            entry.model.dirty = true;
            entry.model.next = Some(Instant::now());
        }
        if touch == Touch::Taken {
            match event {
                // The bar goes on following beyond the widget.
                // SAFETY: our own window; the release below or a lost capture ends it.
                Event::Press(..) => drop(unsafe { SetCapture(entry.surface.hwnd()) }),
                // SAFETY: this thread's capture, taken by the press.
                Event::Release(..) => drop(unsafe { ReleaseCapture() }),
                _ => {}
            }
        }
        touch == Touch::Taken
    }

    pub(super) fn plugin_wheel(&mut self, id: &str, at: glaze_ui::Point, delta: i16) {
        let wheeled = super::views::plugin::scroll::wheel(id, at, delta, Instant::now());
        if let Some(action) = wheeled.reach_end {
            self.plugins.face_action(id, &action, None);
        }
        if wheeled.moved
            && let Some(entry) = self.entries.get_mut(id)
        {
            entry.model.dirty = true;
            entry.model.next = Some(Instant::now());
        }
    }

    /// The field opened by a plugin `field` was submitted: its text goes back as the action's value.
    pub(super) fn submit_plugin_field(&mut self, id: &str, text: String) {
        let Some(entry) = self.entries.get_mut(id) else { return };
        let action = entry.model.data["field_action"].as_str().map(str::to_owned);
        if let Some(field) = &entry.model.field {
            let _ = field.set_text("");
        }
        entry.model.dirty = true;
        if let Some(action) = action {
            self.plugins.face_action(id, &action, Some(text));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::size_class;
    use glaze_plugin_sdk::SizeClass;

    #[test]
    fn face_variants_follow_rendered_size_and_scale() {
        assert_eq!(size_class(180.0, 180.0, 1.5), SizeClass::Small);
        for scale in [1.0, 1.5, 2.0] {
            for (width, height, expected) in [
                (180.0, 132.0, SizeClass::Small),
                (180.0, 180.0, SizeClass::Medium),
                (360.0, 220.0, SizeClass::Medium),
                (540.0, 330.0, SizeClass::Large),
                (540.0, 149.0, SizeClass::Small),
                (150.0, 300.0, SizeClass::Medium),
                (300.0, 300.0, SizeClass::Large),
            ] {
                assert_eq!(size_class(width * scale, height * scale, scale), expected);
            }
        }
    }
}
