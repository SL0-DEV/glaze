//! Kit-only browser layout. The row range is computed before building paint operations: a
//! 100,000-entry folder produces the same amount of drawing work as a small folder.
use crate::{
    app::*,
    model::{self, View},
    shell,
};
use anyhow::Result;
use glaze_ui::{icons::Icon, *};
use std::time::Instant;

pub fn column_widths(app: &App, width: f32) -> [f32; 4] {
    let s = app.surface.scale();
    let widths = if width < 700.0 * s {
        [width * 0.42, width * 0.24, width * 0.18, width * 0.16]
    } else if app.preferences.widths.len() == 4
        && app
            .preferences
            .widths
            .iter()
            .all(|w| (60.0..=700.0).contains(w))
    {
        std::array::from_fn(|i| app.preferences.widths[i] * s)
    } else {
        [width - 470.0 * s, 190.0 * s, 170.0 * s, 110.0 * s]
    };
    fit_columns(widths, width, s)
}

/// Shrink only the slack above each column's minimum. Saved widths can exceed
/// the client after opening Preview, but the name icon and padding still need space.
fn fit_columns(widths: [f32; 4], width: f32, scale: f32) -> [f32; 4] {
    let min = (60.0 * scale).min(width / 4.0);
    let extra = (widths.iter().sum::<f32>() - 4.0 * min).max(1.0);
    let ratio = ((width - 4.0 * min) / extra).min(1.0);
    let mut edge = 0.0_f32;
    widths.map(|w| {
        let start = edge.round();
        edge += min + (w - min) * ratio;
        edge.round() - start
    })
}

fn fit_image(slot: Rect, width: u32, height: u32) -> Rect {
    let scale = slot.width().min(slot.height()) / width.max(height).max(1) as f32;
    slot.place(
        (width as f32 * scale).round().max(1.0),
        (height as f32 * scale).round().max(1.0),
        Align::Center,
        Align::Center,
    )
}

fn caption(f: &mut Frame<'_>, area: Rect, name: &str, color: Rgba) {
    let role = TextRole::Callout;
    let font = f.font(role);
    let line = f.line(role);
    // Short names are common. Avoid a second DirectWrite layout just to wrap them.
    if f.text.measure(name, &font).0 <= area.width() {
        f.text_in(area.take_top(line, 0.0).0, name, role, color, Align::Center);
        return;
    }
    for (index, text) in f
        .text
        .lines(name, &font, area.width(), 2)
        .iter()
        .enumerate()
    {
        let row = Rect::new(
            area.left,
            area.top + index as f32 * line,
            area.width(),
            line,
        );
        f.text_in(row, text, role, color, Align::Center);
    }
}

fn field(
    f: &mut Frame<'_>,
    well: Rect,
    value: &TextField,
    placeholder: &str,
    active: bool,
    icon: Option<Icon>,
) -> Rect {
    let inner = f.field_frame(
        well,
        placeholder,
        value.text().unwrap_or_default().is_empty(),
        active,
        icon,
    );
    let line = f.line(TextRole::Body).min(inner.height());
    let inner = Rect::new(
        inner.left,
        (inner.top + (inner.height() - line) / 2.0).round(),
        inner.width(),
        line,
    );
    value.set_rect(inner);
    f.push(Op::TextField {
        rect: inner,
        field: value.clone(),
        revision: value.revision(),
    });
    if active && let Some(caret) = value.caret() {
        f.fill(caret, 0.0, f.theme.color.label);
    }
    inner
}

pub fn draw(app: &mut App, ui: &mut Ui) -> Result<()> {
    app.update_preview()?;
    let ((width, height), ready) = app.prepare_backdrop();
    if width == 0 || height == 0 {
        return Ok(());
    }
    let bounds = Rect::new(0.0, 0.0, width as f32, height as f32);
    let glass = app.glass_active;
    let s = app.surface.scale();
    let now = Instant::now();
    let px = |value: f32| (value * s).round();
    let theme = &app.theme;
    let color = theme.color;
    let mut f = Frame::new(&mut ui.text, theme, s, &app.interaction);
    let radius = glaze_ui::app_window::corner_radius(app.surface.hwnd());
    if let Some(surface) = f.surface_shaped(bounds, radius, ready) {
        // Keep local contrast even while DWM is refreshing a moved backdrop.
        let strength = 0.6 * surface.material.tint.a;
        f.fill(bounds, radius, surface.material.tint.with_alpha(strength));
    }
    let (title, rest) = bounds.take_top(px(46.0), 0.0);
    let (tabs, rest) = rest.take_top(px(40.0), 0.0);
    let (navigation, rest) = rest.take_top(px(58.0), 0.0);
    let (status, body) = rest.take_bottom(px(32.0), 0.0);
    let (sidebar, main) = body.take_left(px(208.0), 0.0);
    let (commands, main) = main.take_top(px(52.0), 0.0);
    let (preview, main) = if app.preferences.preview {
        main.take_right(px(320.0).min(main.width() * 0.40), px(8.0))
    } else {
        (Rect::default(), main)
    };
    let inset = px(16.0);

    // Our title area keeps native drag, resize, Aero Snap and caption button semantics.
    f.icon(
        Rect::new(px(18.0), title.top + px(10.0), px(26.0), px(26.0)),
        Icon::Folder,
        21.0,
        color.accent,
    );
    f.text_in(
        Rect::new(px(52.0), title.top, px(120.0), title.height()),
        "Files",
        TextRole::Headline,
        color.label,
        Align::Start,
    );
    let buttons = title.take_right(px(138.0), 0.0).0;
    let mut chrome = vec![(title, Chrome::Caption)];
    for (index, id, icon, label, kind) in [
        (0, MINIMIZE, Icon::Remove, "Minimize", Chrome::Minimize),
        (1, MAXIMIZE, Icon::Window, "Maximize", Chrome::Maximize),
        (2, CLOSE, Icon::Close, "Close", Chrome::Close),
    ] {
        let rect = Rect::new(
            buttons.left + px(46.0) * index as f32,
            buttons.top,
            px(46.0),
            buttons.height(),
        );
        f.quiet_icon_button(id, rect, icon, label, true, false);
        chrome.push((rect, kind));
    }
    app.surface.set_chrome(&chrome);

    let tab_area = tabs.inset(Insets::xy(px(14.0), px(3.0)));
    let visible_tabs = app
        .tabs
        .len()
        .min(((tab_area.width() - px(42.0)) / px(120.0)).floor().max(1.0) as usize);
    let first_tab = app
        .active_tab
        .saturating_sub(visible_tabs - 1)
        .min(app.tabs.len() - visible_tabs);
    let tab_width = ((tab_area.width() - px(42.0)) / visible_tabs as f32).min(px(208.0));
    for (index, tab) in app
        .tabs
        .iter()
        .enumerate()
        .skip(first_tab)
        .take(visible_tabs)
    {
        let rect = Rect::new(
            tab_area.left + tab_width * (index - first_tab) as f32,
            tab_area.top,
            tab_width - px(4.0),
            tab_area.height(),
        );
        let id = TAB + index as u32;
        if index == app.active_tab {
            f.fill(rect, px(7.0), color.fill);
        }
        f.wash(id, rect, px(7.0), true);
        let (close, label) = rect.take_right(px(28.0), px(2.0));
        f.text_in(
            label.inset(Insets::xy(px(10.0), 0.0)),
            tab.label(),
            TextRole::Callout,
            if index == app.active_tab {
                color.label
            } else {
                color.secondary
            },
            Align::Start,
        );
        f.hit(
            id,
            rect,
            Role::Tab,
            tab.label(),
            true,
            Some(index == app.active_tab),
        );
        f.quiet_icon_button(
            TAB_CLOSE + index as u32,
            close,
            Icon::Close,
            "Close tab (Ctrl+W)",
            true,
            false,
        );
    }
    let new = Rect::new(
        tab_area.left + tab_width * visible_tabs as f32,
        tab_area.top,
        px(34.0),
        tab_area.height(),
    );
    f.quiet_icon_button(NEW_TAB, new, Icon::Add, "New tab (Ctrl+T)", true, false);

    let nav = navigation.inset(Insets::xy(px(14.0), px(9.0)));
    let (moves, nav) = nav.take_left(px(122.0), px(10.0));
    for (index, id, icon, label, enabled) in [
        (
            0,
            BACK,
            Icon::ChevronLeft,
            "Back (Alt+Left)",
            app.history.can_back(),
        ),
        (
            1,
            FORWARD,
            Icon::ChevronRight,
            "Forward (Alt+Right)",
            app.history.can_forward(),
        ),
        (
            2,
            UP,
            Icon::ChevronUp,
            "Up (Alt+Up)",
            app.location.as_ref().is_some_and(|l| l.parent.is_some()),
        ),
    ] {
        let rect = Rect::new(
            moves.left + px(40.0) * index as f32,
            moves.top,
            px(36.0),
            moves.height(),
        );
        f.quiet_icon_button(id, rect, icon, label, enabled, false);
    }
    let (search, address) = nav.take_right(px(260.0).min(nav.width() * 0.36), px(12.0));
    let search_inner = field(
        &mut f,
        search,
        &app.search,
        "Search files",
        app.field == Field::Search,
        Some(Icon::Search),
    );
    f.hit(
        SEARCH,
        search,
        Role::TextInput,
        "Search files (Ctrl+E)",
        true,
        None,
    );
    let address_inner;
    let mut crumbs = Vec::new();
    f.hit(
        ADDRESS,
        address,
        Role::TextInput,
        "Address (Ctrl+L)",
        true,
        None,
    );
    if app.field == Field::Address {
        address_inner = field(
            &mut f,
            address,
            &app.address,
            "Folder path or shell: location",
            true,
            None,
        );
    } else {
        address_inner = f.field_frame(address, "", false, false, None);
        f.icon(
            Rect::new(
                address_inner.left,
                address_inner.top,
                px(26.0),
                address_inner.height(),
            ),
            Icon::Folder,
            16.0,
            color.secondary,
        );
        let mut x = address_inner.left + px(30.0);
        if let Some(location) = &app.location {
            let components = breadcrumbs(location);
            // Keep the current folder visible in narrow windows; Ctrl+L exposes the full path.
            let available = address_inner.right - x;
            let estimated: f32 = components
                .iter()
                .map(|(name, _)| name.chars().count() as f32 * px(7.0) + px(32.0))
                .sum();
            let components = if estimated > available && components.len() > 2 {
                components
                    .into_iter()
                    .rev()
                    .take(2)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect()
            } else {
                components
            };
            for (name, path) in components {
                let measured = f.text.measure(&name, &f.font(TextRole::Body)).0;
                let w = (measured + px(20.0)).min((address_inner.right - x).max(0.0));
                if w < px(22.0) {
                    break;
                }
                let rect = Rect::new(x, address_inner.top, w, address_inner.height());
                let id = CRUMB + crumbs.len() as u32;
                f.wash(id, rect, px(5.0), true);
                f.text_in(
                    rect.inset(Insets::xy(px(8.0), 0.0)),
                    &name,
                    TextRole::Body,
                    color.label,
                    Align::Start,
                );
                f.hit(id, rect, Role::Button, &name, true, None);
                crumbs.push(path);
                x += w;
                if x + px(18.0) < address_inner.right {
                    f.icon(
                        Rect::new(x, address_inner.top, px(18.0), address_inner.height()),
                        Icon::ChevronRight,
                        12.0,
                        color.tertiary,
                    );
                    x += px(18.0);
                }
            }
        } else {
            f.text_in(
                address_inner.offset(px(30.0), 0.0),
                "Opening folder…",
                TextRole::Body,
                color.secondary,
                Align::Start,
            );
        }
    }

    f.fill(sidebar, 0.0, color.well.with_alpha(color.well.a * 0.55));
    let (side_title, side_list) = sidebar
        .inset(Insets::xy(px(12.0), px(10.0)))
        .take_top(px(32.0), px(4.0));
    f.text_in(
        side_title.inset(Insets::xy(px(10.0), 0.0)),
        "Places",
        TextRole::Subheadline,
        color.tertiary,
        Align::Start,
    );
    let side_h = px(38.0);
    let side_offset = app.sidebar_scroll.offset(now);
    f.scroll(side_list, &app.sidebar_scroll, now, |f, origin| {
        for index in
            model::visible_range(app.sidebar.len(), side_offset, side_list.height(), side_h)
        {
            let (name, path, icon) = &app.sidebar[index];
            let rect = Rect::new(
                origin.x,
                origin.y + index as f32 * side_h,
                side_list.width(),
                side_h - px(2.0),
            );
            let selected = app
                .location
                .as_ref()
                .is_some_and(|l| l.path.eq_ignore_ascii_case(path));
            f.row(
                &ListRow {
                    id: SIDEBAR + index as u32,
                    lead: Lead::Icon(*icon),
                    title: name,
                    subtitle: None,
                    accessory: Accessory::None,
                    selected,
                    enabled: true,
                },
                rect,
            );
        }
        app.sidebar.len() as f32 * side_h
    });

    let command_inner = commands.inset(Insets::xy(inset, px(8.0)));
    let (modes, mut actions) = command_inner.take_right(px(152.0), px(10.0));
    let new_width = f.button_size("New folder", true).0;
    let (new, remaining) = actions.take_left(new_width, px(12.0));
    actions = remaining;
    f.button(
        NEW,
        new,
        "New folder",
        Some(Icon::Add),
        ButtonKind::Plain,
        !app.busy && app.location.as_ref().is_some_and(|l| l.filesystem),
    );
    for (id, icon, label, enabled) in [
        (
            CUT,
            Icon::Edit,
            "Cut (Ctrl+X)",
            app.can_modify_selection(),
        ),
        (
            COPY,
            Icon::Copy,
            "Copy (Ctrl+C)",
            !app.selection.items.is_empty(),
        ),
        (
            PASTE,
            Icon::Clipboard,
            "Paste (Ctrl+V)",
            app.location.as_ref().is_some_and(|l| l.filesystem) && clipboard_has_files(),
        ),
        (
            RENAME,
            Icon::Notes,
            "Rename (F2)",
            app.can_rename_selection(),
        ),
        (
            DELETE,
            Icon::Delete,
            "Recycle (Delete)",
            app.can_modify_selection(),
        ),
    ] {
        let (rect, rest) = actions.take_left(px(36.0), px(2.0));
        actions = rest;
        f.quiet_icon_button(id, rect, icon, label, enabled && !app.busy, false);
    }
    let (detail, modes) = modes.take_left(px(36.0), px(3.0));
    let (icons, rest_modes) = modes.take_left(px(36.0), px(3.0));
    let (preview_button, more) = rest_modes.take_left(px(36.0), px(3.0));
    f.quiet_icon_button(
        PREVIEW,
        preview_button,
        Icon::Window,
        "Preview pane (Alt+P)",
        true,
        app.preferences.preview,
    );
    f.quiet_icon_button(
        DETAILS,
        detail,
        Icon::Grip,
        "Details view",
        true,
        app.preferences.view == View::Details,
    );
    f.quiet_icon_button(
        ICONS,
        icons,
        Icon::Apps,
        "Icons view",
        true,
        app.preferences.view == View::Icons,
    );
    f.quiet_icon_button(MORE, more, Icon::More, "More actions", true, false);

    let (heading, content) = main.take_top(px(44.0), 0.0);
    let this_pc = app
        .location
        .as_ref()
        .is_some_and(shell::Location::is_this_pc);
    let content = content.inset(Insets::xy(inset, px(3.0)));
    let widths = column_widths(app, content.width());
    let mut boundaries = Vec::new();
    if !this_pc && app.preferences.view == View::Details {
        f.separator(
            heading.left + inset,
            heading.right - inset,
            heading.bottom - px(1.0),
        );
        let mut x = heading.left + inset;
        for (index, name) in ["Name", "Date modified", "Type", "Size"]
            .into_iter()
            .enumerate()
        {
            let rect = Rect::new(
                x,
                heading.top + px(4.0),
                widths[index],
                heading.height() - px(8.0),
            );
            let label = if app.sort.column as usize == index {
                format!("{name}  {}", if app.sort.descending { "↓" } else { "↑" })
            } else {
                name.into()
            };
            let id = HEADER + index as u32;
            f.wash(id, rect, px(5.0), true);
            let size_column = index == 3;
            let mut label_rect = rect.inset(Insets::xy(px(10.0), 0.0));
            if size_column {
                label_rect.right -= px(4.0);
            }
            f.text_in(
                label_rect,
                &label,
                TextRole::Subheadline,
                color.secondary,
                if size_column {
                    Align::End
                } else {
                    Align::Start
                },
            );
            f.hit(id, rect, Role::Button, &label, true, None);
            x += widths[index];
            if index < 3 {
                boundaries.push(x);
            }
        }
    } else {
        let title = app.location.as_ref().map_or("Files", |l| l.name.as_str());
        f.text_in(
            heading.inset(Insets::xy(inset, 0.0)),
            title,
            TextRole::Title3,
            color.label,
            Align::Start,
        );
    }

    let mut rows = Vec::new();
    let mut size_tooltip = None;
    let max_exact = if app.indexed && !app.query_text.is_empty() {
        app.shown
            .iter()
            .filter(|e| e.directory)
            .filter_map(|e| e.size.and_then(model::Size::exact))
            .max()
    } else {
        app.sizes
            .values()
            .copied()
            .filter_map(model::Size::exact)
            .max()
    }
    .unwrap_or(1)
    .max(1);
    let (row_height, columns) = if this_pc {
        (
            px(100.0),
            (content.width() / px(300.0)).floor().max(1.0) as usize,
        )
    } else if app.preferences.view == View::Details {
        (px(34.0).max(f.line(TextRole::Body) + px(10.0)), 1)
    } else {
        (
            px(96.0) + 2.0 * f.line(TextRole::Callout),
            (content.width() / px(120.0)).floor().max(1.0) as usize,
        )
    };
    let count = app.shown.len().div_ceil(columns);
    app.scroll
        .set_extent(count as f32 * row_height, content.height());
    if (columns != app.geometry.grid_columns || row_height != app.geometry.row)
        && let Some(index) = app.selection.focus
    {
        let top = (index / columns) as f32 * row_height;
        let offset = app.scroll.offset(now);
        if top < offset || top + row_height > offset + content.height() {
            // A layout switch can span thousands of rows. Position the focused
            // item immediately without animating through all intervening folders.
            app.scroll.reset();
            app.scroll.scroll_by(top, false, now);
        }
    }
    let offset = app.scroll.offset(now);
    let icon_size = app.icon_size();
    if app.shown.is_empty() {
        if let Some(error) = &app.error {
            f.empty(
                content,
                Some(Icon::Warning),
                "Couldn’t open this location",
                Some(error),
            );
        } else if app.loading {
            f.empty(
                content,
                Some(Icon::Folder),
                "Opening folder…",
                Some("Files will appear as they arrive."),
            );
        } else if !app.query_text.is_empty() {
            f.empty(
                content,
                Some(Icon::Search),
                "No matching files",
                Some("Try another name, or clear the search."),
            );
        } else {
            f.empty(
                content,
                Some(Icon::Folder),
                "This folder is empty",
                Some("Create a folder or paste files here."),
            );
        }
    }
    f.scroll(content, &app.scroll, now, |f, origin| {
        for row in model::visible_range(count, offset, content.height(), row_height) {
            for column in 0..columns {
                let index = row * columns + column;
                let Some(entry) = app.shown.get(index) else {
                    break;
                };
                let cell_width = content.width() / columns as f32;
                let left = (origin.x + column as f32 * cell_width).round();
                let right = (origin.x + (column + 1) as f32 * cell_width).round();
                let rect = Rect::new(
                    left,
                    (origin.y + row as f32 * row_height).round(),
                    right - left,
                    row_height - px(2.0),
                );
                rows.push((index, rect.intersect(content)));
                let id = ITEM + index as u32;
                let selected = app.selection.items.contains(&index);
                if selected {
                    f.fill(rect, px(5.0), color.accent_wash);
                }
                f.wash(id, rect, px(5.0), true);
                if app.selection.focus == Some(index) && app.interaction.focus_visible {
                    f.focus_ring(id, rect, px(5.0));
                }
                let decoration = app
                    .decorations
                    .get(&(entry.path.clone(), icon_size))
                    .and_then(Option::as_ref);
                let name = decoration.map_or(entry.name.as_str(), |d| d.name.as_str());
                let label_color = if entry.hidden {
                    color.secondary
                } else {
                    color.label
                };
                let image = decoration.and_then(|d| d.image.as_ref());
                let icon = if entry.directory {
                    Icon::Folder
                } else {
                    Icon::File
                };
                if this_pc {
                    let inner = rect.inset(Insets::xy(px(14.0), px(12.0)));
                    let (slot, text) = inner.take_left(px(36.0), px(14.0));
                    let icon_rect = slot.place(px(32.0), px(32.0), Align::Center, Align::Center);
                    if let Some(image) = image {
                        f.push(Op::Image {
                            rect: fit_image(icon_rect, image.width, image.height),
                            image: image.clone(),
                            opacity: 1.0,
                            source: None,
                        });
                    } else {
                        f.icon(icon_rect, Icon::Layers, 30.0, color.secondary);
                    }
                    f.text_in(
                        Rect::new(text.left, text.top, text.width(), px(26.0)),
                        name,
                        TextRole::Body,
                        label_color,
                        Align::Start,
                    );
                    if shell::drive_root(&entry.path) {
                        let space = app.drive_spaces.get(&entry.path);
                        let bar = Rect::new(text.left, text.top + px(34.0), text.width(), px(5.0));
                        f.fill(bar, px(2.0), color.fill);
                        if let Some(Some(space)) = space {
                            f.fill(
                                Rect::new(
                                    bar.left,
                                    bar.top,
                                    bar.width() * space.used(),
                                    bar.height(),
                                ),
                                px(2.0),
                                if space.used() >= 0.9 {
                                    color.destructive
                                } else {
                                    color.accent
                                },
                            );
                        }
                        let label = match space {
                            Some(Some(space)) => space.label(),
                            Some(None) => "Space unavailable".into(),
                            None => "Checking space…".into(),
                        };
                        f.text_in(
                            Rect::new(text.left, text.top + px(44.0), text.width(), px(22.0)),
                            &label,
                            TextRole::Footnote,
                            color.secondary,
                            Align::Start,
                        );
                    }
                } else if app.preferences.view == View::Details {
                    let icon_rect = rect.inset(Insets::xy(px(8.0), 0.0)).place(
                        px(20.0),
                        px(20.0),
                        Align::Start,
                        Align::Center,
                    );
                    if let Some(image) = image {
                        f.push(Op::Image {
                            rect: fit_image(icon_rect, image.width, image.height),
                            image: image.clone(),
                            opacity: if entry.hidden { 0.6 } else { 1.0 },
                            source: None,
                        });
                    } else {
                        f.icon(
                            icon_rect,
                            icon,
                            18.0,
                            if entry.directory {
                                color.accent
                            } else {
                                color.secondary
                            },
                        );
                    }
                    let name_rect = Rect::new(
                        rect.left + px(38.0),
                        rect.top,
                        widths[0] - px(48.0),
                        rect.height(),
                    );
                    f.text_in(name_rect, name, TextRole::Body, label_color, Align::Start);
                    let mut x = rect.left + widths[0];
                    f.text_in(
                        Rect::new(x + px(10.0), rect.top, widths[1] - px(20.0), rect.height()),
                        &shell::modified_label(entry.modified),
                        TextRole::Callout,
                        color.secondary,
                        Align::Start,
                    );
                    x += widths[1];
                    let kind = decoration
                        .filter(|d| !d.kind.is_empty())
                        .map_or(entry.kind.as_str(), |d| d.kind.as_str());
                    f.text_in(
                        Rect::new(x + px(10.0), rect.top, widths[2] - px(20.0), rect.height()),
                        kind,
                        TextRole::Callout,
                        color.secondary,
                        Align::Start,
                    );
                    x += widths[2];
                    let size = model::Size::resolve(
                        entry.size,
                        app.sizes.get(&entry.path).copied(),
                        app.indexed && !app.query_text.is_empty(),
                    );
                    let size_rect =
                        Rect::new(x + px(10.0), rect.top, widths[3] - px(24.0), rect.height());
                    if entry.directory
                        && let Some(bytes) = size.and_then(model::Size::exact)
                    {
                        let bar = ((widths[3] - px(24.0))
                            * (bytes as f64 / max_exact as f64).min(1.0) as f32)
                            .max(px(2.0));
                        f.fill(
                            Rect::new(x + px(10.0), rect.bottom - px(5.0), bar, px(2.0)),
                            px(1.0),
                            color.accent.with_alpha(0.28),
                        );
                    }
                    if size == Some(model::Size::Excluded) && app.interaction.hover == Some(id) {
                        size_tooltip = Some(size_rect.intersect(content));
                    }
                    f.text_in(
                        size_rect,
                        &size.map(model::Size::label).unwrap_or_default(),
                        TextRole::Callout,
                        if size == Some(model::Size::Excluded) {
                            color.tertiary
                        } else {
                            color.secondary
                        },
                        Align::End,
                    );
                } else {
                    let inner = rect.inset(Insets::xy(px(7.0), px(8.0)));
                    let (slot, label) = inner.take_top(px(72.0), px(6.0));
                    if let Some(image) = image {
                        f.push(Op::Image {
                            rect: fit_image(slot, image.width, image.height),
                            image: image.clone(),
                            opacity: if entry.hidden { 0.6 } else { 1.0 },
                            source: None,
                        });
                    } else {
                        f.icon(
                            slot,
                            icon,
                            48.0,
                            if entry.directory {
                                color.accent
                            } else {
                                color.secondary
                            },
                        );
                    }
                    caption(f, label, name, label_color);
                }
                f.hit(id, rect, Role::ListBoxOption, name, true, Some(selected));
            }
        }
        count as f32 * row_height
    });
    if let Some(Drag::Rubber { start, now, .. }) = &app.drag {
        let rubber = Rect {
            left: start.x.min(now.x),
            right: start.x.max(now.x),
            top: start.y.min(now.y),
            bottom: start.y.max(now.y),
        }
        .intersect(content);
        f.fill(rubber, 0.0, color.accent_wash);
    }

    let status_inner = status.inset(Insets::xy(px(18.0), 0.0));
    let n = app.shown.len();
    let suffix = if n == 1 { "" } else { "s" };
    let count = if !app.query_text.is_empty() {
        format!(
            "{n} result{suffix} · {}",
            if app.indexed {
                "Indexed files"
            } else {
                "This folder"
            }
        )
    } else if app.loading {
        format!("{n} item{suffix} · Loading…")
    } else {
        format!("{n} item{suffix}")
    };
    let selected = if app.selection.items.is_empty() {
        String::new()
    } else {
        let total = model::Size::total(
            app.selection
                .items
                .iter()
                .filter_map(|i| app.shown.get(*i))
                .map(|e| {
                    model::Size::resolve(
                        e.size,
                        app.sizes.get(&e.path).copied(),
                        app.indexed && !app.query_text.is_empty(),
                    )
                }),
        );
        format!(
            "  ·  {} selected · {}",
            app.selection.items.len(),
            total.label()
        )
    };
    f.text_in(
        status_inner,
        &format!("{count}{selected}"),
        TextRole::Footnote,
        color.secondary,
        Align::Start,
    );
    if let Some(error) = app.error.as_ref().filter(|_| !app.shown.is_empty()) {
        f.text_in(
            status_inner,
            error,
            TextRole::Footnote,
            color.destructive,
            Align::End,
        );
    } else if !app.status.is_empty() {
        f.text_in(
            status_inner,
            &app.status,
            TextRole::Footnote,
            color.secondary,
            Align::End,
        );
    }

    let mut preview_body = Rect::default();
    if app.preferences.preview {
        preview_body = preview_panel(&mut f, app, preview, now, false);
    }
    if app.quick_look {
        f.fill(bounds, 0.0, color.shadow.with_alpha(0.46));
        let panel = bounds.inset(Insets::xy(px(64.0), px(40.0)));
        f.fill(panel, px(14.0), color.elevated.with_alpha(1.0));
        f.list.hits.clear();
        preview_body = preview_panel(&mut f, app, panel, now, true);
    } else if let Some(rect) = size_tooltip {
        f.tooltip(
            rect,
            "Not indexed (excluded)",
            bounds.inset(Insets::all(px(8.0))),
        );
    } else if let Some(hit) = app
        .interaction
        .hover
        .and_then(|id| f.list.hits.iter().find(|h| h.id == id && id < HEADER))
        .cloned()
        && !hit.label.is_empty()
    {
        f.tooltip(hit.rect, &hit.label, bounds.inset(Insets::all(px(8.0))));
    }
    let mut edit = Rect::default();
    if matches!(app.field, Field::Rename(_) | Field::NewFolder) {
        f.fill(bounds, 0.0, color.shadow.with_alpha(0.30));
        let panel = bounds.place(
            px(440.0),
            px(if app.error.is_some() { 214.0 } else { 182.0 }),
            Align::Center,
            Align::Center,
        );
        f.fill(panel, px(14.0), color.elevated);
        let inner = panel.inset(Insets::all(px(22.0)));
        let (heading, inner) = inner.take_top(px(32.0), px(10.0));
        f.text_in(
            heading,
            if app.field == Field::NewFolder {
                "New folder"
            } else {
                "Rename"
            },
            TextRole::Title3,
            color.label,
            Align::Start,
        );
        let (well, mut buttons) = inner.take_top(px(38.0), px(16.0));
        edit = field(&mut f, well, &app.editor, "Name", true, None);
        f.hit(EDIT_FIELD, well, Role::TextInput, "Name", true, None);
        if let Some(error) = &app.error {
            let (notice, rest) = buttons.take_top(px(24.0), px(8.0));
            f.text_in(
                notice,
                error,
                TextRole::Footnote,
                color.destructive,
                Align::Start,
            );
            buttons = rest;
        }
        let (save, remaining) = buttons.take_right(px(96.0), px(8.0));
        let cancel = remaining.take_right(px(86.0), 0.0).0;
        f.button(
            SUBMIT,
            save,
            if app.field == Field::NewFolder {
                "Create"
            } else {
                "Save"
            },
            None,
            ButtonKind::Filled,
            true,
        );
        f.button(CANCEL, cancel, "Cancel", None, ButtonKind::Plain, true);
        // Modal hits exclude the obscured file list.
        f.list
            .hits
            .retain(|h| h.id == SUBMIT || h.id == CANCEL || h.id == EDIT_FIELD);
    }
    app.geometry = Geometry {
        tabs,
        preview: preview_body,
        viewport: content,
        address: address_inner,
        search: search_inner,
        edit,
        columns: boundaries,
        rows,
        crumbs,
        row: row_height,
        grid_columns: columns,
    };
    f.list.focus = match app.field {
        Field::Address => Some(ADDRESS),
        Field::Search => Some(SEARCH),
        Field::Rename(_) | Field::NewFolder => Some(EDIT_FIELD),
        Field::None => app.selection.focus.map(|index| ITEM + index as u32),
    }
    .filter(|id| f.list.hits.iter().any(|hit| hit.id == *id));
    let mut list = f.list;
    // All content, including caption hover and opaque panels, shares the glass contour.
    list.ops = vec![Op::RoundedClipped {
        rect: bounds,
        radius,
        ops: list.ops.into(),
    }];
    if glass {
        app.layered.present(&mut app.surface, ui, list)?;
    } else {
        app.surface
            .present(ui, app.surface.origin(), (width, height), list)?;
    }
    app.record_window_geometry((width, height), radius, s);
    app.painted();
    app.place_preview_handler();
    app.request_images();
    Ok(())
}

fn preview_panel(f: &mut Frame<'_>, app: &App, area: Rect, now: Instant, large: bool) -> Rect {
    let s = app.surface.scale();
    let px = |v: f32| (v * s).round();
    let color = f.theme.color;
    let area = area.inset(Insets::all(px(16.0)));
    let (heading, rest) = area.take_top(px(36.0), px(12.0));
    let title = app
        .selection
        .focus
        .and_then(|i| app.shown.get(i))
        .map_or("Preview", |e| e.name.as_str());
    let (close, label) = heading.take_right(px(if large { 108.0 } else { 32.0 }), px(8.0));
    f.text_in(label, title, TextRole::Headline, color.label, Align::Start);
    if large {
        let (previous, tail) = close.take_left(px(32.0), px(4.0));
        let (next, close) = tail.take_left(px(32.0), px(4.0));
        f.quiet_icon_button(
            LOOK_PREVIOUS,
            previous,
            Icon::ChevronLeft,
            "Previous file",
            true,
            false,
        );
        f.quiet_icon_button(
            LOOK_NEXT,
            next,
            Icon::ChevronRight,
            "Next file",
            true,
            false,
        );
        f.quiet_icon_button(
            LOOK_CLOSE,
            close,
            Icon::Close,
            "Close quick look (Space/Esc)",
            true,
            false,
        );
    } else {
        f.quiet_icon_button(
            PREVIEW_CLOSE,
            close,
            Icon::Close,
            "Close preview pane (Alt+P)",
            true,
            false,
        );
    }
    let (footer, body) = rest.take_bottom(px(26.0), px(10.0));
    match &app.preview_content {
        Some(crate::preview::Content::Image(image)) => {
            let scale = (body.width() / image.width as f32)
                .min(body.height() / image.height as f32)
                .min(1.0);
            let rect = body.place(
                (image.width as f32 * scale).round(),
                (image.height as f32 * scale).round(),
                Align::Center,
                Align::Center,
            );
            f.push(Op::Image {
                rect,
                image: image.clone(),
                opacity: 1.0,
                source: None,
            });
        }
        Some(crate::preview::Content::Text { lines, truncated }) => {
            let line = px(20.0);
            let style = TextStyle::new("Cascadia Mono", px(12.0));
            let character = f.text.measure("M", &style).0.max(1.0);
            let columns = (body.width() / character).floor().max(1.0) as usize;
            let mut cache = app.preview_wrapped.borrow_mut();
            if cache.0 != columns || (cache.1.is_empty() && !lines.is_empty()) {
                cache.1 = crate::preview::wrapped(lines, columns);
                cache.0 = columns;
            }
            let wrapped = &cache.1;
            app.preview_scroll
                .set_extent(wrapped.len() as f32 * line, body.height());
            let offset = app.preview_scroll.offset(now);
            f.scroll(body, &app.preview_scroll, now, |f, origin| {
                for i in model::visible_range(wrapped.len(), offset, body.height(), line) {
                    f.push(Op::Text {
                        rect: Rect::new(origin.x, origin.y + i as f32 * line, body.width(), line),
                        text: wrapped[i].clone().into(),
                        style: style.clone(),
                        color: color.label,
                    });
                }
                wrapped.len() as f32 * line
            });
            drop(cache);
            f.text_in(
                footer,
                if *truncated {
                    "First 64 KB · scroll to read"
                } else {
                    "Text preview · scroll to read"
                },
                TextRole::Footnote,
                color.tertiary,
                Align::Start,
            );
        }
        Some(crate::preview::Content::Other) => {
            f.empty(
                body,
                Some(Icon::File),
                "No preview available",
                Some("Open this file with its default app."),
            );
        }
        Some(crate::preview::Content::Error(error)) => {
            f.empty(
                body,
                Some(Icon::Warning),
                "Couldn’t preview this file",
                Some(error),
            );
        }
        None => {
            f.empty(
                body,
                Some(Icon::Photo),
                if app.preview_path.is_empty() {
                    "Select a file to preview"
                } else {
                    "Loading preview…"
                },
                None,
            );
        }
    }
    body
}

fn breadcrumbs(location: &shell::Location) -> Vec<(String, String)> {
    if !location.filesystem {
        return vec![(location.name.clone(), location.path.clone())];
    }
    let path = std::path::Path::new(&location.path);
    let mut current = std::path::PathBuf::new();
    let mut result: Vec<(String, String)> = Vec::new();
    for component in path.components() {
        current.push(component);
        if matches!(component, std::path::Component::RootDir) {
            if let Some(last) = result.last_mut() {
                last.1 = current.to_string_lossy().into_owned();
            }
            continue;
        }
        result.push((
            component.as_os_str().to_string_lossy().into_owned(),
            current.to_string_lossy().into_owned(),
        ));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resized_detail_columns_stay_inside_the_viewport_without_losing_icon_space() {
        let widths = fit_columns([75.0, 700.0, 700.0, 400.0], 927.0, 1.25);
        assert_eq!(widths[0], 75.0);
        assert_eq!(widths.iter().sum::<f32>(), 927.0);
        assert!(widths.iter().all(|w| w.fract() == 0.0));
    }

    #[test]
    fn shell_images_keep_aspect_and_snap_to_the_center_of_the_slot() {
        for size in [20.0, 25.0, 32.0, 72.0, 90.0, 108.0] {
            let slot = Rect::new(17.0, 31.0, size + 35.0, size);
            for (width, height) in [(80, 40), (32, 32), (10, 30)] {
                let image = fit_image(slot, width, height);
                assert_eq!(image.width().max(image.height()), size);
                assert!((image.center().x - slot.center().x).abs() <= 0.5);
                assert!((image.center().y - slot.center().y).abs() <= 0.5);
                let expected = size * width.min(height) as f32 / width.max(height) as f32;
                assert!((image.width().min(image.height()) - expected).abs() <= 0.5);
            }
        }
    }

    #[test]
    fn grid_wrap_centers_each_caption_line_independently_at_fractional_dpi() {
        let mut ui = Ui::new().unwrap();
        let theme = Theme::new(Style::Liquid, Scheme::Dark, glaze_ui::theme::SYSTEM_BLUE);
        let interaction = Interaction::default();
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let mut f = Frame::new(&mut ui.text, &theme, scale, &interaction);
            let font = f.font(TextRole::Callout);
            let line = f.line(TextRole::Callout);
            let width = f.text.measure("University ", &font).0.ceil() + 1.0;
            let area = Rect::new(14.0, 10.0, width, line * 2.0);
            caption(&mut f, area, "University labs", theme.color.label);
            let lines = f
                .list
                .ops
                .iter()
                .filter_map(|op| match op {
                    Op::Text { rect, .. } => Some(*rect),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(lines.len(), 2);
            for (index, rect) in lines.iter().enumerate() {
                assert!((rect.center().x - area.center().x).abs() <= 0.51);
                let y = area.top + line * (index as f32 + 0.5);
                assert!((rect.center().y - y).abs() <= 0.51);
            }
        }
    }
}
