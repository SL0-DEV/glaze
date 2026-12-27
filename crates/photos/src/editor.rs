//! The editor: crop and turn, light, and drawing on a picture. It also marks up screenshots.
use crate::{
    app::{Message, Photos},
    edit::{self, Changes, Light},
};
use glaze_app::{
    Handle, Window,
    glaze_ui::{
        Cursor, Image, Op, Point, Rect, Rgba, Role, TextRole,
        el::{
            self, Align, El, Handled, Justify, KeyCode, PointerEvent, PointerPhase, Tx, col, el, grid, row, text,
            text_input, token,
        },
        icons::Icon,
    },
    icons,
    kit::{Button, ButtonKind, Dialog, Segmented, Slider},
    marks::{self, COLOURS, Grip, Mark, Paper, Shape, WIDTHS},
    parts::{self, TITLE, TitleBar},
    picture,
};
use std::{path::PathBuf, sync::Arc};

const PANEL: f32 = 272.0;
const MARGIN: f32 = 32.0;
/// How near a press must be to take hold of the crop frame.
const REACH: f32 = 14.0;
const RATIOS: [(&str, Option<f32>); 6] = [
    ("Free", None),
    ("Square", Some(1.0)),
    ("4 : 3", Some(4.0 / 3.0)),
    ("Display", None),
    ("16 : 9", Some(16.0 / 9.0)),
    ("9 : 16", Some(9.0 / 16.0)),
];
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Crop,
    Light,
    Draw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Move,
    Step,
    Pen,
    Marker,
    Arrow,
    Box,
    Text,
    Cover,
    Blur,
}

/// What a press on the picture is doing until it ends.
enum Held {
    Crop(Grip, Rect),
    Drawing,
    Moving(usize),
}

type Preview = (Arc<Image>, Changes);
pub struct Editor {
    worker: Option<glaze_app::Pool<Preview>>,
    pub before: bool,
    display: f32,
    history: bool,
    /// Where it came from; `None` for a picture that was never a file.
    pub path: Option<PathBuf>,
    pub original: Arc<Image>,
    /// Small enough to change light while a slider moves.
    draft: Arc<Image>,
    /// The draft with its light and turn, as shown.
    shown: Arc<Image>,
    pub changes: Changes,
    undo: Vec<Changes>,
    redo: Vec<Changes>,
    /// Which slider the last undo step belongs to: one drag is one step.
    sliding: Option<usize>,
    pub mode: Mode,
    ratio: usize,
    tool: Tool,
    colour: usize,
    width: usize,
    held: Option<Held>,
    chosen: Option<usize>,
    /// Text being typed, at its place.
    typing: Option<(Point, String)>,
    pub saving: bool,
    pub leaving: bool,
    pub checking: bool,
    pub proposals: Vec<glaze_app::ocr::Detail>,
}

impl Editor {
    pub fn new(path: Option<PathBuf>, image: Image, mode: Mode) -> Self {
        let changes = Changes::new((image.width, image.height));
        let original = Arc::new(image);
        let draft = if original.width.max(original.height) > 2400 {
            Arc::new(picture::fitted((*original).clone(), 1200, 1200))
        } else {
            original.clone()
        };
        Self {
            worker: None,
            before: false,
            display: 16. / 9.,
            history: false,
            path,
            shown: draft.clone(),
            draft,
            original,
            changes,
            undo: Vec::new(),
            redo: Vec::new(),
            sliding: None,
            mode,
            ratio: 0,
            tool: Tool::Arrow,
            colour: 0,
            width: 1,
            held: None,
            chosen: None,
            typing: None,
            saving: false,
            checking: false,
            proposals: vec![],
            leaving: false,
        }
    }
    pub fn attach(&mut self, h: &Handle<Message>, window: &Window) {
        self.worker = Some(glaze_app::Pool::new(
            h,
            "photo-preview",
            1,
            |(draft, changes): Preview, h| {
                let image = changes.develop(&draft);
                h.send(Message::Developed(draft, changes, image));
            },
        ));
        if let Some((x, y, w, h)) = window.placed() {
            use windows::Win32::{Foundation::POINT, Graphics::Gdi::*};
            // SAFETY: only queries the geometry of the monitor containing Photos.
            unsafe {
                let monitor = MonitorFromPoint(
                    POINT {
                        x: x + w / 2,
                        y: y + h / 2,
                    },
                    MONITOR_DEFAULTTONEAREST,
                );
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(monitor, &mut info).as_bool() {
                    let r = info.rcMonitor;
                    self.display = (r.right - r.left) as f32 / (r.bottom - r.top).max(1) as f32;
                }
            }
        }
    }
    pub fn developed(&mut self, draft: &Arc<Image>, changes: &Changes, image: Image) {
        if Arc::ptr_eq(&self.draft, draft) && self.changes.same_pixels(changes) {
            self.shown = Arc::new(image);
        }
    }
    fn ratio_value(&self) -> Option<f32> {
        if self.ratio == 3 {
            Some(self.display)
        } else {
            RATIOS[self.ratio].1
        }
    }
    pub fn reviewing(&self) -> bool {
        self.checking || !self.proposals.is_empty()
    }
    pub fn is_changed(&self) -> bool {
        self.changes != Changes::new((self.original.width, self.original.height)) || self.typing.is_some()
    }
    /// Remembers how things are before a change.
    fn step(&mut self) {
        if self.undo.len() >= 80 {
            self.undo.remove(0);
        }
        self.undo.push(self.changes.clone());
        self.redo.clear();
        self.sliding = None;
    }
    pub fn check(&mut self, handle: &Handle<Message>) {
        self.finish_text();
        self.checking = true;
        self.proposals.clear();
        let (original, changes) = (self.original.clone(), self.changes.clone());
        handle.spawn("private-details", move |h| {
            let image = changes.develop(&original);
            let result = glaze_app::ocr::read(&image).map(|words| glaze_app::ocr::private(&words));
            h.send(Message::Private(original, changes, result));
        });
    }
    pub fn accepts(&self, image: &Arc<Image>) -> bool {
        Arc::ptr_eq(&self.original, image)
    }
    fn covers(&self) -> impl Iterator<Item = Mark> + '_ {
        self.proposals.iter().filter(|d| d.selected).map(|d| {
            let b = d.bounds;
            Mark {
                shape: Shape::Cover(Point::new(b.left, b.top), Point::new(b.right, b.bottom)),
                colour: COLOURS[5].1,
                width: 1.,
                filled: false,
            }
        })
    }
    fn apply_covers(&mut self) {
        let covers: Vec<_> = self.covers().collect();
        if !covers.is_empty() {
            self.step();
            self.changes.marks.extend(covers);
        }
        self.proposals.clear();
    }
    fn develop(&mut self) {
        self.proposals.clear();
        if let Some(pool) = &self.worker {
            pool.keep(0);
            if !self.changes.leaves_pixels() {
                let mut changes = self.changes.clone();
                changes.marks.clear();
                pool.push((self.draft.clone(), changes));
                return;
            }
        }
        self.shown = if self.changes.leaves_pixels() {
            self.draft.clone()
        } else {
            Arc::new(self.changes.develop(&self.draft))
        };
    }
    pub fn undo(&mut self, back: bool) {
        self.typing = None;
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        if let Some(changes) = from.pop() {
            to.push(std::mem::replace(&mut self.changes, changes));
            self.chosen = None;
            self.sliding = None;
            self.develop();
        }
    }
    fn turn(&mut self, how: impl Fn(&mut Changes)) {
        self.finish_text();
        self.step();
        how(&mut self.changes);
        self.develop();
    }
    fn light(&mut self, index: usize, value: f32) {
        if self.sliding != Some(index) {
            self.step();
            self.sliding = Some(index);
        }
        match index {
            4 => self.changes.light.auto = value,
            5 => self.changes.angle = value,
            _ => *self.changes.light.values()[index].1 = value,
        }
        self.develop();
    }
    fn set_ratio(&mut self, index: usize) {
        self.ratio = index;
        if let Some(ratio) = self.ratio_value() {
            self.step();
            self.changes.crop = edit::shaped(self.changes.crop, ratio, self.changes.size);
        }
    }
    pub fn delete_mark(&mut self) -> bool {
        let Some(index) = self.chosen.take().filter(|i| *i < self.changes.marks.len()) else {
            return false;
        };
        self.step();
        self.changes.marks.remove(index);
        true
    }
    pub fn finish_text(&mut self) {
        if let Some((at, text)) = self.typing.take() {
            let mark = self.mark(Shape::Text(at, text.trim().into()));
            if !mark.is_speck() {
                self.step();
                self.changes.marks.push(mark);
            }
        }
    }
    fn mark(&self, shape: Shape) -> Mark {
        Mark {
            shape,
            colour: COLOURS[self.colour].1,
            width: marks::line_width(self.changes.size) * WIDTHS[self.width].1,
            filled: false,
        }
    }
    /// Makes the finished picture on a worker.
    pub fn finish(
        &mut self,
        handle: &Handle<Message>,
        then: impl FnOnce(anyhow::Result<Image>, &Handle<Message>) + Send + 'static,
    ) {
        self.finish_text();
        self.saving = true;
        let (changes, original) = (self.changes.clone(), self.original.clone());
        handle.spawn("glaze-finish", move |handle| then(changes.finish(&original), handle));
    }
    /// The part of the picture on show: all of it while cropping.
    fn area(&self) -> Rect {
        if self.mode == Mode::Crop {
            self.changes.whole()
        } else {
            self.changes.crop
        }
    }
    /// Where that part goes on the stage, and its scale.
    fn place(&self, window: &Window) -> (Rect, f32) {
        let (w, h) = stage_size(window);
        let area = self.area();
        let room = ((w - MARGIN * 2.0).max(1.0), (h - MARGIN * 2.0).max(1.0));
        // A small screenshot is enlarged a little, so there is something to draw on.
        let k = (room.0 / area.width())
            .min(room.1 / area.height())
            .min(2.0 / window.scale().max(1.0));
        let (width, height) = (area.width() * k, area.height() * k);
        (Rect::new((w - width) / 2.0, (h - height) / 2.0, width, height), k)
    }
}

fn stage_size(window: &Window) -> (f32, f32) {
    let (w, h) = window.size();
    ((w - PANEL).max(1.0), (h - TITLE).max(1.0))
}

pub fn view(m: &Photos, editor: &Editor) -> El<Photos> {
    let modes = Segmented::new("Edit", ["Crop", "Light", "Draw"], editor.mode as usize)
        .key("mode")
        .disabled(editor.reviewing())
        .on_change(|m: &mut Photos, index| {
            if let Some(editor) = &mut m.editor {
                editor.finish_text();
                editor.chosen = None;
                editor.mode = [Mode::Crop, Mode::Light, Mode::Draw][index];
            }
        })
        .build();
    let name = editor
        .path
        .as_ref()
        .and_then(|p| p.file_name())
        .map_or("Screenshot".into(), |n| n.to_string_lossy().into_owned());
    let undo = |glyph, label, back: bool, there: bool| {
        parts::enabled(
            parts::tool(glyph, label, move |m: &mut Photos| {
                if let Some(editor) = &mut m.editor {
                    editor.undo(back);
                }
            }),
            there,
        )
    };
    let compact = m.window.size().0 < 930.;
    let title = TitleBar::new(if compact { String::new() } else { name })
        .leading(parts::tool(Icon::ChevronLeft, "Leave the editor (Esc)", Photos::leave))
        .centre(row().w(if compact { 185. } else { 252. }).child(modes.w_full()))
        .trailing(undo(Icon::Undo, "Undo (Ctrl+Z)", true, !editor.undo.is_empty()))
        .trailing(undo(Icon::Redo, "Redo (Ctrl+Y)", false, !editor.redo.is_empty()))
        .trailing(parts::enabled(
            parts::tool(Icon::Copy, "Copy (Ctrl+C)", Photos::copy),
            !editor.reviewing(),
        ))
        .trailing(
            Button::new(if editor.saving { "Saving…" } else { "Save a copy" })
                .key("save")
                .disabled(editor.saving || editor.reviewing())
                .on_press(Photos::save_copy)
                .build(),
        );
    let mut panel = match editor.mode {
        Mode::Crop => crop_panel(editor),
        Mode::Light => light_panel(editor),
        Mode::Draw => draw_panel(editor),
    };
    if !editor.reviewing() {
        panel.push(
            Button::new(if editor.history {
                "Hide history".into()
            } else {
                format!("History   {}", editor.undo.len())
            })
            .kind(ButtonKind::Gray)
            .key("history")
            .disabled(editor.undo.is_empty() && !editor.history)
            .on_press(|m: &mut Photos| {
                if let Some(e) = &mut m.editor {
                    e.history = !e.history;
                }
            })
            .build(),
        );
        if editor.history {
            for (i, state) in editor.undo.iter().enumerate().rev() {
                let name = if i == 0 {
                    "Original"
                } else {
                    state.description(&editor.undo[i - 1])
                };
                panel.push(
                    Button::new(format!("{i}   {name}"))
                        .kind(ButtonKind::Gray)
                        .on_press(move |m: &mut Photos| {
                            if let Some(e) = &mut m.editor {
                                while e.undo.len() > i {
                                    e.undo(true);
                                }
                            }
                        })
                        .build(),
                );
            }
        }
        panel.push(
            text("Hold Space to see the original")
                .font(TextRole::Callout)
                .color(token::SECONDARY),
        );
    }
    let body = row()
        .h_full()
        .child(stage(m, editor).grow(1.0).min_w(0.0).h_full())
        .child(
            col()
                .key(format!("panel/{:?}", editor.mode))
                .w(PANEL)
                .h_full()
                .fill(parts::SIDE)
                .pad(20.0)
                .gap(if m.window.size().1 < 540. { 9. } else { 12. })
                .scroll(el::Axis::Vertical)
                .children(panel),
        );
    parts::page(&m.window, title, body).overlay(
        Dialog::new(
            "Discard your changes?",
            "The picture itself hasn't been touched.",
            |m: &mut Photos| {
                if let Some(editor) = &mut m.editor {
                    editor.leaving = false;
                }
            },
        )
        .key("discard")
        .confirm("Discard", |m: &mut Photos| m.close_editor())
        .destructive(true)
        .build()
        .open(editor.leaving),
    )
}

fn label(name: &'static str) -> El<Photos> {
    text(name)
        .font(TextRole::Subheadline)
        .color(token::SECONDARY)
        .role(Role::Heading)
        .label(name)
}

/// A labelled choice in a grid of them.
fn choice(
    key: String,
    name: &'static str,
    on: bool,
    inside: El<Photos>,
    press: impl Fn(&mut Editor) + 'static,
) -> El<Photos> {
    let cell = col()
        .key(key)
        .h(40.0)
        .radius(8.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .role(Role::Button)
        .label(name)
        .selected(on)
        .cascade_ink()
        .on_press(move |m: &mut Photos| {
            if let Some(editor) = &mut m.editor {
                press(editor);
            }
        })
        .child(inside);
    cell.fill(if on { parts::CHOSEN } else { token::FILL })
        .color(token::LABEL)
}

fn crop_panel(editor: &Editor) -> Vec<El<Photos>> {
    let ratios = RATIOS.iter().enumerate().map(|(i, (name, _))| {
        choice(
            format!("ratio/{i}"),
            name,
            i == editor.ratio,
            text(*name).font(TextRole::Callout),
            move |e| e.set_ratio(i),
        )
    });
    let turn = |glyph, name, how: fn(&mut Changes)| {
        choice(
            format!("turn/{name}"),
            name,
            false,
            el::icon(glyph).size(18.0),
            move |e| e.turn(how),
        )
        .tooltip(name)
    };
    let (w, h) = (
        editor.changes.crop.width().round(),
        editor.changes.crop.height().round(),
    );
    vec![
        label("Shape"),
        grid(3).gap(8.0).children(ratios),
        el().h(4.0),
        label("Turn"),
        grid(3)
            .gap(8.0)
            .child(turn(icons::TURN_LEFT, "Turn left", |c| c.turn(false)))
            .child(turn(icons::TURN_RIGHT, "Turn right", |c| c.turn(true)))
            .child(turn(icons::FLIP, "Mirror", Changes::flip)),
        el().h(4.0),
        text(format!("{w} × {h}")).color(token::SECONDARY),
        row()
            .align(Align::Center)
            .gap(12.)
            .child(straighten_dial(editor))
            .child(
                col()
                    .gap(4.)
                    .grow(1.)
                    .child(text("Straighten"))
                    .child(text(format!("{:.1}°", editor.changes.angle)).color(token::SECONDARY)),
            )
            .child(parts::enabled(
                parts::tool(Icon::Refresh, "Reset angle", |m: &mut Photos| {
                    if let Some(e) = &mut m.editor {
                        e.light(5, 0.);
                    }
                }),
                editor.changes.angle != 0. && editor.changes.marks.is_empty(),
            )),
    ]
}

fn straighten_dial(editor: &Editor) -> El<Photos> {
    use std::f32::consts::PI;
    let limit = 0.75 * PI;
    let angle = editor.changes.angle;
    let theta = angle * limit / 15.;
    let locked = !editor.changes.marks.is_empty();
    let adjust = |m: &mut Photos, v: f32| {
        if let Some(e) = &mut m.editor
            && e.changes.marks.is_empty()
        {
            let value = (v.clamp(-15., 15.) * 10.).round() / 10.;
            if value != e.changes.angle {
                e.light(5, value);
            }
        }
    };
    el().size(60.)
        .key("straighten")
        .role(Role::Slider)
        .label("Straighten")
        .range(-15., 15., 0.1, angle as f64)
        .value(format!("{angle:.1}°"))
        .focusable()
        .tooltip(if locked {
            "Undo marks to adjust the angle"
        } else {
            "Drag to straighten or use the arrow keys"
        })
        .disabled(locked)
        .on_drag(move |m, x, y| {
            let r = (x - 0.5).atan2(0.5 - y);
            if (x - 0.5).hypot(y - 0.5) > 0.12 {
                adjust(m, r * 15. / limit);
            }
        })
        .on_key(move |m, key, tx| {
            let step = if tx.modifiers().shift { 1. } else { 0.1 };
            let value = match key {
                KeyCode::LEFT | KeyCode::DOWN => angle - step,
                KeyCode::RIGHT | KeyCode::UP => angle + step,
                KeyCode::HOME => 0.,
                _ => return Handled::No,
            };
            adjust(m, value);
            Handled::Yes
        })
        .child(
            el::arc(0.)
                .size(52.)
                .absolute(4., 4.)
                .arc_angle(-limit)
                .arc_span(0.75)
                .stroke(4.)
                .track(token::FILL),
        )
        .child(el().absolute(29., 11.).w(2.).h(7.).radius(1.).fill(token::TERTIARY))
        .child(
            el().absolute(25. + 24. * theta.sin(), 25. - 24. * theta.cos())
                .size(10.)
                .radius(5.)
                .fill(if locked { token::TERTIARY } else { token::ACCENT }),
        )
}

fn light_panel(editor: &Editor) -> Vec<El<Photos>> {
    let mut light = editor.changes.light;
    let mut rows = Vec::new();
    rows.push(
        row()
            .align(Align::Center)
            .child(
                Button::new("Auto")
                    .kind(ButtonKind::Gray)
                    .key("auto")
                    .on_press(|m: &mut Photos| {
                        if let Some(e) = &mut m.editor {
                            e.light(4, 1.);
                        }
                    })
                    .build(),
            )
            .child(text(format!("Strength   {:.0}%", light.auto * 100.)).color(token::SECONDARY))
            .justify(Justify::Between),
    );
    rows.push(
        Slider::new("Auto strength", light.auto)
            .key("strength")
            .on_change(|m: &mut Photos, v| {
                if let Some(e) = &mut m.editor {
                    e.light(4, v);
                }
            })
            .build(),
    );
    rows.push(
        grid(3).gap(5.).children(
            [
                (
                    "Soft",
                    Light {
                        contrast: -0.15,
                        saturation: -0.10,
                        exposure: 0.08,
                        ..Light::default()
                    },
                ),
                (
                    "Warm",
                    Light {
                        warmth: 0.42,
                        exposure: 0.04,
                        ..Light::default()
                    },
                ),
                (
                    "Mono",
                    Light {
                        saturation: -1.,
                        contrast: 0.19,
                        ..Light::default()
                    },
                ),
            ]
            .into_iter()
            .map(|(name, preset)| {
                choice(
                    format!("look/{name}"),
                    name,
                    light == preset,
                    text(name).font(TextRole::Callout),
                    move |e| e.turn(|c| c.light = preset),
                )
            }),
        ),
    );
    for (i, (name, value)) in light.values().into_iter().enumerate() {
        let value = *value;
        let shown = (value * 100.0).round();
        rows.push(
            col()
                .gap(2.0)
                .child(
                    row().align(Align::Center).child(text(name).grow(1.0)).child(
                        text(if shown == 0.0 {
                            "0".into()
                        } else {
                            format!("{shown:+.0}")
                        })
                        .font(TextRole::Callout)
                        .color(token::SECONDARY),
                    ),
                )
                .child(
                    Slider::new(name, (value + 1.0) / 2.0)
                        .key(format!("light/{i}"))
                        .step(0.005)
                        .from_middle()
                        .on_change(move |m: &mut Photos, value| {
                            if let Some(editor) = &mut m.editor {
                                // The middle holds a little, so nothing is an easy place to stop.
                                let value = value * 2.0 - 1.0;
                                editor.light(i, if value.abs() < 0.03 { 0.0 } else { value });
                            }
                        })
                        .build(),
                ),
        );
    }
    let plain = editor.changes.light == Light::default();
    rows.push(
        Button::new("Reset")
            .key("reset-light")
            .kind(ButtonKind::Gray)
            .disabled(plain)
            .on_press(|m: &mut Photos| {
                if let Some(editor) = &mut m.editor {
                    editor.turn(|c| c.light = Light::default());
                }
            })
            .build(),
    );
    rows
}

fn draw_panel(editor: &Editor) -> Vec<El<Photos>> {
    let tools = [
        (Tool::Arrow, icons::ARROW, "Arrow"),
        (Tool::Box, icons::SQUARE, "Box"),
        (Tool::Pen, Icon::Edit, "Pen"),
        (Tool::Marker, icons::HIGHLIGHTER, "Highlight"),
        (Tool::Text, icons::TEXT, "Text"),
        (Tool::Blur, icons::BLUR, "Blur"),
        (Tool::Cover, Icon::Lock, "Solid cover"),
        (Tool::Step, Icon::Info, "Numbered step"),
        (Tool::Move, Icon::Pointer, "Move"),
    ]
    .map(|(tool, glyph, name)| {
        let symbol = if tool == Tool::Step {
            text("①")
        } else {
            el::icon(glyph).size(18.)
        };
        choice(format!("tool/{name}"), name, tool == editor.tool, symbol, move |e| {
            e.finish_text();
            e.chosen = None;
            e.tool = tool;
        })
        .tooltip(match tool {
            Tool::Blur | Tool::Cover => {
                "Blur and pixels can sometimes be reversed. A solid cover removes the detail in the saved copy."
            }
            _ => name,
        })
    });
    let colours = COLOURS.iter().enumerate().map(|(i, (name, colour))| {
        let on = i == editor.colour;
        el().key(format!("colour/{name}"))
            .size(28.0)
            .radius(14.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .role(Role::RadioButton)
            .label(*name)
            .checked(on)
            .border(2.0, if on { token::ACCENT } else { Rgba::TRANSPARENT.into() })
            .on_press(move |m: &mut Photos| {
                if let Some(editor) = &mut m.editor {
                    editor.colour = i;
                    editor.restyle();
                }
            })
            .child(el().size(18.0).radius(9.0).fill(*colour).border(1.0, token::SEPARATOR))
    });
    let mut rows = vec![label("Tool"), grid(3).gap(8.0).children(tools)];
    if editor.proposals.is_empty() {
        rows.push(
            Button::new(if editor.checking {
                "Reading text…"
            } else {
                "Cover private details"
            })
            .key("privacy")
            .icon(Icon::Lock)
            .disabled(editor.checking)
            .on_press(|m: &mut Photos| {
                if let Some(e) = &mut m.editor {
                    e.check(&m.handle);
                }
            })
            .build(),
        );
    }
    if !editor.proposals.is_empty() {
        rows.clear();
        rows.push(label("Cover private details"));
        rows.push(
            text("Check each box on the picture. Some details may be missed.")
                .wrap(3)
                .color(token::SECONDARY),
        );
        for (i, d) in editor.proposals.iter().enumerate() {
            rows.push(
                glaze_app::kit::Checkbox::new(format!("{}  {}", i + 1, d.kind), d.selected)
                    .key(format!("cover/{i}"))
                    .on_toggle(move |m: &mut Photos| {
                        if let Some(d) = m.editor.as_mut().and_then(|e| e.proposals.get_mut(i)) {
                            d.selected = !d.selected;
                        }
                    })
                    .build(),
            );
        }
        rows.push(
            Button::new("Apply covers")
                .key("apply-covers")
                .disabled(!editor.proposals.iter().any(|d| d.selected))
                .on_press(|m: &mut Photos| {
                    if let Some(e) = &mut m.editor {
                        e.apply_covers();
                    }
                })
                .build(),
        );
        rows.push(
            Button::new("Cancel")
                .kind(ButtonKind::Gray)
                .on_press(|m: &mut Photos| {
                    if let Some(e) = &mut m.editor {
                        e.proposals.clear();
                    }
                })
                .build(),
        );
        return rows;
    }
    if editor.tool != Tool::Blur {
        rows.extend([
            el().h(4.0),
            label("Color"),
            row().gap(3.0).children(colours),
            el().h(4.0),
            label("Width"),
            Segmented::new("Width", WIDTHS.map(|(name, _)| name), editor.width)
                .key("width")
                .on_change(|m: &mut Photos, index| {
                    if let Some(editor) = &mut m.editor {
                        editor.width = index;
                        editor.restyle();
                    }
                })
                .build(),
        ]);
    } else {
        rows.push(
            text("Blur can be reversed. Use Solid cover for private details.")
                .wrap(3)
                .color(token::SECONDARY),
        );
    }
    if editor.chosen.is_some() {
        rows.push(
            Button::new("Delete mark")
                .key("delete-mark")
                .kind(ButtonKind::Destructive)
                .on_press(|m: &mut Photos| {
                    if let Some(editor) = &mut m.editor {
                        editor.delete_mark();
                    }
                })
                .build(),
        );
    }
    rows
}

impl Editor {
    /// Gives the chosen mark the current colour and width.
    fn restyle(&mut self) {
        let style = self.mark(Shape::Pen(Vec::new()));
        if let Some(index) = self.chosen.filter(|i| *i < self.changes.marks.len()) {
            self.step();
            let mark = &mut self.changes.marks[index];
            (mark.colour, mark.width) = (style.colour, style.width);
        }
    }
}

fn stage(m: &Photos, editor: &Editor) -> El<Photos> {
    if editor.before {
        return el()
            .fill(parts::STAGE)
            .pad(MARGIN)
            .child(el::image(editor.draft.clone()).w_full().h_full());
    }
    let (frame, k) = editor.place(&m.window);
    let area = editor.area();
    let s = m.window.scale();
    let paper = Paper {
        picture: &editor.shown,
        full: editor.changes.size,
        origin: Point::new((frame.left - area.left * k) * s, (frame.top - area.top * k) * s),
        k: k * s,
    };
    let mut ops = Vec::new();
    for mark in marks::ordered(&editor.changes.marks) {
        mark.draw(&mut ops, &paper);
    }
    if editor.mode == Mode::Draw {
        for mark in editor.covers() {
            mark.draw(&mut ops, &paper);
        }
    }
    // Marks end where the picture does.
    let cut = Rect::new(frame.left * s, frame.top * s, frame.width() * s, frame.height() * s);
    let mut over = vec![Op::Clipped {
        rect: cut,
        ops: ops.into(),
    }];
    if let Some(mark) = editor.chosen.and_then(|i| editor.changes.marks.get(i)) {
        let b = mark.bounds();
        over.push(Op::Stroke {
            rect: Rect::new(
                paper.origin.x + b.left * paper.k,
                paper.origin.y + b.top * paper.k,
                b.width() * paper.k,
                b.height() * paper.k,
            )
            .inflate(4.0 * s),
            radius: 6.0 * s,
            width: 1.5 * s,
            color: Rgba::new(0.35, 0.62, 1.0, 1.0),
        });
    }
    if editor.mode == Mode::Crop {
        let c = editor.changes.crop;
        let crop = Rect::new(
            paper.origin.x + c.left * paper.k,
            paper.origin.y + c.top * paper.k,
            c.width() * paper.k,
            c.height() * paper.k,
        );
        crop_frame(
            &mut over,
            cut,
            crop,
            s,
            editor.held.is_some() || editor.changes.angle.abs() > 0.01,
        );
    }
    let over: Arc<[Op]> = over.into();
    let size = (editor.changes.size.0 * k, editor.changes.size.1 * k);
    let mut stage = el()
        .key("canvas")
        .clip()
        .fill(parts::STAGE)
        .cursor(match (editor.mode, editor.tool) {
            (Mode::Light, _) => Cursor::Arrow,
            (Mode::Crop, _) | (_, Tool::Move) => Cursor::Move,
            (_, Tool::Text) => Cursor::Text,
            _ => Cursor::Crosshair,
        })
        .on_pointer(pointer)
        .child(
            el().absolute(frame.left, frame.top)
                .w(frame.width())
                .h(frame.height())
                .clip()
                .child(
                    el::image(editor.shown.clone())
                        .role(Role::Image)
                        .label("The picture as edited")
                        .absolute(-area.left * k, -area.top * k)
                        .w(size.0)
                        .h(size.1),
                ),
        )
        .child(
            el::paint(move |f, rect, _| {
                for op in over.iter() {
                    let mut op = op.clone();
                    op.translate(rect.left, rect.top);
                    f.push(op);
                }
            })
            .absolute(0.0, 0.0)
            .w_full()
            .h_full(),
        );
    if let Some((at, typed)) = &editor.typing {
        // As wide as what is typed, with room for the next letter.
        let style = editor.mark(Shape::Text(*at, format!("{typed}mm").into()));
        let wide = (style.bounds().width() * k).max(90.0);
        stage = stage.child(
            text_input("typing")
                .value(typed.as_str())
                .label("Text")
                .placeholder("Text")
                .weight(600)
                .text_size((style.text_size() * k).max(9.0))
                .focus_ring(false)
                .color(style.colour)
                .absolute(frame.left + (at.x - area.left) * k, frame.top + (at.y - area.top) * k)
                .w(wide)
                .on_input(|m: &mut Photos, text| {
                    if let Some((_, typed)) = m.editor.as_mut().and_then(|e| e.typing.as_mut()) {
                        *typed = text.into();
                    }
                })
                .on_submit(|m: &mut Photos, _| {
                    if let Some(editor) = &mut m.editor {
                        editor.finish_text();
                    }
                }),
        );
    }
    stage
}

/// The frame that stays, with what goes away darkened. Everything is in device pixels.
fn crop_frame(ops: &mut Vec<Op>, all: Rect, crop: Rect, s: f32, held: bool) {
    let shade = Rgba::new(0.0, 0.0, 0.0, 0.55);
    let white = Rgba::new(1.0, 1.0, 1.0, 1.0);
    for rect in [
        Rect {
            bottom: crop.top,
            ..all
        },
        Rect {
            top: crop.bottom,
            ..all
        },
        Rect {
            top: crop.top,
            bottom: crop.bottom,
            right: crop.left,
            ..all
        },
        Rect {
            top: crop.top,
            bottom: crop.bottom,
            left: crop.right,
            ..all
        },
    ] {
        if !rect.is_empty() {
            ops.push(Op::Fill {
                rect,
                radius: 0.0,
                color: shade,
            });
        }
    }
    ops.push(Op::Stroke {
        rect: crop,
        radius: 0.0,
        width: s.max(1.0),
        color: white.with_alpha(0.9),
    });
    if held {
        for third in [1.0, 2.0] {
            let (x, y) = (
                crop.left + crop.width() * third / 3.0,
                crop.top + crop.height() * third / 3.0,
            );
            let line = |from, to| Op::Line {
                from,
                to,
                width: s.max(1.0),
                color: white.with_alpha(0.45),
            };
            ops.push(line(Point::new(x, crop.top), Point::new(x, crop.bottom)));
            ops.push(line(Point::new(crop.left, y), Point::new(crop.right, y)));
        }
    }
    let (thick, long) = (3.0 * s, (20.0 * s).min(crop.width() / 3.0).min(crop.height() / 3.0));
    let mut bar = |x: f32, y: f32, w: f32, h: f32| {
        ops.push(Op::Fill {
            rect: Rect::new(x, y, w, h),
            radius: thick / 2.0,
            color: white,
        });
    };
    for (x, inward) in [(crop.left, 1.0f32), (crop.right, -1.0)] {
        for (y, down) in [(crop.top, 1.0f32), (crop.bottom, -1.0)] {
            // Each corner is an L outside the frame.
            let (ox, oy) = (x - inward * thick / 2.0, y - down * thick / 2.0);
            bar(ox.min(ox + inward * long), oy - thick / 2.0, long, thick);
            bar(ox - thick / 2.0, oy.min(oy + down * long), thick, long);
        }
    }
}

fn pointer(m: &mut Photos, e: &PointerEvent, tx: &mut Tx) -> bool {
    let Some(editor) = &mut m.editor else { return false };
    if editor.reviewing() {
        return false;
    }
    if editor.before {
        return false;
    }
    let (frame, k) = editor.place(&m.window);
    let area = editor.area();
    let at = Point::new(
        (e.local.x - frame.left) / k + area.left,
        (e.local.y - frame.top) / k + area.top,
    );
    match (e.phase, editor.mode) {
        (PointerPhase::Hover, _) | (_, Mode::Light) => false,
        (PointerPhase::Down, Mode::Crop) => {
            let Some(grip) = marks::grip(editor.changes.crop, at, REACH / k) else {
                return false;
            };
            editor.step();
            editor.held = Some(Held::Crop(grip, editor.changes.crop));
            true
        }
        (PointerPhase::Down, Mode::Draw) => {
            let typing = editor.typing.is_some();
            editor.finish_text();
            editor.press(at, typing, tx);
            true
        }
        (PointerPhase::Move, _) => {
            tx.instant();
            match editor.held {
                Some(Held::Crop(grip, start)) => {
                    let travel = e.travel();
                    let ratio = editor.ratio_value();
                    editor.changes.crop =
                        marks::drag(start, grip, (travel.x / k, travel.y / k), ratio, editor.changes.size);
                }
                Some(Held::Drawing) => {
                    if let Some(mark) = editor.changes.marks.last_mut() {
                        mark.shape.extend(at, e.mods.shift);
                    }
                }
                Some(Held::Moving(index)) => {
                    if let Some(mark) = editor.changes.marks.get_mut(index) {
                        mark.shape.shift(e.delta.x / k, e.delta.y / k);
                    }
                }
                None => return false,
            }
            true
        }
        (PointerPhase::Up, _) => {
            // The last stretch may come with the release itself.
            if let (Some(Held::Drawing), Some(mark)) = (&editor.held, editor.changes.marks.last_mut()) {
                mark.shape.extend(at, e.mods.shift);
            }
            editor.release()
        }
        (PointerPhase::Cancel, _) => editor.release(),
    }
}

impl Editor {
    fn press(&mut self, at: Point, was_typing: bool, tx: &mut Tx) {
        let shape = match self.tool {
            Tool::Text => {
                // A press beside the text being typed ends it, rather than starting another.
                if !was_typing {
                    let size = self.mark(Shape::Pen(Vec::new())).text_size();
                    self.typing = Some((Point::new(at.x, at.y - size * 0.7), String::new()));
                    tx.focus("typing");
                }
                return;
            }
            Tool::Move => {
                self.chosen = self.changes.marks.iter().rposition(|mark| mark.bounds().contains(at));
                if let Some(index) = self.chosen {
                    self.step();
                    self.held = Some(Held::Moving(index));
                }
                return;
            }
            Tool::Step => Shape::Step(at, marks::next_step(&self.changes.marks)),
            Tool::Pen => Shape::Pen(vec![at]),
            Tool::Marker => Shape::Marker(at, at),
            Tool::Arrow => Shape::Arrow(at, at),
            Tool::Box => Shape::Box(at, at),
            Tool::Cover => Shape::Cover(at, at),
            Tool::Blur => Shape::Blur(at, at),
        };
        self.step();
        let mark = self.mark(shape);
        self.changes.marks.push(mark);
        self.held = Some(Held::Drawing);
    }
    fn release(&mut self) -> bool {
        let Some(held) = self.held.take() else { return false };
        // A press that changed nothing isn't a step to undo.
        let speck = matches!(held, Held::Drawing) && self.changes.marks.last().is_some_and(Mark::is_speck);
        if (speck || self.undo.last() == Some(&self.changes))
            && let Some(before) = self.undo.pop()
        {
            self.changes = before;
        }
        true
    }
}

pub fn keys(m: &mut Photos, key: KeyCode, tx: &mut Tx) -> Handled {
    let mods = tx.modifiers();
    let Some(editor) = &mut m.editor else {
        return Handled::No;
    };
    if editor.reviewing() {
        if key == KeyCode::ESCAPE {
            editor.proposals.clear();
            return Handled::Yes;
        }
        return Handled::No;
    }
    let letter = |c| key == KeyCode::of(c);
    if key == KeyCode::SPACE && editor.typing.is_none() {
        editor.before = true;
    } else if key == KeyCode::ESCAPE {
        if editor.typing.take().is_none() {
            m.leave();
        }
    } else if key == KeyCode::DELETE || key == KeyCode::BACKSPACE {
        return editor.delete_mark().into();
    } else if !mods.ctrl {
        return Handled::No;
    } else if letter('Z') {
        editor.undo(!mods.shift);
    } else if letter('Y') {
        editor.undo(false);
    } else if letter('C') {
        m.copy();
    } else if letter('S') {
        m.save_copy();
    } else {
        return Handled::No;
    }
    Handled::Yes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> Editor {
        let image = Image {
            width: 200,
            height: 100,
            pixels: [90, 90, 90, 255].repeat(200 * 100),
        };
        Editor::new(None, image, Mode::Draw)
    }

    #[test]
    fn private_covers_are_opt_in_and_undo_together() {
        use glaze_app::ocr::{Word, private};
        let mut e = editor();
        let words: Vec<_> = [
            "a@example.com",
            "4111 1111 1111 1111",
            "4111 1111 1111 1112",
            "+1-202-555-0188",
            "token:",
            "ghp_example",
        ]
        .into_iter()
        .enumerate()
        .map(|(line, s)| Word {
            line,
            text: s.into(),
            bounds: Rect::new(20., line as f32 * 16., 80., 12.),
        })
        .collect();
        e.proposals = private(&words);
        assert_eq!(e.proposals.len(), 5);
        assert!(!e.is_changed());
        e.proposals[0].selected = false;
        e.apply_covers();
        assert_eq!(e.changes.marks.len(), 4);
        let result = e.changes.finish(&e.original).unwrap();
        assert_eq!(result.pixel(40, 6), e.original.pixel(40, 6));
        assert!(result.pixel(40, 22)[0] < 32);
        e.undo(true);
        assert!(!e.is_changed());
    }

    #[test]
    fn a_slider_drag_is_one_step_and_undo_returns_the_untouched_picture() {
        let mut e = editor();
        for value in [0.1, 0.2, 0.4] {
            e.light(0, value);
        }
        e.light(1, 0.3);
        assert_eq!(e.undo.len(), 2);
        assert_ne!(e.shown.pixels, e.draft.pixels);
        e.undo(true);
        assert_eq!((e.changes.light.exposure, e.changes.light.contrast), (0.4, 0.0));
        e.undo(true);
        assert!(!e.is_changed());
        assert_eq!(e.shown.pixels, e.draft.pixels);
        e.undo(false);
        assert_eq!(e.changes.light.exposure, 0.4);
    }

    #[test]
    fn a_click_that_draws_nothing_leaves_nothing_behind() {
        let mut e = editor();
        let mut tx = Tx::default();
        e.press(Point::new(20.0, 20.0), false, &mut tx);
        assert!(e.release());
        assert!(!e.is_changed() && e.undo.is_empty());
        e.press(Point::new(20.0, 20.0), false, &mut tx);
        e.changes.marks[0].shape.extend(Point::new(90.0, 60.0), false);
        e.release();
        assert_eq!((e.changes.marks.len(), e.undo.len()), (1, 1));
        // Taken hold of and dropped again: still one step.
        e.tool = Tool::Move;
        e.press(Point::new(50.0, 40.0), false, &mut tx);
        assert_eq!(e.chosen, Some(0));
        e.release();
        assert_eq!(e.undo.len(), 1);
        assert!(e.delete_mark() && e.changes.marks.is_empty());
        e.undo(true);
        assert_eq!(e.changes.marks.len(), 1);
    }

    #[test]
    fn typed_text_becomes_a_mark_only_when_there_is_some() {
        let mut e = editor();
        e.typing = Some((Point::new(5.0, 5.0), "  ".into()));
        e.finish_text();
        assert!(e.changes.marks.is_empty());
        e.typing = Some((Point::new(5.0, 5.0), "Here ".into()));
        e.finish_text();
        assert!(matches!(&e.changes.marks[0].shape, Shape::Text(_, text) if &**text == "Here"));
    }
}
