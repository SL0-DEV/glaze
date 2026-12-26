//! The floating color picker: one card over the window, beside the row that opened it, so
//! opening it never moves the page. It offers ready-made colors, the wallpaper's own and the
//! last ones used, then any color by shade, hue, value or from the screen.
use super::{Command as Panel, Page, colors, controls, tokens::radius};
use crate::{
    actions::{Action, Edit, FieldId},
    app::App,
    docs::DocId,
    ui::B,
};
use glaze_ui::color_row::popover::{self, Hsv, Part};
use glaze_ui::controls::{Align, Behavior, key};
use glaze_ui::icons::{Icon, IconPath};
use glaze_ui::{Button, Event, Image, Point, Rect, Rgba, Role};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
};

/// Lucide's pipette; the kit has none.
static PIPETTE: IconPath = IconPath {
    name: "pipette",
    d: "m2 22 1-1h3l9-9M3 21v-3l9-9m3-3 3.4-3.4a2.1 2.1 0 1 1 3 3L18 9l.4.4a2.1 2.1 0 1 1-3 3l-3.8-3.8a2.1 2.1 0 1 1 3-3l.4.4Z",
};

const ACROSS: usize = 9;
/// Ready-made colors: one hue a column (clear, soft, deep), then the grays.
const READY: [[u8; 3]; ACROSS * 4] = [
    [240, 82, 90], [245, 138, 60], [235, 182, 46], [79, 185, 106], [47, 182, 168], [58, 165, 232], [91, 124, 250], [154, 108, 240], [230, 107, 180],
    [247, 168, 164], [249, 195, 155], [243, 220, 150], [169, 221, 179], [155, 220, 211], [163, 213, 245], [177, 194, 252], [205, 184, 248], [244, 182, 218],
    [168, 50, 58], [176, 90, 28], [148, 112, 26], [44, 122, 69], [29, 116, 108], [31, 107, 156], [58, 79, 181], [99, 63, 176], [160, 58, 120],
    [255, 255, 255], [218, 220, 224], [176, 181, 189], [139, 158, 183], [124, 130, 140], [90, 95, 104], [58, 62, 70], [34, 37, 43], [0, 0, 0],
];
const RECENT: &str = "/recent_colors";

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Close,
    /// Drags the card by its title.
    Move,
    /// Writes the value as `#rrggbb` or as three numbers.
    Format,
    /// Picks a color from anywhere on the screen.
    Sample,
}

#[derive(Debug, Default)]
pub struct State {
    open: Option<Open>,
    /// The open row as this frame drew it.
    anchor: RefCell<Option<Anchor>>,
    /// Where the card is on screen.
    rect: Cell<Option<Rect>>,
    /// Dragging the card: where the pointer went down, and the card's offset then.
    moving: Option<(Point, (f32, f32))>,
    /// The value field shows three numbers instead of hex.
    pub rgb: bool,
    /// The colors of the last wallpaper asked about.
    picture: RefCell<Option<(PathBuf, Vec<[u8; 3]>)>>,
}

#[derive(Debug)]
struct Open {
    edit: Edit,
    page: Page,
    /// The color when it opened: only a new one is remembered.
    was: String,
    /// How far the card was dragged from its own place.
    offset: (f32, f32),
}

#[derive(Debug)]
struct Anchor {
    row: Rect,
    current: String,
}

fn state(app: &App) -> &State {
    &app.panel.as_ref().unwrap().color
}

fn state_mut(app: &mut App) -> &mut State {
    &mut app.panel.as_mut().unwrap().color
}

pub fn is_open(app: &App, edit: &Edit) -> bool {
    app.panel
        .as_ref()
        .and_then(|panel| panel.color.open.as_ref())
        .is_some_and(|open| open.edit.doc == edit.doc && open.edit.path == edit.path)
}

/// A row that can open the card says where it is and what color it shows, on every frame.
pub fn anchor(app: &App, edit: &Edit, row: Rect, current: &str) {
    if is_open(app, edit) {
        *state(app).anchor.borrow_mut() = Some(Anchor {
            row,
            current: current.into(),
        });
    }
}

/// Opens the card for `edit`, or closes it when it is the one open.
pub fn toggle(app: &mut App, edit: &Edit) {
    let opener = app
        .frame
        .targets
        .iter()
        .find(|t| t.action == Action::Panel(Panel::PickColor(edit.clone())))
        .map(|t| t.key);
    let opening = !is_open(app, edit);
    close(app);
    if !opening {
        app.input.focus = opener;
        return;
    }
    let was = app.get(edit.doc, &edit.path).and_then(Value::as_str).unwrap_or("").to_owned();
    let page = super::current_page(app);
    state_mut(app).open = Some(Open {
        edit: edit.clone(),
        page,
        was,
        offset: (0.0, 0.0),
    });
    app.input.focus = Some(key((colors::picker_key(edit), "sv")));
    app.dirty = true;
}

/// Closes the card and remembers a color of the person's own. False when none was open.
pub fn close(app: &mut App) -> bool {
    if app.panel.as_ref().is_none_or(|panel| panel.color.open.is_none()) {
        return false;
    }
    // What was typed counts, and only this card knows how to read it.
    app.blur_field();
    let state = state_mut(app);
    let open = state.open.take().unwrap();
    state.moving = None;
    state.rect.set(None);
    app.dirty = true;
    let now = app.get(open.edit.doc, &open.edit.path).and_then(Value::as_str).map(str::to_owned);
    if let Some(now) = now.filter(|now| !now.eq_ignore_ascii_case(&open.was))
        && let Some(color) = glaze_config::Color::parse(&now)
        && !READY.contains(&color.0)
    {
        let mut recent = recent(app);
        recent.retain(|rgb| *rgb != color.0);
        recent.insert(0, color.0);
        recent.truncate(ACROSS);
        let list = recent.iter().map(|rgb| json!(glaze_config::Color(*rgb).hex())).collect();
        app.apply(
            "Recent colors",
            vec![crate::docs::Op {
                doc: DocId::Studio,
                path: RECENT.into(),
                value: Some(Value::Array(list)),
            }],
        );
    }
    true
}

fn recent(app: &App) -> Vec<[u8; 3]> {
    app.get(DocId::Studio, RECENT)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| Some(glaze_config::Color::parse(value.as_str()?)?.0))
        .take(ACROSS)
        .collect()
}

pub fn run(app: &mut App, command: Command) {
    match command {
        Command::Close => {
            close(app);
        }
        Command::Move => {}
        Command::Format => {
            let state = state_mut(app);
            state.rgb = !state.rgb;
        }
        Command::Sample => sample(app),
    }
}

/// Capture freezes the screen, shows its magnifier and answers with [`sampled`].
fn sample(app: &mut App) {
    if app.fixture {
        return;
    }
    let Some(window) = app.window else { return };
    let started = crate::system::find_exe("glaze-capture.exe").map(|exe| {
        std::process::Command::new(exe)
            .args(["--color", "--answer", &(window.0 as isize).to_string()])
            .spawn()
    });
    match started {
        // SAFETY: lets whichever Capture answers, new or already running, take the keyboard.
        Some(Ok(_)) => unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        },
        Some(Err(error)) => app.alert(format!("Couldn't start the color picker: {error}")),
        None => app.alert("Picking from the screen needs Glaze Capture, which isn't installed"),
    }
}

/// A color picked on the screen (`glaze_app::COLOR_CHOSEN`), for the card that is open.
pub fn sampled(app: &mut App, answer: usize) {
    let Some(edit) = app.panel.as_ref().and_then(|p| p.color.open.as_ref()).map(|open| open.edit.clone()) else {
        return;
    };
    if answer >> 24 == 1 {
        let rgb = [answer >> 16, answer >> 8, answer].map(|channel| channel as u8);
        let value = colors::remember_color(app, &edit, Hsv::from_rgb(rgb));
        app.set(&edit, value);
    }
}

/// `rgb` as the value field shows it.
pub fn written(rgb: [u8; 3], numbers: bool) -> String {
    if numbers {
        let [r, g, b] = rgb;
        format!("{r}, {g}, {b}")
    } else {
        glaze_config::Color(rgb).hex()
    }
}

/// Reads what people type or paste: `#2f6feb`, `2f6feb`, `#26f`, `rgb(47, 111, 235)`, `47 111 235`.
pub fn read(text: &str) -> Option<[u8; 3]> {
    let text = text.trim().to_ascii_lowercase();
    let numbers = text.strip_prefix("rgb").unwrap_or(&text).trim().trim_matches(['(', ')']);
    let parts: Vec<_> = numbers.split([',', ' ']).filter(|part| !part.is_empty()).collect();
    if let [r, g, b] = parts[..] {
        return Some([r.parse().ok()?, g.parse().ok()?, b.parse().ok()?]);
    }
    let hex = text.trim_start_matches('#');
    let hex = if hex.len() == 3 { hex.chars().flat_map(|c| [c, c]).collect() } else { hex.to_owned() };
    glaze_config::Color::parse(&format!("#{hex}")).map(|color| color.0)
}

/// Beside `row`: under it, over it, or at its left or right, whichever has the room.
fn place(window: Rect, row: Rect, (w, h): (f32, f32), gap: f32) -> Rect {
    let across = |x: f32| x.clamp(window.left + gap, (window.right - w - gap).max(window.left + gap));
    let down = |y: f32| y.clamp(window.top + gap, (window.bottom - h - gap).max(window.top + gap));
    // A row scrolled out of sight still holds the card at the edge it left by.
    let row = Rect { top: row.top.clamp(window.top, window.bottom), bottom: row.bottom.clamp(window.top, window.bottom), ..row };
    let (x, y) = if row.bottom + gap + h + gap <= window.bottom {
        (across(row.right - w), row.bottom + gap)
    } else if row.top - gap - h - gap >= window.top {
        (across(row.right - w), row.top - gap - h)
    } else if row.left - gap - w - gap >= window.left {
        (row.left - gap - w, down((row.top + row.bottom - h) / 2.0))
    } else {
        (across(row.right + gap), down((row.top + row.bottom - h) / 2.0))
    };
    Rect::new(x, y, w, h)
}

/// The card, drawn over everything else in `window`.
pub fn draw(app: &App, b: &mut B, window: Rect) {
    let state = state(app);
    state.rect.set(None);
    let anchor = state.anchor.borrow_mut().take();
    let page = super::current_page(app);
    let (Some(open), Some(anchor)) = (state.open.as_ref().filter(|open| open.page == page), anchor) else {
        return;
    };
    let edit = &open.edit;
    let rgb = glaze_config::Color::parse(&anchor.current).map_or(READY[30], |color| color.0);
    let hsv = colors::color_value(app, edit, &anchor.current, rgb);
    app.panel.as_ref().unwrap().color_values.borrow_mut().insert(colors::picker_key(edit), (anchor.current.clone(), hsv));
    let mut rows = vec![("", READY.to_vec())];
    rows.extend(Some(("From your wallpaper", wallpaper_colors(app, edit))).filter(|(_, list)| !list.is_empty()));
    rows.extend(Some(("Recent", recent(app))).filter(|(_, list)| !list.is_empty()));

    let id = colors::picker_key(edit);
    let (pad, gap) = (b.px(14.0), b.px(8.0));
    let window = Rect::new(window.left, window.top + b.px(48.0), window.width(), (window.height() - b.px(48.0)).max(0.0));
    let w = b.px(292.0).min(window.width() - gap * 2.0);
    let inner = w - pad * 2.0;
    let step = inner / ACROSS as f32;
    let line = b.px(27.0);
    // Between two groups of swatches, above the caption.
    let (apart, caption) = (b.px(8.0), controls::height(b, 24.0));
    let (title, value) = (b.px(28.0), b.px(32.0));
    let swatches: f32 = rows
        .iter()
        .map(|(name, list)| list.len().div_ceil(ACROSS) as f32 * line + if name.is_empty() { 0.0 } else { apart + caption })
        .sum();
    let rest = pad * 2.0 + title + b.px(8.0 + 12.0 + 14.0 + 12.0 + 12.0) + value + swatches;
    let shade = (window.height() - gap * 2.0 - rest).clamp(b.px(64.0), b.px(132.0));
    let mut card = place(window, anchor.row, (w, rest + shade), gap);
    // A card dragged away stays where it was put, inside the window.
    let moved = Rect::new(card.left + open.offset.0, card.top + open.offset.1, w, card.height());
    if open.offset != (0.0, 0.0) {
        card = Rect::new(
            moved.left.clamp(window.left + gap, (window.right - w - gap).max(window.left + gap)),
            moved.top.clamp(window.top + gap, (window.bottom - card.height() - gap).max(window.top + gap)),
            w,
            card.height(),
        );
    }
    state.rect.set(Some(card));

    let corner = b.px(radius::CARD);
    b.list.ops.push(glaze_ui::Op::Shadow {
        rect: card,
        radius: corner,
        spread: b.px(24.0),
        drop: b.px(8.0),
        color: b.p.shadow.with_alpha(b.p.shadow.a / 6.0),
    });
    b.fill(card, corner, glaze_ui::theme::over(b.p.panel, b.p.bg));
    b.stroke(card, corner, b.px(1.0), b.p.edge);
    // Nothing under the card can be pressed through it.
    b.hit(key((id, "card")), card, Role::Group, "Color picker", Action::None, Behavior::Click);
    let x = card.left + pad;
    let mut y = card.top + pad;

    let icon = b.px(28.0);
    let close = Rect::new(card.right - pad - icon + b.px(6.0), y, icon, icon);
    let pick = Rect::new(close.left - icon - b.px(2.0), y, icon, icon);
    let head = Rect::new(card.left, card.top, pick.left - card.left, pad + title);
    b.hit(key((id, "move")), head, Role::Group, "Move the color picker", Action::Panel(Panel::Color(Command::Move)), Behavior::Drag);
    controls::text(b, Rect::new(x, y, pick.left - x, title), &edit.label, 13.0, 600, b.p.ink1, Align::Start);
    controls::icon_button(b, pick, Icon::Path(&PIPETTE).into(), "Pick a color from the screen", true, Action::Panel(Panel::Color(Command::Sample)));
    controls::icon_button(b, close, Icon::Close.into(), "Close color picker", true, Action::Panel(Panel::Color(Command::Close)));
    y += title + b.px(8.0);

    let area = Rect::new(x, y, inner, shade);
    popover::shade(b, id, area, hsv, Action::Panel(Panel::ColorDrag(edit.clone(), Part::SaturationValue, area)));
    y = area.bottom + b.px(12.0);
    let hue = Rect::new(x, y, inner, b.px(14.0));
    popover::hue(b, id, hue, hsv, Action::Panel(Panel::ColorDrag(edit.clone(), Part::Hue, hue)));
    y = hue.bottom + b.px(12.0);

    let chosen = hsv.rgb();
    let sample = Rect::new(x, y, value, value);
    b.fill(sample, b.px(radius::CONTROL), Rgba::rgb8(chosen, 1.0));
    b.stroke(sample, b.px(radius::CONTROL), b.px(1.0), b.p.edge);
    let kind = Rect::new(card.right - pad - b.px(52.0), y, b.px(52.0), value);
    let field = Rect::new(sample.right + gap, y, kind.left - gap * 2.0 - sample.right, value);
    crate::ui::text_field(
        app,
        b,
        field,
        FieldId::Text(edit.doc, edit.path.clone()),
        None,
        if state.rgb { "47, 111, 235" } else { "#2f6feb" },
        &written(chosen, state.rgb),
        &format!("{} value", edit.label),
    );
    b.stroke(field, b.px(radius::CONTROL), b.px(1.0), b.p.ink1.with_alpha(0.14));
    controls::button(b, kind, if state.rgb { "RGB" } else { "Hex" }, None, false, true, Action::Panel(Panel::Color(Command::Format)));
    y += value + b.px(12.0);

    let current = glaze_config::Color::parse(&anchor.current).map(|color| color.0);
    for (group, (name, list)) in rows.iter().enumerate() {
        if !name.is_empty() {
            y += apart;
            controls::text(b, Rect::new(x, y, inner, caption), name, 11.0, 500, b.p.ink3, Align::Start);
            y += caption;
        }
        b.group(key((id, "swatches", group)), |b| {
            for (i, rgb) in list.iter().enumerate() {
                let cell = Rect::new(x + step * (i % ACROSS) as f32, y + line * (i / ACROSS) as f32, step, line);
                swatch(b, key((id, group, i)), cell, *rgb, current == Some(*rgb), Action::Set(edit.clone(), json!(glaze_config::Color(*rgb).hex())));
            }
        });
        y += line * list.len().div_ceil(ACROSS) as f32;
    }
}

fn swatch(b: &mut B, k: glaze_ui::controls::Key, cell: Rect, rgb: [u8; 3], selected: bool, action: Action) {
    let grow = if b.hovered(k) { b.px(1.0) } else { 0.0 };
    let size = b.px(21.0) + grow * 2.0;
    let dot = Rect::new((cell.left + cell.right - size) / 2.0, (cell.top + cell.bottom - size) / 2.0, size, size);
    let color = Rgba::rgb8(rgb, 1.0);
    b.fill(dot, size / 2.0, color);
    // White on a white card, black on a black one.
    b.stroke(dot, size / 2.0, b.px(1.0), b.p.ink1.with_alpha(0.14));
    if selected {
        b.icon(dot, Icon::Check, 13.0, glaze_ui::theme::on(color));
    }
    let hex = glaze_config::Color(rgb).hex();
    b.hit_checked(k, cell, Role::RadioButton, &format!("{} {hex}", colors::color_name(rgb)), Some(selected), action, Behavior::Click);
    b.focus_ring(k, dot.inflate(b.px(2.0)), size / 2.0 + b.px(2.0));
}

/// The colors of the wallpaper `edit` is about: the one whose own look it changes, else the
/// one on the desktop.
fn wallpaper_colors(app: &App, edit: &Edit) -> Vec<[u8; 3]> {
    let subject = colors::subject(app, edit);
    let shown = || app.library.active().filter(|_| app.wallpaper_enabled() || app.fixture).map(|i| &app.library.items[i]);
    let place = match subject.or_else(shown) {
        Some(item) => item.dir.clone(),
        None => match super::specimens::windows_background().filter(|_| !app.wallpaper_enabled()) {
            Some(picture) => picture,
            None => return Vec::new(),
        },
    };
    let mut cache = state(app).picture.borrow_mut();
    if let Some((of, list)) = &*cache
        && *of == place
    {
        return list.clone();
    }
    // Still decoding: the next frame asks again.
    let image = match subject {
        Some(item) => super::specimens::wallpaper_image(app, item),
        None => super::specimens::wallpaper(app),
    };
    let Some(image) = image else { return Vec::new() };
    let list = picture_colors(&image, ACROSS);
    *cache = Some((place, list.clone()));
    list
}

/// Up to `most` clearly different colors of a picture, the ones that stand out first: common
/// colors and vivid ones both count.
pub fn picture_colors(image: &Image, most: usize) -> Vec<[u8; 3]> {
    let mut cells = std::collections::HashMap::<[u8; 3], (u32, [u32; 3])>::new();
    let every = (image.pixels.len() / 4 / 20_000).max(1);
    for pixel in image.pixels.chunks_exact(4).step_by(every).filter(|pixel| pixel[3] >= 128) {
        let rgb = [pixel[2], pixel[1], pixel[0]];
        let (count, sum) = cells.entry(rgb.map(|channel| channel >> 4)).or_default();
        *count += 1;
        for (sum, channel) in sum.iter_mut().zip(rgb) {
            *sum += u32::from(channel);
        }
    }
    let mut cells: Vec<_> = cells
        .into_values()
        .map(|(count, sum)| {
            let rgb = sum.map(|sum| (sum / count) as u8);
            let hsv = Hsv::from_rgb(rgb);
            ((count as f32).sqrt() * (0.12 + hsv.saturation * hsv.value), rgb)
        })
        .collect();
    cells.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut list: Vec<[u8; 3]> = Vec::new();
    for (_, rgb) in cells {
        if list.iter().all(|other| difference(*other, rgb) > 70.0) {
            list.push(rgb);
            if list.len() == most {
                break;
            }
        }
    }
    list
}

/// How different two colors look, about 0 to 765 (the "redmean" weighting).
fn difference(a: [u8; 3], b: [u8; 3]) -> f32 {
    let [r, g, blue] = [0, 1, 2].map(|i| f32::from(a[i]) - f32::from(b[i]));
    let red = (f32::from(a[0]) + f32::from(b[0])) / 2.0 / 256.0;
    ((2.0 + red) * r * r + 4.0 * g * g + (3.0 - red) * blue * blue).sqrt()
}

/// Dragging the card, and closing it when something else is pressed (which still happens).
pub fn event(app: &mut App, event: &Event) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
    let Some(card) = state(app).rect.get() else { return false };
    let Some(open) = state(app).open.as_ref() else { return false };
    match event {
        Event::Press(pointer, _) if !card.contains(pointer.at) => {
            // Its own button closes it by itself.
            let own = Action::Panel(Panel::PickColor(open.edit.clone()));
            if app.frame.targets.iter().rev().find(|t| t.visible.is_some_and(|r| r.contains(pointer.at))).is_none_or(|t| t.action != own) {
                close(app);
            }
            false
        }
        Event::Press(pointer, Button::Left) => {
            let grab = Action::Panel(Panel::Color(Command::Move));
            let hit = app.frame.targets.iter().rev().find(|t| t.visible.is_some_and(|r| r.contains(pointer.at)));
            if hit.is_none_or(|t| t.action != grab) {
                return false;
            }
            let from = (pointer.at, open.offset);
            state_mut(app).moving = Some(from);
            if let Some(window) = app.window {
                // SAFETY: our own window; released with the button.
                unsafe { SetCapture(window) };
            }
            true
        }
        Event::Press(_, Button::Right) | Event::Wheel(..) => card.contains(match event {
            Event::Press(pointer, _) | Event::Wheel(pointer, _) => pointer.at,
            _ => unreachable!(),
        }),
        Event::Move(pointer) => {
            let Some((from, offset)) = state(app).moving else { return false };
            let offset = (offset.0 + pointer.at.x - from.x, offset.1 + pointer.at.y - from.y);
            state_mut(app).open.as_mut().unwrap().offset = offset;
            app.dirty = true;
            true
        }
        Event::Release(..) | Event::CaptureLost if state(app).moving.is_some() => {
            state_mut(app).moving = None;
            if app.window.is_some() {
                // SAFETY: pairs with the SetCapture above.
                let _ = unsafe { ReleaseCapture() };
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_colors_are_read_the_ways_people_write_them() {
        for text in ["#2F6FEB", "2f6feb", " rgb(47, 111, 235) ", "47 111 235", "47,111,235"] {
            assert_eq!(read(text), Some([47, 111, 235]), "{text}");
        }
        assert_eq!(read("#26f"), Some([34, 102, 255]));
        for text in ["", "blue", "300, 0, 0", "#12345"] {
            assert_eq!(read(text), None, "{text}");
        }
    }

    #[test]
    fn the_card_stands_beside_its_row_inside_the_window() {
        let window = Rect::new(0.0, 48.0, 1280.0, 752.0);
        let size = (292.0, 460.0);
        let row = |top: f32| Rect::new(912.0, top, 352.0, 56.0);
        assert_eq!(place(window, row(100.0), size, 8.0).top, 164.0, "under it");
        assert_eq!(place(window, row(700.0), size, 8.0).bottom, 692.0, "over it");
        let beside = place(window, row(400.0), size, 8.0);
        assert_eq!(beside.right, 904.0, "at its left when neither fits");
        // A narrow panel has no side to use: the card covers the row but stays inside.
        let narrow = Rect::new(0.0, 48.0, 360.0, 572.0);
        let card = place(narrow, Rect::new(16.0, 300.0, 328.0, 56.0), size, 8.0);
        assert!(card.left >= 8.0 && card.right <= 352.0 && card.top >= 56.0 && card.bottom <= 612.0, "{card:?}");
    }

    #[test]
    fn a_pictures_colors_are_different_and_a_small_vivid_part_counts() {
        let mut pixels = [60u8, 50, 40, 255].repeat(900);
        pixels.extend([30u8, 60, 240, 255].repeat(60));
        pixels.extend([62u8, 52, 42, 255].repeat(100));
        let list = picture_colors(&Image { width: 1060, height: 1, pixels }, 9);
        assert_eq!(list.len(), 2, "{list:?}");
        assert!(list.contains(&[240, 60, 30]));
    }
}
