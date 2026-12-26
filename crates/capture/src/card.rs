//! What is left in the corner after a capture: a look at it, and what one may want next. It
//! never takes the keyboard, and goes by itself unless the pointer is on it.
use crate::codes::CodeAction;
use glaze_app::{
    Model, Window,
    glaze_ui::{
        Cursor, Image, Rgba, Role, ShadowLevel, TextRole,
        el::{self, Align, El, Justify, Paint, Transition, col, el, row, text, token},
        icons::Icon,
    },
    kit::{Button, ButtonKind, Menu, MenuItem},
    parts,
};
use std::{path::PathBuf, sync::Arc, time::Duration};

/// The card's window: the card, and room around it for its shadow and its way in.
pub const SIZE: (f32, f32) = (348.0, 360.0);
const MARGIN: f32 = 24.0;
const LOOK: (f32, f32) = (276.0, 172.0);
const STAYS: Duration = Duration::from_secs(6);

/// How large a capture is on the card, in device pixels: all of it, and never enlarged.
pub fn look_size(w: f32, h: f32, scale: f32) -> (u32, u32) {
    let k = (LOOK.0 * scale / w).min(LOOK.1 * scale / h).min(1.0);
    ((w * k).round().max(1.0) as u32, (h * k).round().max(1.0) as u32)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Edit,
    Describe,
    Suggest,
    Copy,
    Reveal,
    /// Keeps the saved file on the shelf.
    Shelve,
    Delete,
    Drag,
    Pin,
    /// The window it is of, or that piece of it, live and on top.
    Live,
    Text,
    Snippet(usize),
    Code(usize, CodeAction),
    History,
    CloseAll,
}

pub struct Card {
    window: Window,
    /// The capture at the card's size.
    pub small: Option<Arc<Image>>,
    pub assist: bool,
    pub stacked: bool,
    pub compact: bool,
    pub reading: Option<String>,
    pub snippets: Vec<(&'static str, String)>,
    pub limit: Option<u32>,
    /// It is of a window, which can be kept on top live.
    pub live: bool,
    pub codes: Vec<String>,
    pub show_codes: bool,
    pub dropped: Vec<PathBuf>,
    menu: bool,
    /// What happened to it, in a few words.
    line: Arc<str>,
    pub saved: Option<PathBuf>,
    pub act: Option<Act>,
    shown: bool,
    hover: bool,
}

impl Card {
    pub fn new(small: Option<Image>) -> Self {
        Self {
            window: Window::default(),
            small: small.map(Arc::new),
            line: "Saving…".into(),
            saved: None,
            act: None,
            assist: false,
            reading: None,
            snippets: vec![],
            stacked: false,
            compact: false,
            menu: false,
            limit: None,
            live: false,
            codes: vec![],
            show_codes: false,
            dropped: vec![],
            shown: false,
            hover: false,
        }
    }
    pub fn show(&mut self) {
        self.shown = true;
    }
    pub fn leave(&mut self) {
        self.shown = false;
    }
    /// It is on its way out, or gone.
    pub fn left(&self) -> bool {
        !self.shown
    }
    pub fn hover(&mut self, on: bool) -> bool {
        std::mem::replace(&mut self.hover, on) != on
    }
    pub fn say(&mut self, line: impl Into<Arc<str>>) {
        self.line = line.into();
    }

    /// Says that these words were copied, and offers the parts of them one may want alone.
    pub fn read(&mut self, words: &[glaze_app::ocr::Word]) {
        let all = glaze_app::ocr::text(words);
        self.snippets = glaze_app::ocr::snippets(words);
        if all.contains('\n') {
            self.snippets.insert(0, ("as one line", all.lines().collect::<Vec<_>>().join(" ")));
        }
        self.reading = Some(all.chars().take(2000).collect());
        self.say(format!("Copied {}", parts::counted(words.len(), "word", "words")));
    }

    fn code_list(&self) -> El<Self> {
        let mut list = col().key("codes").w(LOOK.0).h(LOOK.1).gap(10.).scroll(el::Axis::Vertical);
        for (i, code) in self.codes.iter().enumerate() {
            let button = |label, action| {
                Button::new(label)
                    .kind(if action == CodeAction::Open { ButtonKind::Filled } else { ButtonKind::Tinted })
                    .key(format!("code/{i}/{action:?}"))
                    .on_press(move |m: &mut Self| m.act = Some(Act::Code(i, action)))
                    .build()
            };
            let mut actions = row().gap(6.);
            let value = if let Some((name, password)) = crate::codes::wifi(code) {
                actions = actions.child(button("Copy name", CodeAction::Name));
                if !password.is_empty() {
                    actions = actions.child(button("Copy password", CodeAction::Password));
                }
                format!("Join Wi-Fi · {name}")
            } else {
                if crate::codes::link(code) {
                    actions = actions.child(button("Open link", CodeAction::Open));
                }
                actions = actions.child(button("Copy", CodeAction::Copy));
                code.clone()
            };
            list = list.child(
                col().w(260.).gap(6.)
                    .child(text(value).wrap(code.len().max(1)).color(token::LABEL))
                    .child(actions),
            );
        }
        list
    }
}

impl Model for Card {
    type Message = ();
    fn window(&mut self) -> &mut Window {
        &mut self.window
    }
    fn message(&mut self, (): ()) {}
    fn view(&self) -> El<Self> {
        let root = el().w_full().h_full();
        if !self.shown {
            return root;
        }
        let tool = |glyph, label, act: Act| parts::tool(glyph, label, move |m: &mut Self| m.act = Some(act));
        let mut menu = Menu::new().on_dismiss(|m: &mut Self| m.menu = false);
        let item = |label, glyph, act| {
            MenuItem::new(label)
                .icon(glyph)
                .on_press(move |m: &mut Self| m.act = Some(act))
        };
        if self.small.is_some() {
            menu = menu
                .item(item("Edit", Icon::Edit, Act::Edit))
                .item(item("Copy", Icon::Copy, Act::Copy))
                .item(item("Pin on top", Icon::Pin, Act::Pin));
            if self.live {
                menu = menu.item(item("Keep it live on top", Icon::Eye, Act::Live));
            }
            menu = menu
                .item(item("Copy text", crate::picker::TEXT, Act::Text));
        }
        if self.small.is_some() && self.assist {
            menu = menu.item(item("Describe…", Icon::Sparkles, Act::Describe));
            if self.saved.is_some() {
                menu = menu.item(item("Suggest a name…", Icon::Edit, Act::Suggest));
            }
        }
        if self.saved.is_some() {
            menu = menu
                .item(item("Keep on the shelf", Icon::Layers, Act::Shelve))
                .item(item("Show in folder", Icon::Folder, Act::Reveal))
                .item(item("Move to Recycle Bin", Icon::Delete, Act::Delete));
        }
        menu = menu.item(item("History", Icon::Clock, Act::History));
        if self.stacked {
            menu = menu.item(item("Close all", Icon::Close, Act::CloseAll));
        }
        let mut foot = row().h(36.0).gap(2.0).align(Align::Center);
        let look = self.small.as_ref().map(|small| {
            let (w, h) = if self.compact { (50., 36.) } else { LOOK };
            let k = (w / small.width as f32)
                .min(h / small.height as f32)
                .min(1. / self.window.scale().max(1.));
            el().key("look")
                .w(w)
                .h(h)
                .radius(8.)
                .clip()
                .fill(parts::STAGE)
                .align(Align::Center)
                .justify(Justify::Center)
                .role(Role::Button)
                .label("Double-click to edit")
                .cursor(Cursor::Grab)
                .tooltip("Double-click to edit or drag to share")
                .on_pointer(|m: &mut Self, e, _| {
                    use el::PointerPhase::*;
                    if e.button == glaze_app::glaze_ui::Button::Right && e.phase == Down {
                        m.menu = true;
                        return true;
                    }
                    if e.button != glaze_app::glaze_ui::Button::Left {
                        return false;
                    }
                    match e.phase {
                        Down if e.clicks == 2 => m.act = Some(Act::Edit),
                        Move if e.travel().x > 42. => m.leave(),
                        Move if m.saved.is_some() && (e.travel().x < -6. || e.travel().y.abs() > 6.) => {
                            m.act = Some(Act::Drag)
                        }
                        _ => return false,
                    }
                    true
                })
                .child(
                    el::image(small.clone())
                        .w(small.width as f32 * k)
                        .h(small.height as f32 * k),
                )
        });
        let mut card = col()
            .key("card")
            .w(LOOK.0 + 24.0)
            .pad(12.)
            .gap(8.)
            .radius(14.)
            .fill(Paint::Theme(|t| t.color.elevated.with_alpha(1.0)))
            .shadow_level(ShadowLevel::Popover)
            .transition(Transition::slide(40.0, 0.0))
            .on_drop_files(|m: &mut Self, paths| m.dropped = paths.to_vec())
            .on_context_menu(|m, _, _| m.menu = true)
            .overlay(self.menu.then(|| menu.overlay().at(92., 96.)));
        let has_codes = !self.codes.is_empty() && !self.compact;
        if let Some(height) = self.limit.filter(|_| !self.compact) {
            card = card.child(text(format!("Reached the {height} px limit")).h(20.).color(token::LABEL));
        }
        if has_codes {
            let label = match (self.show_codes, self.codes.len()) {
                (true, _) => "Back".to_owned(),
                (_, 1) => "View QR code".to_owned(),
                (_, n) => format!("View {n} QR codes"),
            };
            card = card.child(
                Button::new(label)
                    .kind(if self.show_codes { ButtonKind::Gray } else { ButtonKind::Tinted })
                    .key("show-codes")
                    .on_press(|m: &mut Self| m.show_codes = !m.show_codes)
                    .build().h(34.),
            );
        }
        if self.compact {
            foot = foot.children(look);
        } else if has_codes && self.show_codes {
            card = card.child(self.code_list());
        } else if let Some(reading) = &self.reading {
            let mut details = col()
                .w(LOOK.0)
                .h(LOOK.1)
                .gap(4.)
                .scroll(el::Axis::Vertical)
                .child(text(reading.clone()).color(token::LABEL).wrap(reading.len().max(1)).pad(6.));
            for (i, (kind, value)) in self.snippets.iter().enumerate() {
                details = details.child(
                    parts::place(
                        Icon::Copy,
                        format!("Copy {kind}  {value}"),
                        None,
                        false,
                        move |m: &mut Self| m.act = Some(Act::Snippet(i)),
                    )
                    .tooltip(value.clone()),
                );
            }
            card = card.child(details);
        } else {
            card = card.children(look);
        }
        foot = foot.child(
            text(self.line.clone())
                .font(TextRole::Callout)
                .color(token::SECONDARY)
                .wrap(2)
                .grow(1.)
                .min_w(0.)
                .pad_x(4.)
                .tooltip(self.line.clone()),
        );
        if self.small.is_some() {
            if !self.compact {
                foot = foot
                    .children(self.reading.is_none().then(|| tool(crate::picker::TEXT, "Copy text", Act::Text)))
                    .child(tool(Icon::Pin, "Pin on top", Act::Pin));
            }
            foot = foot.child(tool(Icon::Copy, "Copy", Act::Copy));
        }
        foot = foot
            .child(parts::tool(Icon::More, "More actions", |m: &mut Self| m.menu = true))
            .child(parts::tool(Icon::Close, "Close", Self::leave));
        let height = if self.small.is_some() && !self.compact {
            240. + if has_codes { 42. } else { 0. } + if self.limit.is_some() { 28. } else { 0. }
        } else {
            60.
        };
        card = card.absolute(MARGIN, SIZE.1 - MARGIN - height).child(foot);
        if !self.hover && !self.menu {
            card = card.child(el().key("stays").absolute(0.0, 0.0).on_timeout(STAYS, Self::leave));
        }
        root.child(card)
    }
}

/// The seconds left before the screen freezes, large enough to read from across the desk.
pub struct Countdown {
    window: Window,
    pub left: u8,
    pub cancelled: bool,
}
impl Countdown {
    pub const SIZE: (f32, f32) = (132.0, 132.0);
    pub fn new(left: u8) -> Self {
        Self {
            window: Window::default(),
            left,
            cancelled: false,
        }
    }
}
impl Model for Countdown {
    type Message = ();
    fn window(&mut self) -> &mut Window {
        &mut self.window
    }
    fn message(&mut self, (): ()) {}
    fn view(&self) -> El<Self> {
        let white = |a| Rgba::new(1.0, 1.0, 1.0, a);
        let label = format!("Capturing in {}. Press to cancel.", self.left);
        col()
            .key("count")
            .radius(28.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .fill(Rgba::new(0.08, 0.08, 0.09, 0.9))
            .role(Role::Button)
            .label(label)
            .on_press(|m: &mut Self| m.cancelled = true)
            .child(
                text(self.left.to_string())
                    .text_size(52.0)
                    .weight(600)
                    .color(white(1.0)),
            )
            .child(text("Click to cancel").font(TextRole::Footnote).color(white(0.6)))
    }
}

#[test]
fn share_and_dismiss_are_distinct_gestures() -> anyhow::Result<()> {
    use glaze_app::glaze_ui::{Scheme, el::Runtime};
    let mut card = Card::new(Some(Image {
        width: 1,
        height: 1,
        pixels: vec![255; 4],
    }));
    card.saved = Some("Lake.png".into());
    card.show();
    let theme = glaze_app::look::load(Some(Scheme::Dark));
    let mut rt = Runtime::new(card, Card::view, theme, (348, 360), 1.)?;
    rt.set_reduced_motion(true);
    rt.frame(Duration::from_secs(1));
    rt.pointer_down(145., 189.);
    rt.pointer_move(100., 189.);
    rt.frame(Duration::ZERO);
    assert_eq!(rt.touch(|m| m.act.take()), Some(Act::Drag));
    rt.pointer_up(100., 189.);
    rt.pointer_down(145., 189.);
    rt.pointer_move(220., 189.);
    rt.frame(Duration::ZERO);
    assert!(rt.state().left());
    Ok(())
}
