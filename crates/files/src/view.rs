//! Kit-only browser layout. The row range is computed before building paint operations: a
//! 100,000-entry folder produces the same amount of drawing work as a small folder.
use crate::{
    app::*,
    model::{self, View},
    rows::{Grouping, Rows},
    shell, tabs, trash,
};
use anyhow::Result;
use glaze_ui::{
    icons::{Icon, IconPath},
    *,
};
use std::time::Instant;

const PREVIEW_ICON: Icon = Icon::Path(&IconPath {
    name: "files-preview",
    d: "M4 4H20Q22 4 22 6V18Q22 20 20 20H4Q2 20 2 18V6Q2 4 4 4ZM14 4V20M6 9H10M6 13H9",
});
const NEW_FOLDER: Icon = Icon::Path(&IconPath {
    name: "files-new-folder",
    d: "M12 10V16M9 13H15M20 20A2 2 0 0 0 22 18V8A2 2 0 0 0 20 6H12.1A2 2 0 0 1 10.4 5.1L9.6 3.9A2 2 0 0 0 7.9 3H4A2 2 0 0 0 2 5V18A2 2 0 0 0 4 20Z",
});
const LIST: Icon = Icon::Path(&IconPath {
    name: "files-details",
    d: "M8 6H21M8 12H21M8 18H21M3 6H3.01M3 12H3.01M3 18H3.01",
});
const COLUMNS_ICON: Icon = Icon::Path(&IconPath {
    name: "files-columns",
    d: "M5 3H19A2 2 0 0 1 21 5V19A2 2 0 0 1 19 21H5A2 2 0 0 1 3 19V5A2 2 0 0 1 5 3ZM9 3V21M15 3V21",
});
const SCISSORS: Icon = Icon::Path(&IconPath {
    name: "files-cut",
    d: "M9 6A3 3 0 1 1 3 6A3 3 0 1 1 9 6ZM9 18A3 3 0 1 1 3 18A3 3 0 1 1 9 18ZM8 8L21 21M8 16L21 3",
});

/// Keep these symbols local to the display list. Opening a tab never waits for
/// an image worker or swaps a placeholder for a shell thumbnail.
pub(crate) fn location_icon(f: &mut Frame<'_>, rect: Rect, icon: Icon, size: f32) {
    let ink = match icon {
        _ if f.theme.style == Style::Mono => f.theme.color.label,
        Icon::Pin | Icon::Home => f.theme.color.accent,
        tabs::DRIVE => f.theme.color.secondary,
        _ => {
            let (dark, light) = match icon {
                Icon::Folder => ([255, 200, 87], [182, 108, 0]),
                Icon::Download => ([86, 217, 166], [0, 128, 92]),
                Icon::Music | Icon::Video => ([245, 153, 186], [179, 46, 103]),
                Icon::Photo => ([197, 160, 255], [120, 64, 193]),
                _ => ([114, 188, 255], [22, 107, 195]),
            };
            Rgba::rgb8(if f.theme.dark() { dark } else { light }, 1.0)
        }
    };
    f.icon(rect, icon, size, ink);
}

pub fn column_widths(app: &App, width: f32) -> [f32; 4] {
    let s = app.surface.scale();
    let widths = if app.preferences.widths.len() == 4
        && app
            .preferences
            .widths
            .iter()
            .all(|w| (59.0..=16384.0).contains(w))
    {
        std::array::from_fn(|i| app.preferences.widths[i] * s)
    } else if width < 700.0 * s {
        let size = (width * 0.16).max(76.0 * s);
        [width * 0.56 - size, width * 0.24, width * 0.20, size]
    } else {
        [width - 470.0 * s, 190.0 * s, 170.0 * s, 110.0 * s]
    };
    fit_columns(widths, width, s)
}

/// Transfer space across one separator. Fitting all four widths again mid-drag
/// makes the handle trail the cursor when the preview pane is open.
pub fn resize_columns(mut widths: [f32; 4], i: usize, delta: f32) -> [f32; 4] {
    let lo = 60.0 - widths[i];
    let hi = widths[i + 1] - 60.0;
    if lo <= hi {
        let change = delta.clamp(lo, hi);
        widths[i] += change;
        widths[i + 1] -= change;
    }
    widths
}

/// Shrink only the slack above each column's minimum. Saved widths can exceed
/// the client after opening Preview, but the name icon and padding still need space.
fn fit_columns(widths: [f32; 4], width: f32, scale: f32) -> [f32; 4] {
    let min = (60.0 * scale).min(width / 4.0);
    let widths = widths.map(|w| w.max(min));
    let extra = (widths.iter().sum::<f32>() - 4.0 * min).max(1.0);
    let ratio = ((width - 4.0 * min) / extra).min(1.0);
    let mut edge = 0.0_f32;
    widths.map(|w| {
        let start = edge.round();
        edge += min + (w - min) * ratio;
        edge.round() - start
    })
}

pub(crate) fn fit_image(slot: Rect, width: u32, height: u32) -> Rect {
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
    let empty = value.text().unwrap_or_default().is_empty();
    let mut inner = f.field_frame(well, placeholder, empty, active, icon);
    if icon == Some(Icon::Search) && !empty {
        let (clear, text) = inner.take_right(f.px(26.0), f.px(4.0));
        inner = text;
        f.quiet_icon_button(
            CLEAR_SEARCH,
            Rect::new(clear.left, well.top, clear.width(), well.height()),
            Icon::Close,
            "Clear search (Esc)",
            true,
            false,
        );
    }
    text_line(f, inner, value)
}

/// The line of a text field, in the middle of the height it is given.
fn text_line(f: &mut Frame<'_>, inner: Rect, value: &TextField) -> Rect {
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
    inner
}

/// A file whose name is being changed, and the field for it.
pub struct Renaming<'a> {
    pub path: &'a str,
    pub field: &'a TextField,
}

impl<'a> Renaming<'a> {
    fn of(field: &'a Field, editor: &'a TextField) -> Option<Self> {
        if let Field::Rename(path) = field { Some(Self { path, field: editor }) } else { None }
    }
}

/// The field over a name in the list: as wide as what is typed, within the room around it.
pub fn rename_field(f: &mut Frame<'_>, field: &TextField, name: Rect, centered: bool, room: Rect) -> Rect {
    let text = field.text().unwrap_or_default();
    let typed = f.text.measure(&text, &f.font(TextRole::Body)).0.ceil() + f.px(28.0);
    let width = typed.max(f.px(120.0)).min(room.width());
    // The outline goes around it, inside the item.
    let edge = f.px(1.5);
    let height = (f.line(TextRole::Body) + f.px(6.0)).min(room.height() - 2.0 * edge).round();
    let left = if centered { name.center().x - width / 2.0 } else { name.left - f.px(10.0) };
    let left = left.min(room.right - width).max(room.left).round();
    let well = Rect::new(left, (name.center().y - height / 2.0).round(), width, height);
    let radius = f.px(5.0);
    f.fill(well, radius, f.theme.color.surface.with_alpha(1.0));
    f.push(Op::Stroke { rect: well.inflate(edge / 2.0), radius: radius + edge / 2.0, width: edge, color: f.theme.color.accent });
    text_line(f, well.inset(Insets::xy(f.px(10.0), 0.0)), field);
    f.hit(EDIT_FIELD, well, Role::TextInput, "Name", true, None);
    well
}

pub fn draw(app: &mut App, ui: &mut Ui) -> Result<()> {
    if app.picker.is_some() {
        app.picker_selection()?;
    }
    app.update_preview()?;
    let ((width, height), ready) = app.prepare_backdrop();
    if width == 0 || height == 0 {
        return Ok(());
    }
    let radius = glaze_ui::app_window::corner_radius(app.surface.hwnd());
    // Windows rounds an opaque window itself, and what's cut off one would show black.
    let round = if app.glass_active { radius } else { 0.0 };
    let list = compose(app, ui, width, height, round, ready);
    if let Some(p) = &app.picker {
        let mut fields = vec![
            (ADDRESS, Semantics::Text(app.tabs[0].path.clone().into())),
            (SEARCH, Semantics::Text(app.query_text.clone().into())),
        ];
        if p.save() {
            fields.push((picker::NAME, Semantics::Text(p.name.text()?.into())));
        }
        app.surface.set_accessibility_semantics(fields);
    }
    if app.glass_active {
        app.layered.present(&mut app.surface, ui, list)?;
    } else {
        app.surface
            .present(ui, app.surface.origin(), (width, height), list)?;
    }
    app.rest.drawn();
    app.record_window_geometry((width, height), radius, app.surface.scale());
    app.painted();
    app.place_preview_handler();
    app.request_images();
    Ok(())
}

pub(crate) fn compose(
    app: &mut App,
    ui: &mut Ui,
    width: u32,
    height: u32,
    radius: f32,
    ready: bool,
) -> DisplayList {
    compose_scaled(app, ui, (width, height), radius, ready, app.surface.scale())
}

pub(crate) fn compose_scaled(
    app: &mut App,
    ui: &mut Ui,
    (width, height): (u32, u32),
    radius: f32,
    ready: bool,
    s: f32,
) -> DisplayList {
    app.sync_columns();
    let bounds = Rect::new(0.0, 0.0, width as f32, height as f32);
    let now = Instant::now();
    let px = |value: f32| (value * s).round();
    let theme = &app.theme;
    let color = theme.color;
    let mut f = Frame::new(&mut ui.text, theme, s, &app.interaction);
    if let Some(surface) = f.surface_shaped(bounds, radius, ready) {
        f.fill(
            bounds,
            radius,
            glaze_app::glass::wash(theme.dark(), surface.material.tint),
        );
    }
    let (title, rest) = bounds.take_top(px(glaze_app::parts::TITLE), 0.0);
    let (navigation, rest) = rest.take_top(px(40.0), 0.0);
    let picking = app.picker.is_some();
    let (status, body) = rest.take_bottom(
        px(match &app.picker {
            Some(p) if p.save() => 104.,
            Some(_) => 60.,
            None => 28.,
        }),
        0.,
    );
    let choosing = app.picker.as_ref().is_some_and(|p| p.mode != picker::Mode::Save);
    let show_preview = app.preferences.preview && (!picking || width as f32 >= px(890.));
    let (sidebar, main) = body.take_left(
        px(if bounds.width() < px(950.) {
            164.
        } else {
            188.
        }),
        0.0,
    );
    let storage_area = main;
    let (preview, main) = if show_preview {
        main.take_right(
            px(360.0).min((main.width() * 0.34).max(px(258.0))).round(),
            0.0,
        )
    } else {
        (Rect::default(), main)
    };
    let inset = px(16.0);

    // Our title area keeps native drag, resize, Aero Snap and caption button semantics.
    f.icon(
        Rect::new(px(18.0), title.top, px(26.0), title.height()),
        Icon::Folder,
        21.0,
        color.accent,
    );
    f.text_in(
        Rect::new(
            px(52.0),
            title.top,
            if picking {
                title.width() - px(204.)
            } else {
                px(48.0)
            },
            title.height(),
        ),
        app.picker.as_ref().map_or("Files", |p| &p.title),
        TextRole::Headline,
        color.label,
        Align::Start,
    );
    let (buttons, title_space) = title.take_right(px(138.0), px(64.0));
    let tabs = if picking {
        Rect::default()
    } else {
        title_space.take_left(px(104.0), 0.0).1
    };
    let mut chrome = vec![(title, Chrome::Caption)];
    for (index, id, icon, label, kind) in [
        (0, MINIMIZE, Icon::Remove, "Minimize", Chrome::Minimize),
        (
            1,
            MAXIMIZE,
            glaze_app::icons::MAXIMIZE,
            "Maximize",
            Chrome::Maximize,
        ),
        (2, CLOSE, Icon::Close, "Close", Chrome::Close),
    ] {
        if picking && id == MINIMIZE {
            continue;
        }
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

    if !picking {
        let tab_area = tabs.inset(Insets::xy(0.0, px(5.0)));
        // A tab on its way leaves the row, and the others keep a place free where it would go.
        let carried = app.tab_drag.carried().map(|c| c.index);
        let gap = app
            .tab_drag
            .gap()
            .or(carried.filter(|_| app.tabs.len() == 1).map(|_| 0));
        let places = app.tabs.len() - usize::from(carried.is_some()) + usize::from(gap.is_some());
        let overflow = places as f32 * px(142.0) + px(38.0) > tab_area.width();
        let available = tab_area.width() - px(if overflow { 76.0 } else { 38.0 });
        let visible_tabs = places.min((available / px(142.0)).floor().max(1.0) as usize);
        let place_of = |index: usize| {
            let place = index - usize::from(carried.is_some_and(|c| index > c));
            place + usize::from(gap.is_some_and(|g| place >= g))
        };
        let shown_place = match gap {
            Some(gap) if carried.is_some() => gap,
            _ => place_of(app.active_tab),
        };
        let first_tab = if app.tab_drag.moving() {
            app.tab_drag.strip.first.min(places - visible_tabs)
        } else {
            shown_place
                .saturating_sub(visible_tabs - 1)
                .min(places - visible_tabs)
        };
        let tab_width = (available / visible_tabs as f32).min(px(212.0)).floor();
        let left_of = |place: usize| tab_area.left + tab_width * (place as f32 - first_tab as f32);
        let goal = (0..app.tabs.len()).map(|i| left_of(place_of(i))).collect();
        let moving = app.tab_drag.moving();
        let strip = &mut app.tab_drag.strip;
        strip.area = Rect::new(tab_area.left, tab_area.top, available, tab_area.height());
        strip.step = tab_width;
        strip.first = first_tab;
        let lefts = strip.slide(goal, moving, now);
        let tab_rect =
            |left: f32| Rect::new(left, tab_area.top, tab_width - px(4.0), tab_area.height());
        if let (Some(gap), Some(guest)) = (gap, app.tab_drag.guest.as_ref()) {
            // Another window's tab is held here: this is where it lands.
            let rect = tab_rect(left_of(gap));
            f.fill(rect, px(8.0), color.accent_wash);
            f.push(Op::Stroke {
                rect: rect.inflate(-px(1.0) / 2.0),
                radius: px(8.0),
                width: px(1.5),
                color: color.accent,
            });
            let (symbol, label) = rect
                .inset(Insets::xy(px(5.0), 0.0))
                .take_left(px(30.0), px(3.0));
            location_icon(&mut f, symbol, guest.tab.presentation(&app.sidebar).0, 18.0);
            f.text_in(
                label,
                &guest.name,
                TextRole::Headline,
                color.label,
                Align::Start,
            );
        } else if carried.is_some()
            && let Some(gap) = gap
        {
            f.fill(
                tab_rect(left_of(gap)),
                px(8.0),
                color.fill.with_alpha(color.fill.a * 0.5),
            );
        }
        let held = app
            .tab_drag
            .carried()
            .filter(|c| c.state != crate::tab_drag::Place::Away);
        // The carried tab last, over the others.
        let order = (0..app.tabs.len())
            .filter(|&i| Some(i) != carried)
            .filter(|&i| (first_tab..first_tab + visible_tabs).contains(&place_of(i)))
            .chain(held.map(|c| c.index));
        for index in order {
            let tab = &app.tabs[index];
            let float = held.filter(|c| c.index == index);
            let rect = tab_rect(match float {
                Some(carry) => carry
                    .left()
                    .clamp(tab_area.left, left_of(first_tab + visible_tabs - 1)),
                None => lefts[index],
            });
            let id = TAB + index as u32;
            let selected = index == app.active_tab;
            if float.is_some() {
                f.push(Op::Shadow {
                    rect,
                    radius: px(8.0),
                    spread: px(8.0),
                    drop: px(2.0),
                    color: color.shadow.with_alpha(color.shadow.a * 0.5),
                });
                f.fill(rect, px(8.0), color.elevated.with_alpha(1.0));
            }
            if selected {
                f.fill(rect, px(8.0), color.fill);
                let mark = rect
                    .take_bottom(px(3.0), 0.0)
                    .0
                    .inset(Insets::xy(px(14.0), 0.0));
                f.fill(mark, px(2.0), color.accent);
            } else if index > 0 && index != app.active_tab + 1 && !moving {
                f.separator_v(
                    rect.top + px(9.0),
                    rect.bottom - px(9.0),
                    rect.left - px(2.0),
                );
            }
            f.wash(id, rect, px(8.0), true);
            let (icon, name) = tab.presentation(&app.sidebar);
            let (close, label) = rect
                .inset(Insets::xy(px(5.0), 0.0))
                .take_right(px(26.0), px(4.0));
            let (symbol, label) = label.take_left(px(30.0), px(3.0));
            location_icon(&mut f, symbol, icon, 18.0);
            f.text_in(
                label,
                name,
                if selected {
                    TextRole::Headline
                } else {
                    TextRole::Body
                },
                if selected {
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
                name,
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
        f.quiet_icon_button(
            NEW_TAB,
            new,
            Icon::Add,
            "New tab (Ctrl+T)",
            app.tabs.len() < 32,
            false,
        );
        if overflow {
            f.quiet_icon_button(
                TAB_LIST,
                new.offset(px(38.0), 0.0),
                Icon::ChevronDown,
                "Show all tabs",
                true,
                false,
            );
        }
    }
    let nav = navigation.inset(Insets::xy(px(16.0), px(5.0)));
    let (moves, nav) = nav.take_left(px(156.0), px(12.0));
    for (index, id, icon, label, enabled) in [
        (
            0,
            BACK,
            Icon::ChevronLeft,
            "Back (Alt+Left)",
            app.history.can_back() || app.return_to_current().is_some(),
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
        (3, REFRESH, Icon::Refresh, "Refresh (F5)", !app.loading),
    ] {
        let rect = Rect::new(
            moves.left + px(40.0) * index as f32,
            moves.top,
            px(36.0),
            moves.height(),
        );
        f.quiet_icon_button(id, rect, icon, label, enabled, false);
    }
    let nav = if app.storage.active() { nav } else { tools(&mut f, app, nav, bounds.width(), show_preview) };
    let (search, address) = nav.take_right(px(260.0).min(nav.width() * 0.36), px(12.0));
    let notice = app.search_notice.as_ref();
    let busy = notice.is_some_and(crate::search::Notice::busy);
    let message = notice.map(crate::search::Notice::message);
    let placeholder = match &app.index_progress {
        Some(glaze_index::Progress::Reading { drive, .. }) => format!("Search while reading {drive}"),
        Some(glaze_index::Progress::Updating) => "Search while updating".into(),
        Some(_) => "Loading file search\u{2026}".into(),
        None => "Search files or text:\u{2026}".into(),
    };
    let search_inner = if app.storage.active() {
        Rect::default()
    } else {
        f.hit(
            SEARCH,
            search,
            Role::TextInput,
            message.as_deref().unwrap_or("Search all (Ctrl+E), this folder (Ctrl+Shift+F), or use text: to look inside files"),
            true,
            None,
        );
        field(
            &mut f,
            search,
            &app.search,
            if app.in_bin() {
                "Search the Recycle Bin"
            } else {
                &placeholder
            },
            app.field == Field::Search,
            Some(Icon::Search),
        )
    };
    if app.headless && !app.query_text.is_empty() && !app.storage.active() {
        f.text_in(search_inner, &app.query_text, TextRole::Body, color.label, Align::Start);
    }
    if busy && !app.storage.active() {
        f.fill(search.take_bottom(px(2.), 0.).0.inset(Insets::xy(px(6.), 0.)), px(1.), color.accent);
    }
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
        let (symbol, trail) = address_inner.take_left(px(26.0), px(4.0));
        let current = &app.tabs[app.active_tab];
        let (icon, _) = current.presentation(&app.sidebar);
        location_icon(&mut f, symbol, icon, 17.0);
        if let Some(location) = &app.location {
            // Measure from the leaf to preserve it even behind an unusually long parent.
            let mut visible = Vec::new();
            let mut room = trail.width();
            let font = f.font(TextRole::Body);
            for (name, path) in breadcrumbs(location).into_iter().rev() {
                let width = f.text.measure(&name, &font).0.ceil() + px(18.0);
                if !visible.is_empty() && width > room {
                    break;
                }
                visible.push((name, path, width.min(room)));
                room -= width + px(18.0);
            }
            let mut x = trail.left;
            for (name, path, w) in visible.into_iter().rev() {
                if !crumbs.is_empty() {
                    f.icon(
                        Rect::new(x, trail.top, px(18.0), trail.height()),
                        Icon::ChevronRight,
                        12.0,
                        color.tertiary,
                    );
                    x += px(18.0);
                }
                let rect =
                    Rect::new(x, trail.top, w, trail.height()).inset(Insets::xy(0.0, px(4.0)));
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
            }
        } else {
            f.text_in(
                trail,
                &current.path,
                TextRole::Body,
                color.secondary,
                Align::Start,
            );
        }
    }

    f.separator(body.left, body.right, body.top);
    f.separator(status.left, status.right, status.top);
    f.fill(sidebar, 0.0, color.well.with_alpha(color.well.a * 0.65));
    f.separator_v(sidebar.top, sidebar.bottom, sidebar.right);
    let (side_title, side_list) = sidebar
        .inset(Insets::xy(px(10.0), px(10.0)))
        .take_top(px(32.0), px(4.0));
    f.text_in(
        side_title.inset(Insets::xy(px(12.0), 0.0)),
        "Places",
        TextRole::Subheadline,
        color.secondary,
        Align::Start,
    );
    let side_h = if app.preferences.density == model::Density::Compact {
        px(28.0)
    } else {
        px(glaze_app::parts::ROW)
    };
    let side_h = side_h.max(f.line(TextRole::Headline) + px(4.0));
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
            let current = &app.tabs[app.active_tab].path;
            let selected = current.eq_ignore_ascii_case(path)
                || (*icon == crate::storage::SYMBOL && app.storage.active())
                || (*icon == tabs::COMPUTER && shell::is_this_pc(current))
                || (trash::is(path) && trash::is(current));
            let id = SIDEBAR + index as u32;
            if selected {
                f.fill(rect, px(6.0), color.accent_wash);
                f.fill(
                    rect.place(px(3.0), px(18.0), Align::Start, Align::Center),
                    px(2.0),
                    color.accent,
                );
            }
            f.wash(id, rect, px(6.0), true);
            let inner = rect.inset(Insets::xy(px(10.0), 0.0));
            let inner = if *icon == tabs::DRIVE {
                inner.take_left(px(13.0), 0.0).1
            } else {
                inner
            };
            let (symbol, label) = inner.take_left(px(24.0), px(9.0));
            location_icon(f, symbol, *icon, 17.0);
            f.text_in(
                label,
                name,
                if selected {
                    TextRole::Headline
                } else {
                    TextRole::Body
                },
                color.label,
                Align::Start,
            );
            f.hit(id, rect, Role::ListBoxOption, name, true, Some(selected));
        }
        app.sidebar.len() as f32 * side_h
    });

    if app.storage.active() {
        crate::storage::draw(
            &mut f,
            &mut app.storage,
            &app.scroll,
            storage_area,
            search,
            status,
            bounds,
            app.error.as_deref(),
        );
        let mut edit = Rect::default();
        if let Some(pal) = &mut app.palette {
            crate::palette::draw(&mut f, pal, &app.editor, bounds);
            edit = pal.input_rect;
        }
        app.geometry = Geometry {
            viewport: storage_area,
            address: address_inner,
            edit,
            crumbs,
            ..Default::default()
        };
        let mut list = f.list;
        list.ops = vec![Op::RoundedClipped {
            rect: bounds,
            radius,
            ops: list.ops.into(),
        }];
        return list;
    }

    let this_pc = app.drive_tiles();
    let main = if let Some(text) = &message {
        let (banner, rest) = main.take_top(px(30.), 0.);
        f.text_in(banner.inset(Insets::xy(inset, 0.)), text, TextRole::Footnote, color.label, Align::Start);
        rest
    } else {
        main
    };
    if busy || app.loading {
        let line = main.take_top(px(2.), 0.).0;
        f.fill(line, 0., color.accent_wash);
        let width = match notice {
            Some(crate::search::Notice::Index(glaze_index::Progress::Loading { checked, total })) if *total > 0 =>
                line.width() * (*checked as f32 / *total as f32).min(1.),
            Some(crate::search::Notice::Index(glaze_index::Progress::Reading { files, total: Some(total), .. })) =>
                line.width() * (*files as f32 / (*total).max(1) as f32).min(1.),
            _ => line.width() * 0.25,
        };
        f.fill(line.take_left(width, 0.).0, 0., color.accent);
    }
    let indexed = app.indexed && !app.query_text.is_empty();
    let bin = app.in_bin();
    // Not before there are rows: a folder that is still being read keeps it for later.
    let bring_focus = app.bring_focus && !app.shown.is_empty();
    app.bring_focus &= !bring_focus;
    let rubber = if let Some(Drag::Rubber { start, now, .. }) = &app.drag {
        // It starts at a place in the list, which may have scrolled since.
        let start = app.from_list(*start);
        Some(Rect {
            left: start.x.min(now.x),
            right: start.x.max(now.x),
            top: start.y.min(now.y),
            bottom: start.y.max(now.y),
        })
    } else {
        None
    };

    let (active_out, mut size_tooltip) =
        if app.split.is_none() && app.columns_open() {
            let current_path = app
                .location
                .as_ref()
                .map(|l| l.path.as_str())
                .unwrap_or(&app.tabs[app.active_tab].path);
            let col_out = crate::columns::draw(
                &mut f,
                &mut app.columns,
                crate::columns::ColumnDrawInput {
                    current_path,
                    filesystem: app.location.as_ref().is_some_and(|l| l.filesystem),
                    shown: &app.shown,
                    selection: &app.selection,
                    scroll: &mut app.scroll,
                    bring_focus,
                    sizes: &app.sizes,
                    sidebar: &app.sidebar,
                    preview_content: app.preview_content.as_ref(),
                    indexed,
                    loading: app.loading,
                    focus_visible: app.interaction.focus_visible,
                    renaming: Renaming::of(&app.field, &app.editor),
                },
                main,
                now,
            );
            (
                PaneOutput {
                    viewport: col_out.viewport,
                    columns: Vec::new(),
                    rows: col_out.rows,
                    list: Rows::new(app.shown.len(), 1, col_out.row_height, 0.0, Vec::new()),
                    size_tooltip: None,
                    edit: col_out.edit,
                    name: col_out.name,
                },
                None,
            )
        } else if app.split.is_some() {
            let half = ((main.width() - px(1.0)) / 2.0).floor();
            let left_r = Rect::new(main.left, main.top, half, main.height());
            let right_r = Rect::new(
                left_r.right + px(1.0),
                main.top,
                main.width() - half - px(1.0),
                main.height(),
            );
            f.separator_v(main.top, main.bottom, left_r.right);
            let active_is_right = app.split.as_ref().unwrap().active_side == 1;
            let (active_r, other_r) = if active_is_right {
                (right_r, left_r)
            } else {
                (left_r, right_r)
            };
            let active_title = app
                .location
                .as_ref()
                .map(|l| l.name.as_str())
                .unwrap_or(&app.tabs[app.active_tab].path)
                .to_owned();
            let active_path = app.tabs[app.active_tab].path.clone();
            let active_body = pane_header(
                &mut f,
                active_r,
                &active_title,
                &active_path,
                app.shown.len(),
                &app.sidebar,
                true,
            );
            let other_title = app.split.as_ref().unwrap().other.title().to_owned();
            let other_path = app.split.as_ref().unwrap().other.path.clone();
            let other_count = app.split.as_ref().unwrap().other.shown.len();
            let other_body = pane_header(
                &mut f,
                other_r,
                &other_title,
                &other_path,
                other_count,
                &app.sidebar,
                false,
            );

            let active_out = draw_pane(
                &mut f,
                PaneInput {
                    rect: active_body,
                    this_pc,
                    view: app.preferences.view,
                    icon_dip: app.preferences.icon_size.clamp(32, 256) as f32,
                    density: app.preferences.density,
                    sort: app.sort,
                    shown: &app.shown,
                    sizes: &app.sizes,
                    selection: &app.selection,
                    scroll: &mut app.scroll,
                    carrying: app.carrying,
                    bring_focus,
                    indexed,
                    bin,
                    choosing,
                    searching: busy,
                    query_text: &app.query_text,
                    loading: app.loading,
                    error: app.error.as_deref(),
                    previous: &app.geometry.list,
                    prev_viewport: app.geometry.viewport,
                    pref_widths: &app.preferences.widths,
                    sidebar: &app.sidebar,
                    decorations: &app.decorations,
                    drive_spaces: &app.drive_spaces,
                    hover: app.interaction.hover,
                    focus_visible: app.interaction.focus_visible,
                    item_base: ITEM,
                    header_base: HEADER,
                    rubber,
                    renaming: Renaming::of(&app.field, &app.editor),
                    now,
                },
            );
            let other_out = {
                let split = app.split.as_mut().unwrap();
                let other = &mut split.other;
                let other_this_pc = other.drive_tiles();
                let other_indexed = other.indexed && !other.query_text.is_empty();
                draw_pane(
                    &mut f,
                    PaneInput {
                        rect: other_body,
                        this_pc: other_this_pc,
                        view: other.view,
                        icon_dip: app.preferences.icon_size.clamp(32, 256) as f32,
                        density: app.preferences.density,
                        sort: other.sort,
                        shown: &other.shown,
                        sizes: &other.sizes,
                        selection: &other.selection,
                        scroll: &mut other.scroll,
                        carrying: false,
                        bring_focus: false,
                        indexed: other_indexed,
                        bin: trash::is(&other.path),
                        choosing,
                        searching: false,
                        query_text: &other.query_text,
                        loading: other.loading,
                        error: other.error.as_deref(),
                        previous: &other.list,
                        prev_viewport: other.viewport,
                        pref_widths: &app.preferences.widths,
                        sidebar: &app.sidebar,
                        decorations: &app.decorations,
                        drive_spaces: &app.drive_spaces,
                        hover: app.interaction.hover,
                        focus_visible: false,
                        item_base: crate::pane::OTHER_ITEM,
                        header_base: crate::pane::OTHER_HEADER,
                        rubber: None,
                        renaming: None,
                        now,
                    },
                )
            };
            if let Some(split) = &mut app.split {
                split.other.rect = other_r;
                split.other.viewport = other_out.viewport;
                split.other.rows = other_out.rows;
                split.other.list = other_out.list;
            }
            let tip = active_out.size_tooltip.or(other_out.size_tooltip);
            (active_out, tip)
        } else {
            let out = draw_pane(
                &mut f,
                PaneInput {
                    rect: main,
                    this_pc,
                    view: app.preferences.view,
                    icon_dip: app.preferences.icon_size.clamp(32, 256) as f32,
                    density: app.preferences.density,
                    sort: app.sort,
                    shown: &app.shown,
                    sizes: &app.sizes,
                    selection: &app.selection,
                    scroll: &mut app.scroll,
                    carrying: app.carrying,
                    bring_focus,
                    indexed,
                    bin,
                    choosing,
                    searching: busy,
                    query_text: &app.query_text,
                    loading: app.loading,
                    error: app.error.as_deref(),
                    previous: &app.geometry.list,
                    prev_viewport: app.geometry.viewport,
                    pref_widths: &app.preferences.widths,
                    sidebar: &app.sidebar,
                    decorations: &app.decorations,
                    drive_spaces: &app.drive_spaces,
                    hover: app.interaction.hover,
                    focus_visible: app.interaction.focus_visible,
                    item_base: ITEM,
                    header_base: HEADER,
                    rubber,
                    renaming: Renaming::of(&app.field, &app.editor),
                    now,
                },
            );
            let tip = out.size_tooltip;
            (out, tip)
        };
    let content = active_out.viewport;
    let boundaries = active_out.columns;
    let rows = active_out.rows;
    let list = active_out.list;
    let _ = &mut size_tooltip;

    if let Some(p) = &app.picker {
        picker_footer(&mut f, app, p, status);
    } else {
        let status_inner = selection_tools(&mut f, app, status.inset(Insets { right: px(8.0), left: px(18.0), ..Insets::default() }));
        let n = app.shown.len();
        let suffix = if n == 1 { "" } else { "s" };
        let shown = glaze_app::parts::count(n);
        let count = if !app.query_text.is_empty() {
            format!(
                "{shown} result{suffix} · {}",
                if app.query_text.starts_with("text:") { "File contents" } else if app.indexed {
                    "Indexed files"
                } else if app.in_bin() {
                    "Recycle Bin"
                } else {
                    "This folder"
                }
            )
        } else if app.loading {
            format!("{shown} item{suffix} · Loading…")
        } else {
            format!("{shown} item{suffix}")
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
                glaze_app::parts::count(app.selection.items.len()),
                total.label()
            )
        };
        let message = app.error.as_ref().filter(|_| !app.shown.is_empty());
        let text = message.map_or(app.status.as_str(), String::as_str);
        let (notice, counts) = if text.is_empty() {
            (Rect::default(), status_inner)
        } else {
            let width = f.text.measure(text, &f.font(TextRole::Footnote)).0.ceil();
            status_inner.take_right(width.min(status_inner.width() * 0.55), px(16.0))
        };
        f.text_in(
            counts,
            &format!("{count}{selected}"),
            TextRole::Footnote,
            color.secondary,
            Align::Start,
        );
        if !text.is_empty() {
            f.text_in(
                notice,
                text,
                TextRole::Footnote,
                if message.is_some() {
                    color.destructive
                } else {
                    color.secondary
                },
                Align::End,
            );
        }
    }
    let mut preview_body = Rect::default();
    if show_preview && !app.quick_look {
        preview_body = preview_panel(&mut f, app, preview, now, false);
    }
    if !app.transfers.is_empty()
        && !app.quick_look
        && app.palette.is_none()
        && app.batch_rename.is_none()
    {
        crate::progress::draw_cards(&mut f, &app.transfers, main, &mut app.transfer_actions);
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
        .and_then(|id| f.list.hits.iter().find(|h| h.id == id))
        .cloned()
        && !hit.label.is_empty()
    {
        let known;
        let tip = match hit.id {
            id if (crate::progress::HIT_BASE..crate::storage::DRIVE).contains(&id) => {
                Some(hit.label.as_ref())
            }
            id if (crate::storage::DRIVE..ITEM).contains(&id) => Some(hit.label.as_ref()),
            DETAILS => Some("Details (Ctrl+Shift+6)"),
            ICONS => Some("Icons (Ctrl+Shift+2)"),
            COLUMNS => Some("Columns (Ctrl+Shift+3)"),
            id if id < HEADER || (TAB_CLOSE..TAB_CLOSE + 32).contains(&id) => {
                Some(hit.label.as_ref())
            }
            id if (TAB..TAB + 32).contains(&id) => app
                .tabs
                .get((id - TAB) as usize)
                .map(|tab| tab.path.as_str()),
            id if (indexed || app.in_bin()) && id >= ITEM => {
                known = app
                    .shown
                    .get((id - ITEM) as usize)
                    .map(model::Entry::known_path);
                known.as_deref()
            }
            _ => None,
        };
        if let Some(tip) = tip {
            let text = f
                .text
                .fit(tip, &f.font(TextRole::Footnote), bounds.width() - px(48.0));
            f.tooltip(hit.rect, &text, bounds.inset(Insets::all(px(8.0))));
        }
    }
    if let Some(hover) = &app.drag_hover {
        // The open folder takes the drop: only its edge lights up, so the files stay readable.
        if !hover.whole {
            f.fill(hover.rect, px(6.0), color.accent_wash);
        }
        let width = px(1.5);
        f.push(Op::Stroke {
            rect: hover.rect.inflate(-width / 2.0),
            radius: px(6.0) - width / 2.0,
            width,
            color: color.accent,
        });
    }
    let mut edit = Rect::default();
    if let Some(pal) = &mut app.palette {
        crate::palette::draw(&mut f, pal, &app.editor, bounds);
        edit = pal.input_rect;
    } else if let Some(br) = &mut app.batch_rename {
        crate::batch_rename::draw(&mut f, br, &app.editor, bounds);
        edit = br.field_rect;
        if let Some(hit) = app
            .interaction
            .hover
            .and_then(|id| f.list.hits.iter().find(|h| h.id == id))
            .cloned()
            && !hit.label.is_empty()
            && hit.role != Role::TextInput
        {
            let text = f.text.fit(
                &hit.label,
                &f.font(TextRole::Footnote),
                bounds.width() - px(48.0),
            );
            f.tooltip(hit.rect, &text, bounds.inset(Insets::all(px(8.0))));
        }
    } else if let (Some(place), Some(error)) = (active_out.edit, app.error.as_ref().filter(|_| matches!(app.field, Field::Rename(_)))) {
        edit = place;
        let text = f.text.fit(error, &f.font(TextRole::Footnote), bounds.width() - px(48.0));
        f.tooltip(place, &text, bounds.inset(Insets::all(px(8.0))));
    } else if let Some(place) = active_out.edit {
        edit = place;
    }
    if picking && app.tabs[0].path.is_empty() {
        f.list.hits.retain(|h| matches!(h.id, picker::DISMISS | MORE | CLOSE | MAXIMIZE));
    }
    if let Some(path) = app.picker.as_ref().and_then(|p| p.replace.as_ref()) {
        f.list.hits.clear();
        f.fill(bounds, 0., color.shadow.with_alpha(0.36));
        let panel = bounds.place(px(450.), px(176.), Align::Center, Align::Center);
        f.fill(panel, px(14.), color.elevated.with_alpha(1.));
        let inner = panel.inset(Insets::all(px(24.)));
        let (heading, rest) = inner.take_top(px(32.), px(6.));
        f.text_in(
            heading,
            "Replace the existing file?",
            TextRole::Title3,
            color.label,
            Align::Start,
        );
        let (buttons, name) = rest.take_bottom(px(34.), px(14.));
        f.text_in(name, path, TextRole::Body, color.secondary, Align::Start);
        let (yes, rest) = buttons.take_right(px(104.), px(8.));
        f.button(
            picker::KEEP,
            rest.take_right(px(90.), 0.).0,
            "Cancel",
            None,
            ButtonKind::Plain,
            true,
        );
        f.button(
            picker::REPLACE,
            yes,
            "Replace",
            None,
            ButtonKind::Filled,
            true,
        );
    }
    app.geometry = Geometry {
        preview: preview_body,
        preview_pane: preview,
        viewport: content,
        address: address_inner,
        search: search_inner,
        edit,
        name: active_out.name,
        columns: boundaries,
        rows,
        crumbs,
        list,
    };
    f.list.focus = if app.palette.is_some() || app.batch_rename.is_some() {
        None
    } else {
        match app.field {
            Field::Name => Some(picker::NAME),
            Field::Address => Some(ADDRESS),
            Field::Search => Some(SEARCH),
            Field::Rename(_) => Some(EDIT_FIELD),
            Field::None if picking && app.interaction.focus_visible => app.interaction.focus,
            Field::None => app.selection.focus.map(|index| ITEM + index as u32),
        }
    }
    .filter(|id| f.list.hits.iter().any(|hit| hit.id == *id));
    let mut list = f.list;
    // All content, including caption hover and opaque panels, shares the glass contour.
    list.ops = vec![Op::RoundedClipped {
        rect: bounds,
        radius,
        ops: list.ops.into(),
    }];
    list
}

/// The buttons at the right end of the address row; everything in them is in the More menu too.
/// Gives back what is left for the address and the search field.
fn tools(f: &mut Frame<'_>, app: &App, mut nav: Rect, width: f32, preview: bool) -> Rect {
    let picking = app.picker.is_some();
    let bin = app.in_bin();
    let (button, gap, small) = (f.px(32.0), f.px(10.0), f.px(4.0));
    let roomy = width >= f.px(900.0);
    let mut take = |width: f32, gap: f32| {
        let (rect, rest) = nav.take_right(width, gap);
        nav = rest;
        rect
    };
    let more = take(button, 0.0);
    let show = take(button, 0.0);
    let split = (!picking).then(|| take(button, if roomy { gap } else { 0.0 }));
    // Choosing a file is quicker with the pictures at hand, however small the window is.
    let mut views = vec![];
    if !app.drive_tiles() && (roomy || picking) {
        views = vec![(DETAILS, LIST, "Details", View::Details), (ICONS, Icon::Apps, "Icons", View::Icons)];
        if !picking && !bin {
            views.push((COLUMNS, COLUMNS_ICON, "Columns", View::Columns));
        }
    }
    let views: Vec<_> = views.into_iter().rev().map(|v| (v, take(button, 0.0))).collect();
    let new = (!bin && !app.drive_tiles()).then(|| take(button, if views.is_empty() { 0.0 } else { gap }));
    if bin {
        let ready = !app.busy && !app.shown.is_empty();
        for (id, label, icon, enabled) in [
            (EMPTY_BIN, "Empty Recycle Bin\u{2026}", Icon::Delete, ready),
            (RESTORE_ALL, "Restore all", Icon::Layers, ready),
            (RESTORE, "Restore", Icon::Undo, ready && !app.selection.items.is_empty()),
        ] {
            if roomy {
                let rect = take(f.button_size(label, true).0, small);
                f.button(id, rect, label, Some(icon), ButtonKind::Plain, enabled);
            } else {
                f.quiet_icon_button(id, take(button, 0.0), icon, label, enabled, false);
            }
        }
    }
    take(0.0, gap);

    if let Some(new) = new {
        let writable = !app.busy && app.location.as_ref().is_some_and(|l| l.filesystem);
        f.quiet_icon_button(NEW, new, NEW_FOLDER, "New folder (Ctrl+Shift+N)", writable, false);
    }
    for ((id, icon, label, view), rect) in views.into_iter().rev() {
        f.quiet_icon_button(id, rect, icon, label, true, app.preferences.view == view);
    }
    if let Some(split) = split {
        f.quiet_icon_button(
            crate::pane::SPLIT_BUTTON,
            split,
            crate::pane::SPLIT_ICON,
            "Second pane (F6)",
            true,
            app.split.is_some(),
        );
    }
    f.quiet_icon_button(PREVIEW, show, PREVIEW_ICON, "Preview pane (Alt+P)", true, preview);
    f.quiet_icon_button(MORE, more, Icon::More, "More actions", true, false);
    nav
}

/// What can be done with the selected files, at the right end of the status row, and Paste while
/// there are files or a picture to paste (some text nearly always is). Gives back what is left of the row.
fn selection_tools(f: &mut Frame<'_>, app: &App, mut row: Rect) -> Rect {
    if app.in_bin() || app.busy {
        return row;
    }
    let chosen = !app.selection.items.is_empty();
    let all = [
        (CUT, SCISSORS, "Cut (Ctrl+X)", app.can_modify_selection()),
        (COPY, Icon::Copy, "Copy (Ctrl+C)", chosen),
        (PASTE, Icon::Clipboard, "Paste (Ctrl+V)", matches!(app.pasting(), Some(Clip::Files | Clip::Picture))),
        (RENAME, Icon::Edit, "Rename (F2)", app.can_rename_selection()),
        (DELETE, Icon::Delete, "Recycle (Delete)", app.can_modify_selection()),
    ];
    for (id, icon, label, _) in all.into_iter().filter(|a| a.3).rev() {
        let (rect, rest) = row.take_right(f.px(32.0), 0.0);
        row = rest;
        f.quiet_icon_button(id, rect.inset(Insets::xy(0.0, f.px(1.0))), icon, label, true, false);
    }
    row
}

fn picker_footer(f: &mut Frame<'_>, app: &App, p: &picker::Picker, status: Rect) {
    use picker::*;
    let s = f.px(100.) / 100.;
    let px = |v: f32| (v * s).round();
    let c = f.theme.color;
    let inner = status.inset(Insets::xy(px(16.), px(12.)));
    let (buttons, top) = inner.take_bottom(px(36.), px(8.));
    if p.save() {
        let (label, well) = top.take_left(px(62.), px(4.));
        f.text_in(label, "Save as", TextRole::Body, c.secondary, Align::Start);
        if app.field == Field::Name {
            field(f, well, &p.name, "File name", false, None);
        } else {
            let value = p.name.text().unwrap_or_default();
            let inner = f.field_frame(well, "File name", value.is_empty(), false, None);
            f.text_in(inner, &value, TextRole::Body, c.label, Align::Start);
        }
        f.hit(NAME, well, Role::TextInput, "File name", true, None);
    }
    let width = f.button_size(&p.button, false).0.clamp(px(96.), px(210.));
    let (ok, rest) = buttons.take_right(width, px(8.));
    let (cancel, rest) = rest.take_right(px(86.), px(14.));
    let enabled = !p.pending
        && !app.busy
        && match p.mode {
            Mode::Open => !app.selection.items.is_empty(),
            Mode::Folder => {
                !app.selection.items.is_empty()
                    || app.location.as_ref().is_some_and(|l| l.filesystem)
            }
            Mode::Save => p.name.text().is_ok_and(|s| !s.trim().is_empty()),
        };
    f.button(ACCEPT, ok, &p.button, None, ButtonKind::Filled, enabled);
    f.button(
        DISMISS,
        cancel,
        "Cancel",
        None,
        ButtonKind::Plain,
        true,
    );
    let mut notice = rest;
    if p.mode != Mode::Folder
        && let Some(filter) = p.filters.get(p.current)
    {
        let (types, right) =
            rest.take_left(rest.width().min(px(280.)).min(rest.width() * 0.68), px(12.));
        notice = right;
        f.fill(types, px(7.), c.fill);
        f.wash(FILTER, types, px(7.), true);
        let (arrow, label) = types
            .inset(Insets::xy(px(10.), 0.))
            .take_right(px(16.), px(8.));
        f.icon(arrow, Icon::ChevronDown, 14., c.secondary);
        f.text_in(label, &filter.label, TextRole::Body, c.label, Align::Start);
        f.hit(FILTER, types, Role::Button, &filter.label, true, None);
    }
    if let Some(error) = app.error.as_ref().filter(|_| !app.shown.is_empty()) {
        f.text_in(
            notice,
            error,
            TextRole::Footnote,
            c.destructive,
            Align::Start,
        );
    } else if app.selection.items.len() > 1 {
        f.text_in(
            notice,
            &format!("{} selected", app.selection.items.len()),
            TextRole::Footnote,
            c.secondary,
            Align::Start,
        );
    }
}

fn column_widths_for(pref_widths: &[f32], s: f32, width: f32) -> [f32; 4] {
    let widths =
        if pref_widths.len() == 4 && pref_widths.iter().all(|w| (59.0..=16384.0).contains(w)) {
            std::array::from_fn(|i| pref_widths[i] * s)
        } else if width < 700.0 * s {
            let size = (width * 0.16).max(76.0 * s);
            [width * 0.56 - size, width * 0.24, width * 0.20, size]
        } else {
            [width - 470.0 * s, 190.0 * s, 170.0 * s, 110.0 * s]
        };
    fit_columns(widths, width, s)
}

fn pane_header(
    f: &mut Frame<'_>,
    area: Rect,
    title: &str,
    path: &str,
    count: usize,
    sidebar: &[(String, String, Icon)],
    active: bool,
) -> Rect {
    let s = f.s;
    let px = |v: f32| (v * s).round();
    let c = f.theme.color;
    let (bar, body) = area.take_top(px(32.0), 0.0);
    f.fill(
        bar,
        0.0,
        if active {
            c.accent_wash.with_alpha(c.accent_wash.a * 0.55)
        } else {
            c.well.with_alpha(c.well.a * 0.5)
        },
    );
    if active {
        f.fill(bar.take_top(px(2.0), 0.0).0, 0.0, c.accent);
    }
    let inner = bar.inset(Insets::xy(px(12.0), 0.0));
    let (sym, rest) = inner.take_left(px(20.0), px(8.0));
    location_icon(f, sym, tabs::identity(path, sidebar).0, 15.0);
    let count_text = format!("{count}");
    let cw = f.text.measure(&count_text, &f.font(TextRole::Footnote)).0 + px(4.0);
    let (cnt_r, name_r) = rest.take_right(cw, px(8.0));
    f.text_in(
        name_r,
        title,
        if active {
            TextRole::Headline
        } else {
            TextRole::Callout
        },
        if active { c.label } else { c.secondary },
        Align::Start,
    );
    f.text_in(
        cnt_r,
        &count_text,
        TextRole::Footnote,
        c.tertiary,
        Align::End,
    );
    f.separator(bar.left, bar.right, bar.bottom - px(1.0));
    body
}

struct PaneInput<'a> {
    rect: Rect,
    this_pc: bool,
    view: View,
    icon_dip: f32,
    density: model::Density,
    sort: model::Sort,
    shown: &'a [model::Entry],
    sizes: &'a std::collections::HashMap<String, model::Size>,
    selection: &'a model::Selection,
    scroll: &'a mut Scroll,
    /// The focused item was chosen elsewhere: it comes into view at once.
    bring_focus: bool,
    /// The selected items are being dragged: they stay as faint placeholders.
    carrying: bool,
    indexed: bool,
    /// The Recycle Bin, where every item has an old folder and was deleted at some time.
    bin: bool,
    /// Something here is to be chosen, not only a place to save in.
    choosing: bool,
    searching: bool,
    query_text: &'a str,
    loading: bool,
    error: Option<&'a str>,
    previous: &'a Rows,
    prev_viewport: Rect,
    pref_widths: &'a [f32],
    sidebar: &'a [(String, String, Icon)],
    decorations: &'a crate::app::images::Cache,
    drive_spaces: &'a std::collections::HashMap<String, Option<model::DriveSpace>>,
    hover: Option<u32>,
    focus_visible: bool,
    item_base: u32,
    header_base: u32,
    rubber: Option<Rect>,
    renaming: Option<Renaming<'a>>,
    now: Instant,
}

struct PaneOutput {
    viewport: Rect,
    columns: Vec<f32>,
    rows: Vec<(usize, Rect)>,
    list: Rows,
    size_tooltip: Option<Rect>,
    /// The field over a name, while one is being changed.
    edit: Option<Rect>,
    /// The name of the one chosen item.
    name: Option<(usize, Rect)>,
}

/// Has a row outside the view jump to its middle.
pub fn bring(scroll: &mut Scroll, (top, bottom): (f32, f32), height: f32, now: Instant) {
    let at = scroll.offset(now);
    if top < at || bottom > at + height {
        scroll.scroll_by((top + bottom - height) / 2.0 - at, false, now);
    }
}

/// Shared file-list renderer used once in single-pane mode and twice in split-pane mode.
fn draw_pane(f: &mut Frame<'_>, p: PaneInput<'_>) -> PaneOutput {
    let s = f.s;
    let px = |v: f32| (v * s).round();
    let color = f.theme.color;
    let inset = px(12.0);
    let details = !p.this_pc && p.view != View::Icons;
    let (heading, content) = p.rect.take_top(px(if details { 30.0 } else { 8.0 }), 0.0);
    let content = content.inset(Insets::xy(inset, px(3.0)));
    let widths = column_widths_for(p.pref_widths, s, content.width());
    let mut boundaries = Vec::new();
    if details {
        f.separator(
            heading.left + inset,
            heading.right - inset,
            heading.bottom - px(1.0),
        );
        let mut x = heading.left + inset;
        let modified = match (p.bin, widths[1] < px(120.0)) {
            (false, true) => "Date",
            (false, false) => "Date modified",
            (true, true) => "Deleted",
            (true, false) => "Date deleted",
        };
        for (index, name) in ["Name", modified, "Type", "Size"].into_iter().enumerate() {
            let rect = Rect::new(
                x,
                heading.top + px(4.0),
                widths[index],
                heading.height() - px(8.0),
            );
            let label = if p.sort.column as usize == index {
                format!("{name}  {}", if p.sort.descending { "↓" } else { "↑" })
            } else {
                name.into()
            };
            let id = p.header_base + index as u32;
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
    }

    let mut rows = Vec::new();
    let (mut editing, mut edit, mut chosen) = (None, None, None);
    let mut size_tooltip = None;
    let max_exact = if p.indexed || p.bin {
        p.shown
            .iter()
            .filter(|e| e.directory)
            .filter_map(|e| e.size.and_then(model::Size::exact))
            .max()
    } else {
        p.sizes
            .values()
            .copied()
            .filter_map(model::Size::exact)
            .max()
    }
    .unwrap_or(1)
    .max(1);
    let (row_height, columns) = if p.this_pc {
        (
            px(100.0),
            (content.width() / px(300.0)).floor().max(1.0) as usize,
        )
    } else if p.view != View::Icons {
        let subtitle = if p.indexed || p.bin {
            f.line(TextRole::Footnote)
        } else {
            0.0
        };
        let height = if p.density == model::Density::Compact { 28.0 } else { 34.0 };
        (px(height).max(f.line(TextRole::Body) + subtitle + px(4.0)), 1)
    } else {
        let tile_w = px((p.icon_dip + 48.0).max(88.0));
        (
            px(p.icon_dip + 24.0) + 2.0 * f.line(TextRole::Callout),
            (content.width() / tile_w).floor().max(1.0) as usize,
        )
    };
    let labels = if p.this_pc || p.indexed {
        None
    } else {
        Grouping::new(p.sort, crate::shell::days()).map(|groups| groups.spans(p.shown))
    };
    let list = Rows::new(
        p.shown.len(),
        columns,
        row_height,
        px(30.0),
        labels.unwrap_or_default(),
    );
    let old_offset = p.scroll.offset(p.now);
    p.scroll.set_extent(list.height(), content.height());
    let was = p.previous;
    if (columns != was.columns || row_height != was.row) && was.row > 0.0 && !p.shown.is_empty() {
        let anchor = p
            .selection
            .focus
            .filter(|&i| {
                let y = was.top(i);
                y + was.row > old_offset && y < old_offset + p.prev_viewport.height()
            })
            .unwrap_or_else(|| was.at(old_offset))
            .min(p.shown.len() - 1);
        let (top, _) = list.reveal(anchor);
        p.scroll.reset();
        p.scroll.scroll_by(top, false, p.now);
    }
    if p.bring_focus
        && let Some(index) = p.selection.focus
    {
        bring(p.scroll, list.reveal(index), content.height(), p.now);
    }
    let offset = p.scroll.offset(p.now);
    let detail_icon_dip = if p.density == model::Density::Compact {
        16.0
    } else {
        20.0
    };
    let icon_size = (if p.this_pc {
        32.0
    } else if p.view == View::Icons {
        p.icon_dip
    } else {
        detail_icon_dip
    } * s)
        .round()
        .min(384.0) as i32;
    let alternate = px(if details { p.icon_dip } else { detail_icon_dip }) as i32;
    if p.shown.is_empty() {
        let center = content.place(content.width(), px(110.0), Align::Center, Align::Center);
        if let Some(error) = p.error {
            f.empty(
                center,
                Some(Icon::Warning),
                "Couldn’t open this location",
                Some(error),
            );
        } else if p.searching {
            f.empty(center, Some(Icon::Search), "Searching…", Some("Matches will appear here."));
        } else if p.loading {
            f.empty(
                center,
                Some(Icon::Folder),
                "Opening folder…",
                Some("Files will appear as they arrive."),
            );
        } else if !p.query_text.is_empty() {
            f.empty(
                center,
                Some(Icon::Search),
                "No matching files",
                Some("Try another name, or clear the search."),
            );
        } else if p.choosing {
            f.empty(
                center,
                Some(Icon::Folder),
                "Nothing to choose here",
                Some("Try another folder or search for a name."),
            );
        } else if p.bin {
            f.empty(
                center,
                Some(Icon::Delete),
                "The Recycle Bin is empty",
                Some("What you delete waits here, so you can put it back."),
            );
        } else {
            f.empty(
                center,
                Some(Icon::Folder),
                "This folder is empty",
                Some("Create a folder or paste files here."),
            );
        }
    }
    f.scroll(content, p.scroll, p.now, |f, origin| {
        for (index, top) in list.headings(offset, offset + content.height()) {
            let group = &list.groups[index];
            let line = Rect::new(
                origin.x + px(10.0),
                (origin.y + top).round() + px(8.0),
                content.width() - px(20.0),
                px(24.0),
            );
            let width = f
                .text
                .measure(&group.label, &f.font(TextRole::Headline))
                .0
                .ceil();
            let (name, count) = line.take_left(width.min(line.width() * 0.7), px(8.0));
            f.text_in(
                name,
                &group.label,
                TextRole::Headline,
                color.label,
                Align::Start,
            );
            f.text_in(
                count,
                &group.items.len().to_string(),
                TextRole::Callout,
                color.tertiary,
                Align::Start,
            );
        }
        for (row_top, items) in list.visible(offset, offset + content.height()) {
            for (column, index) in items.enumerate() {
                let entry = &p.shown[index];
                let cell_width = content.width() / columns as f32;
                let left = (origin.x + column as f32 * cell_width).round();
                let right = (origin.x + (column + 1) as f32 * cell_width).round();
                let rect = Rect::new(
                    left,
                    (origin.y + row_top).round(),
                    right - left,
                    row_height - px(2.0),
                );
                rows.push((index, rect.intersect(content)));
                let id = p.item_base + index as u32;
                let selected = p.selection.items.contains(&index);
                let start = f.list.ops.len();
                if selected {
                    f.fill(rect, px(5.0), color.accent_wash);
                }
                f.wash(id, rect, px(5.0), true);
                if p.selection.focus == Some(index) && p.focus_visible {
                    // Inside the row: the list cuts off what is beside it.
                    f.focus_ring(id, rect.inflate(-px(3.0)), px(3.0));
                }
                let decoration = p.decorations.get(entry, icon_size, alternate);
                // Windows only knows the made-up name a deleted file has now.
                let name = decoration
                    .filter(|_| entry.from.is_none())
                    .map_or(entry.name.as_str(), |d| d.name.as_str());
                let renaming = p.renaming.as_ref().filter(|naming| naming.path == entry.path).map(|naming| naming.field);
                let (full, name) = (name, if renaming.is_some() { "" } else { name });
                let place;
                let label_color = if entry.hidden {
                    color.secondary
                } else {
                    color.label
                };
                let image = decoration.and_then(|d| d.image.as_ref());
                let placeholder = |f: &mut Frame<'_>, slot, size| {
                    if entry.path == picker::PICTURE {
                        f.icon(slot, Icon::Photo, size, color.accent);
                    } else if entry.directory {
                        location_icon(f, slot, tabs::identity(&entry.path, p.sidebar).0, size);
                    } else {
                        f.icon(slot, Icon::File, size, color.secondary);
                    }
                };
                if p.this_pc {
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
                        placeholder(f, icon_rect, 30.0);
                    }
                    place = Rect::new(text.left, text.top, text.width() - px(34.), px(26.0));
                    f.text_in(
                        place,
                        name,
                        TextRole::Body,
                        label_color,
                        Align::Start,
                    );
                    if shell::drive_root(&entry.path) {
                        let space = p.drive_spaces.get(&entry.path);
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
                } else if p.view != View::Icons {
                    let icon_rect = rect.inset(Insets::xy(px(8.0), 0.0)).place(
                        px(detail_icon_dip),
                        px(detail_icon_dip),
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
                        placeholder(f, icon_rect, detail_icon_dip - 2.0);
                    }
                    let name_rect = Rect::new(
                        rect.left + px(38.0),
                        rect.top,
                        widths[0] - px(48.0),
                        rect.height(),
                    );
                    let parent = match &entry.from {
                        Some(from) => Some(from.as_ref().into()),
                        None if p.indexed => std::path::Path::new(&entry.path)
                            .parent()
                            .map(|parent| parent.to_string_lossy()),
                        None => None,
                    };
                    if let Some(parent) = parent {
                        let (title, subtitle) = name_rect
                            .inset(Insets::xy(0.0, px(4.0)))
                            .take_top(f.line(TextRole::Body), 0.0);
                        // A little higher, clear of the folder's name.
                        place = title.offset(0.0, -px(2.0));
                        f.text_in(title, name, TextRole::Body, label_color, Align::Start);
                        f.text_in(
                            subtitle,
                            &parent,
                            TextRole::Footnote,
                            color.secondary,
                            Align::Start,
                        );
                    } else {
                        place = name_rect;
                        f.text_in(name_rect, name, TextRole::Body, label_color, Align::Start);
                    }
                    let mut x = rect.left + widths[0];
                    let modified = shell::modified_label(entry.modified);
                    let date = if widths[1] < px(135.0) {
                        modified
                            .split_once(' ')
                            .map_or(modified.as_str(), |(date, _)| date)
                    } else {
                        &modified
                    };
                    f.text_in(
                        Rect::new(x + px(10.0), rect.top, widths[1] - px(20.0), rect.height()),
                        date,
                        TextRole::Callout,
                        color.secondary,
                        Align::Start,
                    );
                    x += widths[1];
                    let kind = decoration
                        .filter(|d| !d.kind.is_empty())
                        .map_or(entry.kind.as_str(), |d| d.kind.as_str());
                    let extension = (widths[2] < px(121.0) && !entry.directory)
                        .then(|| std::path::Path::new(&entry.path).extension())
                        .flatten()
                        .and_then(|ext| ext.to_str())
                        .filter(|ext| !ext.is_empty() && ext.len() <= 8)
                        .map(str::to_ascii_uppercase);
                    f.text_in(
                        Rect::new(x + px(10.0), rect.top, widths[2] - px(20.0), rect.height()),
                        extension.as_deref().unwrap_or(kind),
                        TextRole::Callout,
                        color.secondary,
                        Align::Start,
                    );
                    x += widths[2];
                    let size = model::Size::resolve(
                        entry.size,
                        p.sizes.get(&entry.path).copied(),
                        p.indexed,
                    );
                    let size_rect =
                        Rect::new(x + px(3.0), rect.top, widths[3] - px(17.0), rect.height());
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
                    if size == Some(model::Size::Excluded) && p.hover == Some(id) {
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
                    let (slot, label) = inner.take_top(px(p.icon_dip), px(6.0));
                    if let Some(image) = image {
                        f.push(Op::Image {
                            rect: fit_image(slot, image.width, image.height),
                            image: image.clone(),
                            opacity: if entry.hidden { 0.6 } else { 1.0 },
                            source: None,
                        });
                    } else {
                        placeholder(f, slot, (p.icon_dip * 0.66).clamp(24.0, 112.0));
                    }
                    place = label.take_top(f.line(TextRole::Callout), 0.0).0;
                    caption(f, label, name, label_color);
                }
                f.hit(id, rect, Role::ListBoxOption, full, true, Some(selected));
                if let Some(field) = renaming {
                    editing = Some((field, place, rect));
                } else if selected && p.selection.items.len() == 1 {
                    let icons = !p.this_pc && p.view == View::Icons;
                    let font = f.font(if icons { TextRole::Callout } else { TextRole::Body });
                    let width = f.text.measure(name, &font).0.min(place.width());
                    let left = if icons { place.center().x - width / 2.0 } else { place.left };
                    let bottom = if icons { rect.bottom } else { place.bottom };
                    chosen = Some((index, Rect { left, right: left + width, bottom, ..place }));
                }
                if p.this_pc
                    && shell::drive_root(&entry.path)
                    && index < 1000
                    && p.item_base == ITEM
                {
                    f.quiet_icon_button(
                        crate::storage::DRIVE + index as u32,
                        rect.inset(Insets::all(px(8.))).place(
                            px(32.),
                            px(32.),
                            Align::End,
                            Align::Start,
                        ),
                        crate::storage::SYMBOL,
                        "Show what takes space",
                        true,
                        false,
                    );
                }
                if p.carrying && selected {
                    glaze_ui::el::fade(&mut f.list.ops[start..], 0.4);
                }
            }
        }
        // Last, as it can be wider than the item it belongs to.
        if let Some((field, place, item)) = editing {
            let icons = !p.this_pc && p.view == View::Icons;
            let room = if icons { content.inset(Insets::xy(px(4.0), 0.0)).intersect(item.inflate(px(90.0))) } else { Rect { left: place.left - px(10.0), right: place.right, ..item } };
            edit = Some(rename_field(f, field, place, icons, room));
        }
        list.height()
    });
    if let Some(rubber) = p.rubber {
        f.fill(rubber.intersect(content), 0.0, color.accent_wash);
    }
    PaneOutput {
        viewport: content,
        columns: boundaries,
        rows,
        list,
        size_tooltip,
        edit,
        name: chosen,
    }
}

fn preview_panel(f: &mut Frame<'_>, app: &App, area: Rect, now: Instant, large: bool) -> Rect {
    let s = app.surface.scale();
    let px = |v: f32| (v * s).round();
    let color = f.theme.color;
    if !large {
        f.fill(area, 0.0, color.well);
        f.separator_v(area.top, area.bottom, area.left);
    }
    let entry = app.preview_entry();
    let area = area.inset(Insets::xy(px(16.0), px(10.0)));
    let (heading, rest) = area.take_top(px(32.0), px(12.0));
    let (close, mut label) = heading.take_right(px(if large { 108.0 } else { 32.0 }), px(4.0));
    if !large && entry.is_some_and(|e| !e.directory) {
        let (expand, remaining) = label.take_right(px(32.0), px(6.0));
        label = remaining;
        f.quiet_icon_button(
            LOOK_OPEN,
            expand,
            Icon::Resize,
            "Quick look (Space)",
            true,
            false,
        );
    }
    let title = if large {
        entry.map_or("Quick look", |e| e.name.as_str())
    } else {
        let (symbol, text) = label.take_left(px(20.0), px(8.0));
        f.icon(symbol, PREVIEW_ICON, 17.0, color.secondary);
        label = text;
        "Preview"
    };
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
    f.separator(heading.left, heading.right, heading.bottom + px(6.0));
    let Some(entry) = entry else {
        let empty = rest.place(rest.width(), px(124.0), Align::Center, Align::Center);
        let count = app.selection.items.len();
        if count > 1 {
            f.empty(
                empty,
                Some(Icon::Layers),
                &format!("{count} items selected"),
                Some("Select one item to preview it."),
            );
        } else {
            f.empty(
                empty,
                Some(PREVIEW_ICON),
                "Select an item",
                Some("See a file preview or folder details here."),
            );
        }
        return Rect::default();
    };
    let (footer, stage) = rest.take_bottom(px(if large { 26.0 } else { 78.0 }), px(10.0));
    let body = if large {
        stage
    } else {
        f.fill(stage, px(8.0), color.surface.with_alpha(0.65));
        stage.inset(Insets::all(px(12.0)))
    };
    let (metadata, info) = if large {
        (Rect::default(), footer)
    } else {
        footer.take_top(px(50.0), px(2.0))
    };
    if !large {
        let (name, details) = metadata.take_top(px(26.0), 0.0);
        f.text_in(
            name,
            &entry.name,
            TextRole::Headline,
            color.label,
            Align::Start,
        );
        let size = model::Size::resolve(
            entry.size,
            app.sizes.get(&entry.path).copied(),
            app.indexed && !app.query_text.is_empty(),
        );
        let kind = if shell::drive_root(&entry.path) {
            "Drive"
        } else {
            &entry.kind
        };
        let detail = if let Some(Some(space)) = app.drive_spaces.get(&entry.path) {
            space.label()
        } else if let Some(size) = size {
            format!("{kind}  ·  {}", size.label())
        } else {
            kind.to_owned()
        };
        f.text_in(
            details,
            &detail,
            TextRole::Callout,
            color.secondary,
            Align::Start,
        );
    }
    let modified = shell::modified_label(entry.modified);
    let hint = match &app.preview_content {
        Some(crate::preview::Content::Text {
            truncated: true, ..
        }) => "First 64 KB".to_owned(),
        _ if !modified.is_empty() && entry.from.is_some() => format!("Deleted {modified}"),
        _ if !modified.is_empty() => format!("Modified {modified}"),
        _ => entry.known_path(),
    };
    f.text_in(
        info,
        &hint,
        TextRole::Footnote,
        color.secondary,
        Align::Start,
    );
    if entry.directory {
        let (icon, _) = tabs::identity(&entry.path, &app.sidebar);
        location_icon(f, body, icon, 56.0);
        return body;
    }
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
        Some(crate::preview::Content::Text { lines, .. }) => {
            let line = px(20.0);
            let style = TextStyle::new("Cascadia Mono", px(12.0));
            let character = f.text.measure("M", &style).0.max(1.0);
            let columns = ((body.width() - px(6.0)) / character).floor().max(1.0) as usize;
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
        }
        Some(crate::preview::Content::Other) if app.preview_waits() => {
            f.empty(body, Some(Icon::File), "Loading preview…", None);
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
            f.empty(body, Some(Icon::Photo), "Loading preview…", None);
        }
    }
    body
}

fn breadcrumbs(location: &shell::Location) -> Vec<(String, String)> {
    if let Some(root) = location.path.strip_prefix(crate::storage::PREFIX) {
        let mut crumbs = breadcrumbs(&shell::Location {
            path: root.into(),
            filesystem: true,
            ..location.clone()
        });
        for (_, path) in &mut crumbs {
            *path = crate::storage::address(path);
        }
        return crumbs;
    }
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
        let narrow = [200.0, 120.0, 90.0, 80.0];
        assert_eq!(resize_columns(narrow, 0, 40.0), [240.0, 80.0, 90.0, 80.0]);
        assert_eq!(resize_columns(narrow, 2, 99.0), [200.0, 120.0, 110.0, 60.0]);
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
