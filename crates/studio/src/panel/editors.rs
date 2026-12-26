mod bars;
mod modules;
pub(crate) use bars::{BarValues, bar_design_ops, design_gallery, display_preset_ops, preview_bars};
mod connections;
use crate::panel::tokens::radius;
pub use bars::{
    bar_path, bar_value, design_cards as bar_design_cards, design_name as bar_design_name, full_window, insert_module, move_module,
    overview as bars_overview, same_bars, selected_module_name,
};
pub use connections::{
    connected,
    connect, connection_module, disconnect, hide_connection_widget, module_shown, summary as connections_summary,
};
mod look;
mod settings;
pub(crate) mod snippets;
pub use look::windows_summary;
pub(super) use look::style_name;
pub use settings::add_menu_item;
pub use settings::{dictation, forget, frame_cap, replace_all, replace_from_the_start, replace_switch, replaces_all, tiling};
pub(crate) mod wallpapers;
pub(crate) mod widgets;
pub use widgets::{can_add_widget, pick_asset};

use glaze_ui::controls::{Align, Behavior, key};
use glaze_ui::{Rect, Role};
use glaze_widgets::layout::{Instance, Layout};
use serde_json::Value;

use super::controls::{button, dropdown, group, height, notice, row, text, page_title};
use super::{Command, Page};
use crate::actions::{Action, Choices, Edit, FieldId};
use crate::app::App;
use crate::docs::DocId;
use crate::theme::glyph;
use crate::ui::{B, Col};

pub fn open(page: Page) -> Action {
    Action::Panel(Command::Open(page))
}

pub fn view(app: &App, b: &mut B, c: &mut Col, page: Page) {
    match page {
        Page::Create | Page::Effects | Page::Shader => crate::builder::page(app, b, c, page),
        Page::Widget => widgets::widget(app, b, c),
        Page::AddWidget => {
            if let Some(id) = app.panel.as_ref().unwrap().add_widget.as_deref()
                && !widget_has_room(app, id)
            {
                let layout = crate::editing::widgets::layout(app);
                let make_room = crate::editing::widgets::here(app, &layout)
                    .into_iter()
                    .max_by_key(|instance| instance.size[0] * instance.size[1])
                    .map(|instance| ("Make room", Action::SelectWidget(Some(instance.instance))));
                let name = app
                    .registry
                    .get(id)
                    .map_or(id, |widget| widget.manifest.name.as_str());
                super::controls::feedback(
                    b,
                    c,
                    &format!(
                        "No room for {name} on the {} display",
                        super::controls::display_name(app, app.nav.display)
                    ),
                    make_room.into_iter().collect(),
                );
            }
            widgets::add(app, b, c);
        }
        Page::Themes => super::themes::view(app, b, c),
        Page::Look => look::view(app, b, c),
        Page::Windows => look::windows(app, b, c),
        Page::Wallpapers => wallpapers::list(app, b, c),
        Page::Wallpaper => wallpapers::details(app, b, c),
        Page::AddWallpaper => wallpapers::add(app, b, c),
        Page::Connections => connections::list(app, b, c),
        Page::Connection => connections::details(app, b, c),
        Page::Time => settings::time(app, b, c),
        Page::Files => settings::files(app, b, c),
        Page::Replace => settings::replace(app, b, c),
        Page::Capture => settings::capture(app, b, c),
        Page::Privacy => settings::privacy(app, b, c),
        Page::General => settings::general(app, b, c),
        Page::Extras => settings::extras(app, b, c),
        Page::Backup => settings::backup(app, b, c),
        Page::Assistant => super::assistant::view(app, b, c),
        Page::Keyboard => settings::keyboard(app, b, c),
        Page::Troubleshoot => settings::troubleshoot(app, b, c),
        Page::About => settings::about(app, b, c),
        Page::DesktopMenu => settings::desktop_menu(app, b, c),
        Page::Arrange => settings::arrange(app, b, c),
        Page::History => history(app, b, c),
        Page::Search => search(app, b, c),
        Page::Top | Page::Dock => bars::bar(app, b, c, page),
        Page::BarDesign => bars::designs(app, b, c),
        Page::Module => bars::module(app, b, c),
        Page::AddModule => bars::add(app, b, c),
        Page::Panels => bars::panels(app, b, c),
        Page::BarPanel => bars::panel(app, b, c),
        Page::FirstRun => super::first_run::view(app, b, c),
        _ => {}
    }
}

pub fn intercept_page_set(app: &mut App, edit: &Edit, value: &Value) -> bool {
    if edit.doc == DocId::Studio && edit.path.as_ref() == "/panel/display" {
        if let Some(index) = value.as_u64() {
            app.run(Action::Panel(Command::Display(index as usize)));
        }
        return true;
    }
    if edit.doc == DocId::Studio && edit.path.as_ref() == "/add_use_now" {
        app.texts.insert(
            FieldId::Text(DocId::Studio, edit.path.clone()),
            value.to_string(),
        );
        return true;
    }
    snippets::intercept_set(app, edit, value) || bars::intercept_set(app, edit, value) || settings::intercept_set(app, edit, value)
}

pub fn field_initial(app: &App, id: &FieldId) -> Option<String> {
    if let FieldId::Text(DocId::Studio, path) = id
        && let Some(text) = crate::editing::workshop::text(app, path)
    {
        return Some(text);
    }
    bars::field_initial(app, id)
}

pub fn widget_has_room(app: &App, id: &str) -> bool {
    let Some(manifest) = app.registry.get(id).map(|w| &w.manifest) else {
        return false;
    };
    let Some(monitor) = app.display() else {
        return false;
    };
    let layout = crate::editing::widgets::layout(app);
    let grid = crate::stage::grid_for(&layout, monitor);
    let size = manifest.size.default;
    if size[0] > grid.cols || size[1] > grid.rows {
        return false;
    }
    let instances = crate::editing::widgets::here(app, &layout);
    (0..=grid.rows - size[1]).any(|row| {
        (0..=grid.cols - size[0]).any(|column| {
            instances.iter().all(|instance| {
                column + size[0] <= instance.cell[0]
                    || instance.cell[0] + instance.size[0] <= column
                    || row + size[1] <= instance.cell[1]
                    || instance.cell[1] + instance.size[1] <= row
            })
        })
    })
}

/// Position is relative to the display's actual grid, including the widget's size.
pub fn position(app: &App, layout: &Layout, instance: &Instance) -> String {
    let Some(monitor) = app.display() else {
        return "on this display".into();
    };
    let grid = crate::stage::grid_for(layout, monitor);
    let x = (instance.cell[0] as f32 + instance.size[0] as f32 / 2.0) / grid.cols.max(1) as f32;
    let y = (instance.cell[1] as f32 + instance.size[1] as f32 / 2.0) / grid.rows.max(1) as f32;
    let area = match (
        (x * 3.0).floor().min(2.0) as u8,
        (y * 3.0).floor().min(2.0) as u8,
    ) {
        (0, 0) => "Top left",
        (1, 0) => "Top",
        (2, 0) => "Top right",
        (0, 1) => "Left",
        (1, 1) => "Center",
        (2, 1) => "Right",
        (0, _) => "Bottom left",
        (1, _) => "Bottom",
        _ => "Bottom right",
    };
    format!(
        "{area}, column {}, row {}",
        instance.cell[0] + 1,
        instance.cell[1] + 1
    )
}

pub fn field(
    app: &App,
    b: &mut B,
    c: &mut Col,
    id: FieldId,
    label: &str,
    placeholder: &str,
    value: &str,
) {
    let style = super::controls::font(b, 13.0, 400);
    let h = b.paragraph(c.x, c.y, c.w, label, &style, height(b, 22.0), b.p.ink1);
    let r = Rect::new(c.x, c.y + h, c.w, height(b, 32.0));
    crate::ui::text_field(app, b, r, id, None, placeholder, value, label);
    b.stroke(r, b.control_radius(r), b.px(1.0), b.p.edge);
    c.y = r.bottom + b.px(10.0);
}

pub fn select(
    b: &mut B,
    c: &mut Col,
    label: &str,
    value: Value,
    edit: Edit,
    mut options: Vec<(Value, String)>,
) {
    options.sort_by_key(|(_, label)| label != "As is");
    let shown = options
        .iter()
        .find(|(v, _)| v == &value)
        .map_or_else(|| "Custom".to_owned(), |(_, l)| l.clone());
    let k = key(("panel-select", c.view, edit.doc, edit.path.as_ref()));
    let action = Action::Choose(Choices {
        edit,
        options,
        current: Some(value),
    });
    let style = super::controls::font(b, 13.0, 400);
    let available = c.w - height(b, 16.0) - b.px(8.0) - c.mark;
    let value_width = b.measure(&shown, &style).0;
    let label_width = b.measure(label, &super::controls::font(b, 13.0, 500)).0;
    // A row whenever the label and the whole value fit side by side (the row's own gaps and
    // dropdown padding included); stacked only when they don't, as at larger text in a pane.
    if label_width + value_width + b.px(54.0) > available {
        // No room beside the label: the label, then the same boxed dropdown under it, full width.
        // The whole value stays readable (it wraps inside the box at larger text sizes).
        let line = height(b, 21.0);
        c.y += b.px(7.0);
        c.y += b.paragraph(c.x, c.y, available, label, &super::controls::font(b, 13.0, 500), line, b.p.ink1);
        c.y += b.px(4.0);
        let chevron = height(b, 16.0);
        let inner = c.w - b.px(24.0) - chevron - b.px(8.0);
        let lines = b.text.lines(&shown, &style, inner, usize::MAX).len().max(1) as f32;
        let field = Rect::new(c.x, c.y, c.w, (line * lines + b.px(11.0)).max(height(b, 32.0)));
        b.fill(field, b.px(radius::CONTROL), if b.hovered(k) { b.p.hover } else { b.p.fill });
        b.paragraph(field.left + b.px(12.0), field.top + (field.height() - line * lines) / 2.0, inner, &shown, &style, line, b.p.ink1);
        b.icon(Rect::new(field.right - chevron - b.px(10.0), field.top, chevron, field.height()), glyph::CHEVRON_DOWN, 15.0, b.p.ink3);
        b.hit(k, field, Role::ComboBox, &format!("{label} {shown}"), action, Behavior::Click);
        b.focus_ring(k, field, b.px(radius::CONTROL));
        c.y = field.bottom + b.px(10.0);
        b.hline(c.x, c.right(), c.y - 1.0, b.p.line.with_alpha(0.45));
        return;
    }
    row(b, c, None, label, &shown, "", None, action);
}

/// Two choices are a segment; three or more (or labels that do not fit) open a dropdown.
pub fn segments(
    b: &mut B,
    c: &mut Col,
    label: &str,
    value: Value,
    edit: Edit,
    options: Vec<(Value, String)>,
) {
    let labels: Vec<_> = options.iter().map(|(_, label)| label.as_str()).collect();
    let style = b.font(glaze_ui::controls::Font::Caption);
    let needed: f32 = labels
        .iter()
        .map(|label| b.measure(label, &style).0 + b.px(20.0))
        .sum();
    if options.len() > 2 || needed > c.w - b.px(4.0)
        || b.measure(label, &super::controls::font(b, 13.0, 500)).0 + c.mark > c.w
        || !options.iter().any(|(option, _)| *option == value)
    {
        select(b, c, label, value, edit, options);
        return;
    }
    let selected = options.iter().position(|(option, _)| *option == value);
    let w = needed + b.px(24.0);
    let label_w = b.measure(label, &super::controls::font(b, 13.0, 400)).0 + c.mark;
    if b.t.text_scale <= 1.0 && label_w + b.px(16.0) + w <= c.w {
        // Like every other row: the label, and its choice at the end.
        let h = super::controls::row_height(b, "");
        text(b, Rect::new(c.x, c.y, c.w - w - b.px(16.0), h), label, 13.0, 400, b.p.ink1, Align::Start);
        let track_h = height(b, 30.0);
        b.segmented(key(("panel-choice", c.view, edit.doc, edit.path.as_ref())),
            Rect::new(c.right() - w, c.y + (h - track_h) / 2.0, w, track_h), &labels, selected, label, true,
            |i| Action::Set(edit.clone(), options[i].0.clone()));
        c.y += h;
        b.hline(c.x, c.right(), c.y - 1.0, b.p.line.with_alpha(0.45));
        return;
    }
    let r = b.labeled_segments(
        key(("panel-choice", c.view, edit.doc, edit.path.as_ref())),
        Rect::new(c.x, c.y, c.w, 0.0),
        label,
        &labels,
        selected,
        |i| Action::Set(edit.clone(), options[i].0.clone()),
    );
    c.y = r.bottom + b.px(8.0);
}

pub fn toggle(b: &mut B, c: &mut Col, label: &str, caption: &str, on: bool, action: Action) {
    super::controls::switch_row(b, c, label, caption, on, Some(action));
}

pub fn action_button(b: &mut B, c: &mut Col, label: &str, action: Action) {
    let r = Rect::new(c.x, c.y + b.px(6.0), c.w, height(b, 30.0));
    button(b, r, label, None, false, true, action);
    c.y = r.bottom + b.px(8.0);
}

/// List creation stays beside its heading, before any scrollable rows.
pub fn group_action(
    b: &mut B,
    c: &mut Col,
    heading: &str,
    label: &str,
    action: Action,
    content: impl FnOnce(&mut B, &mut Col),
) {
    c.y += b.px(16.0);
    let h = height(b, 28.0);
    let width = b.measure(label, &super::controls::font(b, 13.0, 500)).0 + b.px(44.0);
    text(
        b,
        Rect::new(c.x, c.y, c.w - width - b.px(8.0), h),
        heading,
        13.0,
        600,
        b.p.ink1,
        Align::Start,
    );
    button(
        b,
        Rect::new(c.right() - width, c.y, width, h),
        label,
        Some(glyph::ADD),
        false,
        true,
        action,
    );
    c.y += h;
    group(b, c, "", content);
}

pub fn footer_height(app: &App) -> f32 {
    match app.panel.as_ref().map(|s| s.page) {
        Some(Page::AddWallpaper)
            if matches!(
                app.overlay,
                Some(crate::app::Overlay::AddWallpaper { source: None, .. })
            ) =>
        {
            0.0
        }
        Some(Page::FirstRun)
            if app.size.0 as f32 / app.scale < 400.0 || app.theme.ty.text_scale > 1.0 =>
        {
            104.0
        }
        Some(Page::AddWidget | Page::AddWallpaper | Page::AddModule | Page::FirstRun) => 64.0,
        Some(Page::History) if super::history::can_restore(app) => 64.0,
        _ => 0.0,
    }
}

pub fn footer(app: &App, b: &mut B, r: Rect) {
    if r.height() <= 0.0 {
        return;
    }
    // Pages end above the footer, so a frosted window needs nothing behind it.
    if app.frost.is_none() { b.fill(r, 0.0, b.p.chrome); }
    b.hline(r.left, r.right, r.top, b.p.line.with_alpha(0.45));
    let state = app.panel.as_ref().unwrap();
    let (secondary, cancel, primary, commit, enabled) = match state.page {
        Page::FirstRun => (
            "Skip setup",
            Action::FirstRunSkip,
            super::first_run::next_label(app),
            Action::FirstRunNext,
            true,
        ),
        Page::AddWidget => (
            "Cancel",
            open(Page::Widgets),
            "Add",
            Action::Panel(Command::AddWidget),
            state
                .add_widget
                .as_deref()
                .is_some_and(|id| can_add_widget(app, id) && widget_has_room(app, id)),
        ),
        Page::AddWallpaper => (
            "Cancel",
            open(Page::Wallpapers),
            if wallpapers::use_now(app) {
                "Add and use"
            } else {
                "Add"
            },
            Action::AddCommit(wallpapers::use_now(app)),
            wallpapers::can_add(app),
        ),
        Page::AddModule => (
            "Cancel",
            open(if app.nav.bar == Some(crate::actions::Bar::Dock) {
                Page::Dock
            } else {
                Page::Top
            }),
            "Add",
            Action::Panel(Command::AddModule),
            state
                .add_module
                .as_deref()
                .is_some_and(|id| bars::can_insert_module(app, id)),
        ),
        Page::History => (
            "Cancel",
            Action::Panel(Command::CancelRestore),
            "Restore this desktop",
            Action::Panel(Command::Restore),
            true,
        ),
        _ => return,
    };
    let enabled = enabled
        && !super::controls::relevant_docs(state.page)
            .iter()
            .any(|id| app.docs.doc(*id).issue.is_some());
    let gap = b.px(8.0);
    let stacked = state.page == Page::FirstRun && r.height() > b.px(64.0);
    // The window's footer keeps its two actions compact at the right; the panel splits its width.
    let compact = state.windowed && !stacked;
    let width = if stacked {
        r.width() - b.px(32.0)
    } else if compact {
        b.px(120.0)
    } else {
        (r.width() - b.px(32.0) - gap) / 2.0
    };
    let left = if compact { r.right - b.px(16.0) - width * 2.0 - gap } else { r.left + b.px(16.0) };
    b.hline(r.left, r.right, r.top, b.p.line);
    button(
        b,
        Rect::new(left, r.top + b.px(16.0), width, b.px(32.0)),
        secondary,
        None,
        false,
        true,
        cancel,
    );
    button(
        b,
        Rect::new(
            left + if stacked { 0.0 } else { width + gap },
            r.top + b.px(if stacked { 56.0 } else { 16.0 }),
            width,
            b.px(32.0),
        ),
        primary,
        None,
        true,
        enabled,
        commit,
    );
}

fn history(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "History", "Point at a change to preview it on every display");
    if super::history::partial_preview(app) {
        notice(b, c, "Partial preview · wallpaper unchanged");
    }
    let history = app.panel.as_ref().unwrap().history.borrow();
    if let Some(error) = &history.error {
        let mut actions = vec![];
        if let Some(path) = crate::panel::history::path(app) {
            actions.push(("Show file", Action::Reveal(path)));
        }
        if error != crate::docs::NEWER {
            actions.push(("Retry", Action::Panel(Command::RetryHistory)));
        }
        crate::panel::controls::feedback(b, c, error, actions);
    }
    let mut visible_pictures = std::collections::HashSet::new();
    group(b, c, "Desktop changes", |b, c| {
        for (i, entry) in history.entries.iter().enumerate().rev() {
            if entry.summary == "When Studio opened" || entry.title == "When Studio opened" {
                c.y += b.px(8.0);
                let line = height(b, 28.0);
                text(
                    b,
                    Rect::new(c.x, c.y, c.w, line),
                    &format!("Session started · {}", super::history::time_label(entry.at)),
                    12.0,
                    400,
                    b.p.ink3,
                    Align::Start,
                );
                c.y += line;
                b.hline(c.x, c.right(), c.y, b.p.line.with_alpha(0.45));
                continue;
            }
            let row_h = height(b, 84.0);
            let r = b.list_row_area(Rect::new(c.x, c.y, c.w, row_h));
            let k = key(("panel-history", i));
            super::choosers::preview_row(app, b, k, r, Action::Panel(Command::History(i)));
            if history.selected == Some(i) {
                b.fill(r, b.px(radius::CONTROL), b.p.selected);
            } else {
                b.wash(k, r, b.px(radius::CONTROL));
            }
            let pic = Rect::new(c.x, c.y + b.px(10.0), b.px(108.0), b.px(61.0));
            desktop_preview(app, b, pic, i, entry, &mut visible_pictures);
            let x = pic.right + b.px(12.0);
            let summary = if entry.summary.is_empty() {
                &entry.title
            } else {
                &entry.summary
            };
            text(
                b,
                Rect::new(x, c.y + b.px(8.0), c.right() - x, height(b, 30.0)),
                summary,
                13.0,
                500,
                b.p.ink1,
                Align::Start,
            );
            let when = format!(
                "{}{}",
                super::history::time_label(entry.at),
                if i + 1 == history.entries.len() {
                    " · Now"
                } else {
                    ""
                }
            );
            text(
                b,
                Rect::new(x, c.y + height(b, 38.0), c.right() - x, height(b, 22.0)),
                &when,
                12.0,
                400,
                b.p.ink3,
                Align::Start,
            );
            b.hit_checked(
                k,
                r,
                Role::RadioButton,
                &format!("{summary}, {when}, {}", entry.detail),
                Some(history.selected == Some(i)),
                Action::Panel(Command::History(i)),
                Behavior::Click,
            );
            b.focus_ring(k, r, b.px(radius::CONTROL));
            c.y += row_h;
        }
    });
    history
        .pictures
        .borrow_mut()
        .retain(|key, _| visible_pictures.contains(key));
}

fn desktop_preview(
    app: &App,
    b: &mut B,
    r: Rect,
    index: usize,
    entry: &super::history::Entry,
    visible: &mut std::collections::HashSet<super::history::PictureKey>,
) {
    if b.clip_rect().is_some_and(|clip| !r.intersects(&clip)) {
        return;
    }
    let size = (
        r.width().ceil().max(1.0) as u32,
        r.height().ceil().max(1.0) as u32,
    );
    let key = super::history::PictureKey { entry: index, size };
    visible.insert(key);
    let history = app.panel.as_ref().unwrap().history.borrow();
    let cached = history.pictures.borrow().get(&key).cloned();
    let picture = cached.or_else(|| {
        let picture = super::history::thumbnail(app, entry, size)?;
        let mut pictures = history.pictures.borrow_mut();
        let bytes: usize = pictures.values().map(|image| image.pixels.len()).sum();
        if bytes + picture.pixels.len() > 2 << 20 {
            pictures.clear();
        }
        if picture.pixels.len() <= 2 << 20 {
            pictures.insert(key, picture.clone());
        }
        Some(picture)
    });
    b.fill(r, b.px(radius::SMALL), b.p.fill);
    if let Some(picture) = picture {
        crate::stage::image_round(b, r, &picture, 1.0, b.px(6.0));
    }
}

fn search(app: &App, b: &mut B, c: &mut Col) {
    page_title(app,
        b,
        c,
        "Search",
        "Settings, actions and everything on your desktop",
    );
    super::controls::search(app, b, c);
    let results = crate::search::results(app);
    let query = app.text(&FieldId::Palette).trim().to_lowercase();
    let words: Vec<_> = query.split_whitespace().collect();
    let wallpapers: Vec<_> = app
        .library
        .items
        .iter()
        .enumerate()
        .filter(|(_, w)| {
            !query.is_empty()
                && !w.hidden
                && words
                    .iter()
                    .all(|word| format!("wallpaper {}", w.haystack()).contains(word))
        })
        .take(6)
        .map(|(i, _)| i)
        .collect();
    let widgets: Vec<_> = app
        .registry
        .widgets
        .iter()
        .filter(|(_, w)| {
            !query.is_empty()
                && words.iter().all(|word| {
                    format!(
                        "widget {} {}",
                        w.manifest.name,
                        w.manifest.description.as_deref().unwrap_or("")
                    )
                    .to_lowercase()
                    .contains(word)
                })
        })
        .take(8)
        .collect();
    let found = !results.is_empty() || !wallpapers.is_empty() || !widgets.is_empty();
    crate::request::view(app, b, c, found);
    if !found && crate::describe::who(app).is_none() {
        notice(
            b,
            c,
            "Nothing found. Try a setting, wallpaper or widget name.",
        );
    }
    for name in [
        "Settings",
        "On your desktop",
        "Actions",
        "Wallpapers",
        "Widgets",
        "Integrations",
        "History",
        "Go to",
        "Recent",
    ] {
        if name == "Wallpapers" {
            if !wallpapers.is_empty() {
                group(b, c, "Wallpapers", |b, c| {
                    wallpapers::cards(app, b, c, &wallpapers)
                });
            }
            continue;
        }
        if name == "Widgets" {
            if !widgets.is_empty() {
                group(b, c, "Widgets", |b, c| {
                    for (id, widget) in &widgets {
                        crate::panel::icons::row(
                            app,
                            b,
                            c,
                            id,
                            crate::editing::widgets::glyph_of(id),
                            &widget.manifest.name,
                            "Add to your desktop",
                            false,
                            Action::Panel(Command::PickWidget((*id).clone())),
                        );
                    }
                });
            }
            continue;
        }
        let items: Vec<_> = results
            .iter()
            .enumerate()
            .filter(|(_, e)| e.group == name && e.action != Action::Peek)
            .collect();
        if items.is_empty() {
            continue;
        }
        group(
            b,
            c,
            if name == "Integrations" {
                "Connections"
            } else {
                name
            },
            |b, c| {
                for (i, entry) in items {
                    if let Some(s) = entry.id.strip_prefix("setting:").and_then(crate::settings::Setting::get)
                        && editable_here(s)
                    {
                        found_setting(app, b, c, s);
                        continue;
                    }
                    row(
                        b,
                        c,
                        Some(entry.glyph),
                        &entry.title,
                        "",
                        &entry.section,
                        None,
                        Action::Panel(Command::Search(i)),
                    );
                }
            },
        );
    }
}

/// Settings whose control works outside its page. A bar's belong to the display picked on its
/// page, and reports can't be switched on in a build that has none.
pub fn editable_here(s: &crate::settings::Setting) -> bool {
    use crate::settings::{Kind, Place};
    !matches!(s.kind, Kind::Custom | Kind::Text { .. })
        && !matches!(s.place, Place::Bars(_) | Place::BarsPanel(_))
        && (s.place != Place::Settings(crate::actions::Section::Privacy) || glaze_telemetry::available())
}

/// A found setting is its own control, with where it lives under it: a click there opens the page.
pub fn found_setting(app: &App, b: &mut B, c: &mut Col, s: &'static crate::settings::Setting) {
    super::controls::setting(app, b, c, s.id, s.label, "");
    // The row's own line moves below the place.
    b.fill(Rect::new(c.x, c.y - 1.0, c.w, 1.0), 0.0, b.p.panel);
    c.y -= b.px(6.0);
    let style = super::controls::font(b, 12.0, 400);
    let crumb = s.place.crumb();
    let r = Rect::new(c.x, c.y, b.measure(crumb, &style).0 + b.px(20.0), height(b, 22.0));
    let k = key(("search-place", s.id));
    let ink = if b.hovered(k) { b.p.ink1 } else { b.p.ink3 };
    b.text_in(r, crumb, &style, ink, Align::Start);
    b.icon(Rect::new(r.right - b.px(16.0), r.top, b.px(14.0), r.height()), glyph::CHEVRON_RIGHT, 11.0, ink);
    b.hit(k, r, Role::Link, &format!("Open {crumb}"), Action::Panel(Command::OpenSetting(s.id)), Behavior::Click);
    b.focus_ring(k, r, b.px(radius::SMALL));
    c.y += r.height() + b.px(6.0);
    b.hline(c.x, c.right(), c.y - 1.0, b.p.line.with_alpha(0.45));
}

/// Opens the page a setting is on and scrolls to it.
pub fn open_setting(app: &mut App, id: &'static str) {
    let Some(s) = crate::settings::Setting::get(id) else { return };
    // Asked for by name: the first steps wait for the next time Studio opens.
    app.overlay = None;
    app.reveal(s);
    let page = match s.place {
        crate::settings::Place::Look { windows } => {
            if windows {
                Page::Windows
            } else {
                Page::Look
            }
        }
        crate::settings::Place::Bars(Some(crate::actions::Bar::Top)) => Page::Top,
        crate::settings::Place::Bars(Some(crate::actions::Bar::Dock)) => Page::Dock,
        crate::settings::Place::Bars(_) => Page::Bars,
        crate::settings::Place::BarsPanel(_) => Page::BarPanel,
        crate::settings::Place::Settings(section) => section_page(section),
        crate::settings::Place::Page(page) => legacy_page(page),
        crate::settings::Place::Themes => Page::Themes,
    };
    app.panel.as_mut().unwrap().page = page;
    let view = key(("studio-panel", page));
    app.nav.more.insert(key(("panel-more", view)));
}

pub fn run_search(app: &mut App, index: usize) {
    let Some(entry) = crate::search::results(app).get(index).cloned() else {
        return;
    };
    if let Some(id) = entry.id.strip_prefix("setting:").and_then(crate::settings::Setting::get) {
        return open_setting(app, id.id);
    }
    let reveal = entry.reveal.clone();
    match entry.action {
        Action::Nav(page) => app.panel.as_mut().unwrap().page = legacy_page(page),
        Action::Section(section) => app.panel.as_mut().unwrap().page = section_page(section),
        Action::AddWidget(id) => {
            app.panel.as_mut().unwrap().add_widget = Some(id);
            app.panel.as_mut().unwrap().page = Page::AddWidget;
        }
        Action::SelectIntegration(i) => {
            app.nav.integration = i;
            app.panel.as_mut().unwrap().page = Page::Connection;
        }
        Action::SelectWidget(Some(id)) => {
            if let Some(instance) = crate::editing::widgets::layout(app).get(&id) {
                app.nav.display = app
                    .monitors
                    .iter()
                    .position(|m| m.device == instance.monitor)
                    .unwrap_or(0);
            }
            app.run(Action::SelectWidget(Some(id)));
        }
        Action::Panel(Command::History(index)) => {
            app.panel.as_mut().unwrap().page = Page::History;
            app.run(Action::Panel(Command::History(index)));
        }
        action => app.run(action),
    }
    if let Some(label) = reveal {
        let page = app.panel.as_ref().unwrap().page;
        app.panel.as_mut().unwrap().search_match = Some((page, label));
        app.nav
            .more
            .insert(key(("panel-more", key(("studio-panel", page)))));
        app.pending_reveal = Some("panel-search-match");
        app.anchors.borrow_mut().remove("panel-search-match");
        app.flash = Some(("panel-search-match", std::time::Instant::now()));
    }
}

/// Dynamic manifest controls use one reusable anchor, never leaked strings for search IDs.
pub fn reveal_search(app: &App, b: &mut B, page: Page, first_target: usize) {
    let Some((on_page, label)) = app
        .panel
        .as_ref()
        .and_then(|state| state.search_match.as_ref())
    else {
        return;
    };
    if *on_page != page {
        return;
    }
    let target = b
        .targets
        .iter()
        .enumerate()
        .skip(first_target)
        .find_map(|(index, target)| {
            let hit = b.list.hits.iter().find(|hit| hit.id == index as u32 + 1)?;
            (hit.label.as_ref() == label
                || hit.label.starts_with(&format!("{label}:"))
                || hit.label.starts_with(&format!("{label},"))
                || hit
                    .label
                    .strip_prefix("Change ")
                    .is_some_and(|choice| choice.starts_with(&format!("{label}:"))))
            .then_some(target.rect)
        })
        .or_else(|| {
            b.list.ops.iter().find_map(|op| match op {
                glaze_ui::Op::Text { rect, text, .. } if text.as_ref() == label => Some(*rect),
                _ => None,
            })
        });
    if let Some(rect) = target {
        crate::ui::anchor(
            app,
            "panel-search-match",
            key(("studio-panel", page)),
            rect.top,
        );
        if app
            .flash
            .is_some_and(|(id, at)| id == "panel-search-match" && at.elapsed().as_secs_f32() < 2.0)
        {
            b.stroke(rect.inflate(b.px(2.0)), b.px(radius::CONTROL), b.px(2.0), b.p.ink2);
        }
    }
}

fn legacy_page(page: crate::actions::Page) -> Page {
    match page {
        crate::actions::Page::Home => Page::Root,
        crate::actions::Page::Wallpapers => Page::Wallpapers,
        crate::actions::Page::Look => Page::Look,
        crate::actions::Page::Widgets => Page::Widgets,
        crate::actions::Page::Bars => Page::Bars,
        crate::actions::Page::Integrations => Page::Connections,
        crate::actions::Page::Settings => Page::Settings,
    }
}

pub(crate) fn section_page(section: crate::actions::Section) -> Page {
    match section {
        crate::actions::Section::Time => Page::Time,
        crate::actions::Section::Files => Page::Files,
        crate::actions::Section::Replace => Page::Replace,
        crate::actions::Section::Capture => Page::Capture,
        crate::actions::Section::Privacy => Page::Privacy,
        crate::actions::Section::General => Page::General,
        crate::actions::Section::Extras => Page::Extras,
        crate::actions::Section::Assistant => Page::Assistant,
        crate::actions::Section::Backup => Page::Backup,
        crate::actions::Section::Performance => Page::Performance,
        crate::actions::Section::Desktop => Page::DesktopMenu,
        crate::actions::Section::Arrange => Page::Arrange,
        crate::actions::Section::Keyboard => Page::Keyboard,
        crate::actions::Section::Troubleshoot => Page::Troubleshoot,
        crate::actions::Section::About => Page::About,
    }
}

/// A numeric editor using the same slider drag semantics as the table-driven settings.
pub fn number(
    app: &App,
    b: &mut B,
    c: &mut Col,
    doc: DocId,
    path: &str,
    label: &str,
    range: (f64, f64, f64),
    fallback: f64,
) {
    let source = if doc == DocId::Bars {
        bars::bar_value(app, path)
    } else {
        app.get(doc, path).cloned()
    };
    let value = source.as_ref().and_then(Value::as_f64).unwrap_or(fallback);
    super::material::row(
        b,
        c,
        label,
        value,
        range,
        &super::controls::unit(
            value,
            if matches!(label, "Corners" | "Padding" | "Text size") {
                "px"
            } else if label.starts_with("Orange") || label.starts_with("Red") {
                "%"
            } else {
                ""
            },
        ),
        Edit::new(doc, path, label),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn large_select_stacks_and_renders_the_entire_value() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.size = (360, 760);
        app.theme.ty.text_scale = 1.5;
        let p = crate::panel::palette_for(&app);
        let mut b =
            glaze_ui::controls::Builder::new(&mut ui.text, &p, &app.theme.ty, 1.0, &app.input);
        let mut c = Col {
            x: 28.0,
            y: 0.0,
            w: 304.0,
            view: key("select-test"),
            mark: 0.0,
        };
        let value = "Follow the wallpaper's appearance and motion";
        select(
            &mut b,
            &mut c,
            "Background",
            json!("long"),
            Edit::new(DocId::Studio, "/test", "Background"),
            vec![(json!("long"), value.into())],
        );
        let texts: Vec<_> = b
            .list
            .ops
            .iter()
            .filter_map(|op| {
                if let glaze_ui::Op::Text { text, .. } = op {
                    Some(text.as_ref())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(texts[0], "Background");
        assert_eq!(texts[1..].join(" "), value);
        assert!(c.y > 70.0);
        assert_eq!(b.targets.len(), 1);
    }
    #[test]
    fn widget_room_state_and_creation_use_the_actual_display_extent() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(crate::panel::State::default());
        app.monitors.truncate(1);
        let grid =
            crate::stage::grid_for(&crate::editing::widgets::layout(&app), app.display().unwrap());
        assert!(grid.cols > 30);
        let widgets = serde_json::json!({"version":2,"instances":[{"instance":"cover","widget":"clock","monitor":"","cell":[0,0],"size":[24,grid.rows]}]});
        app.docs = crate::docs::Docs::fixture(["{}", "{}", &widgets.to_string(), "{}"]);
        assert!(widget_has_room(&app, "clock"));
        app.run(Action::AddWidget("clock".into()));
        let layout = crate::editing::widgets::layout(&app);
        assert_eq!(layout.instances.len(), 2);
        assert!(layout.instances[1].cell[0] >= 24);
        let widgets = serde_json::json!({"version":2,"instances":[{"instance":"cover","widget":"clock","monitor":"","cell":[0,0],"size":[grid.cols,grid.rows]}]});
        app.docs = crate::docs::Docs::fixture(["{}", "{}", &widgets.to_string(), "{}"]);
        assert!(!widget_has_room(&app, "clock"));
        app.run(Action::AddWidget("clock".into()));
        assert_eq!(crate::editing::widgets::layout(&app).instances.len(), 1);
        assert!(
            app.toast
                .as_ref()
                .unwrap()
                .action
                .as_ref()
                .is_some_and(|(label, _)| label == "Make room")
        );
    }
}
