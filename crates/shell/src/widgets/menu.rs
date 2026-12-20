//! The widget menu (docs/widgets.md, "The widget menu"): right-click any widget, or in edit
//! mode its "…" chip, Enter or the menu key on the selected one. It holds the widget's quick
//! sizes, its quick options (switches, choices and number presets from its settings schema),
//! Edit widgets, Duplicate, Remove and "More settings…" (Studio, where every option lives).
use glaze_ui::menu::{Entry, Menu, screen_at};
use serde_json::Value;

use super::model::Widget;
use super::{Widgets, edit, grid_for_bars, plugin_options};

/// What a widget menu row does to its instance.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Command {
    /// Sets one option.
    Set(String, Value),
    /// Resizes to a quick size from the same top-left cell, moving neighbours aside.
    Size([u32; 2]),
    /// Enters edit mode with this widget selected.
    Arrange,
    Duplicate,
    Remove,
    /// Opens Studio.
    Studio,
}

/// Options a widget still reads from old layouts but no longer draws; the menu leaves them out.
const INERT: [(&str, &str); 1] = [("weather", "animate")];

/// The menu's rows: the widget's name, its quick sizes (when it has more than one), its options,
/// then the actions. Edit widgets is offered only outside edit mode.
pub(super) fn items(
    name: &str,
    sizes: &[(&'static str, [u32; 2])],
    current: [u32; 2],
    options: Vec<Entry<Command>>,
    editing: bool,
) -> Vec<Entry<Command>> {
    let mut rows = vec![Entry::Header(name.to_owned())];
    if sizes.len() > 1 {
        rows.extend(sizes.iter().map(|&(label, size)| Entry::radio(label, Command::Size(size), size == current)));
        rows.push(Entry::Separator);
    }
    if !options.is_empty() {
        rows.extend(options);
        rows.push(Entry::Separator);
    }
    if !editing {
        rows.push(Entry::action("Edit widgets", Command::Arrange));
    }
    rows.push(Entry::action("Duplicate", Command::Duplicate));
    rows.push(Entry::action("Remove widget", Command::Remove));
    rows.push(Entry::Separator);
    rows.push(Entry::action("More settings…", Command::Studio));
    rows
}

impl Widgets {
    /// Opens widget `id`'s menu with its top-left corner at `at` (a screen point).
    pub(super) fn open_widget_menu(&mut self, ui: &mut glaze_ui::Ui, id: &str, at: (i32, i32)) {
        let (Some(entry), Some(instance)) = (self.entries.get(id), self.layout.get(id)) else { return };
        let Some(installed) = self.registry.get(&instance.widget) else { return };
        let Some(screen) = self.monitors.get(entry.monitor) else { return };
        let manifest = &installed.manifest;
        let grid = grid_for_bars(&self.layout, screen, &self.bars);
        let [col, row] = entry.model.placed.cell;
        let limits = [grid.cols.saturating_sub(col), grid.rows.saturating_sub(row)];
        let sizes = edit::size_presets(manifest, limits);
        let values = manifest.resolve_settings(&instance.settings);
        // A plugin's options apply to its faces, which the plugin itself filters.
        let plugin = entry.model.kind == Widget::Plugin;
        let face = values.get("variant").and_then(Value::as_str);
        let shown = manifest.settings.iter().filter(|setting| {
            !INERT.contains(&(instance.widget.as_str(), setting.key()))
                && (plugin || setting.visible_on(face, &values))
        });
        let options = plugin_options::entries(shown, &values, |key, value| Command::Set(key.to_owned(), value));
        let rows = items(&manifest.name, &sizes, entry.model.placed.size, options, self.editing)
            .into_iter()
            .map(|row| tag(row, id))
            .collect();
        if self.widget_menu.is_none() {
            self.widget_menu = Menu::new("Widget menu").ok();
        }
        if let Some(menu) = &mut self.widget_menu
            && let Err(error) = menu.open(ui, rows, at, screen_at(at.0, at.1), &entry.tokens)
        {
            log::warn!("widget menu: {error:#}");
        }
    }

    /// Carries out a widget menu row for instance `id`.
    pub(super) fn widget_command(&mut self, ui: &mut glaze_ui::Ui, id: &str, command: Command) {
        match command {
            Command::Set(key, value) => self.set_option(id, key, value),
            Command::Size(size) => {
                let Some(entry) = self.entries.get(id) else { return };
                self.place_edit(id, entry.monitor, entry.model.placed.cell, size, true);
            }
            Command::Arrange => {
                self.set_editing(ui, true);
                self.select(Some(id.to_owned()));
            }
            Command::Duplicate => self.duplicate(ui, id),
            Command::Remove => self.remove_widget(ui, id),
            Command::Studio => crate::apps::open_studio(),
        }
    }

    /// Sets one option of widget `id`: checked against its schema, saved (undoable in edit
    /// mode), then drawn; a plugin also hears it as `event::options`.
    fn set_option(&mut self, id: &str, key: String, value: Value) {
        let Some(entry) = self.entries.get(id) else { return };
        let Some(installed) = self.registry.get(&entry.model.placed.widget) else { return };
        let feedback = match (entry.model.kind, key.as_str(), value.as_bool()) {
            (Widget::System, "vary", Some(true)) => Some("Metric colors on"),
            (Widget::System, "vary", Some(false)) => Some("Using the widget accent"),
            (Widget::Media, "tint", Some(false)) => Some("Artwork colors off"),
            (Widget::Media, "tint", Some(true)) if entry.model.artwork_tint.is_none() => Some("Artwork colors on. Waiting for a cover."),
            (Widget::Media, "tint", Some(true)) => Some("Artwork colors on"),
            _ => None,
        };
        let Ok(checked) = installed.manifest.check_settings(serde_json::Map::from_iter([(key, value)])) else {
            return self.edit_feedback(id, "This option is unavailable");
        };
        let mut next = self.layout.clone();
        if next.set_settings(id, checked).is_err() || !self.commit_edit(next) {
            return self.edit_feedback(id, "Couldn't save the widget option");
        }
        // Reconciliation updates both native models and the plugin face sync,
        // so undo and redo take exactly the same path as a menu change.
        self.reconcile_needed = true;
        if let Some(message) = feedback {
            if self.editing {
                self.edit_status = Some((message.into(), edit::Tone::Notice));
                self.pill_dirty = true;
            } else if !self.held && let Some(entry) = self.entries.get_mut(id) {
                let until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
                entry.model.option_feedback = Some((message, until));
                entry.model.dirty = true;
            }
        }
    }
}

/// `row` with the instance it acts on.
fn tag(row: Entry<Command>, id: &str) -> Entry<(String, Command)> {
    match row {
        Entry::Header(text) => Entry::Header(text),
        Entry::Separator => Entry::Separator,
        Entry::Submenu { label, items } => Entry::Submenu { label, items: items.into_iter().map(|row| tag(row, id)).collect() },
        Entry::Action { label, command, checked, enabled } => {
            Entry::Action { label, command: (id.to_owned(), command), checked, enabled }
        }
        Entry::Iconic { icon, item } => Entry::Iconic { icon, item: Box::new(tag(*item, id)) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_offers_sizes_options_and_actions_in_that_order() {
        let options = vec![Entry::check("Show seconds", Command::Set("showSeconds".into(), true.into()), false)];
        let sizes = [("Small", [4, 3]), ("Medium", [6, 4]), ("Large", [8, 5])];
        let rows = items("Clock", &sizes, [6, 4], options, false);
        let labels: Vec<_> = rows.iter().map(Entry::label).collect();
        assert_eq!(
            labels,
            ["Clock", "Small", "Medium", "Large", "", "Show seconds", "", "Edit widgets", "Duplicate", "Remove widget", "", "More settings…"]
        );
        let Entry::Action { checked, .. } = rows[2].plain() else { panic!("a size row") };
        assert_eq!(*checked, Some(true), "the current size is checked");
        let editing = items("Clock", &sizes[..1], [6, 4], Vec::new(), true);
        let labels: Vec<_> = editing.iter().map(Entry::label).collect();
        assert_eq!(labels, ["Clock", "Duplicate", "Remove widget", "", "More settings…"], "one size is no choice");
    }
}
