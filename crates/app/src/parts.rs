//! The parts Glaze apps are made of, over stillkit's elements and the person's own look. They
//! match Files: a title band that is also the toolbar, a quiet sidebar, and content on a sheet.
use crate::{Model, Window, icons, kit};
use glaze_ui::{
    Rgba, Role, TextRole,
    el::{self, Align, El, Justify, Paint, TextAlign, col, icon, row, text, token},
    icons::Icon,
    theme::over,
};
use std::sync::Arc;

pub const CAPTION: &str = "caption";
pub const MINIMIZE: &str = "caption/minimize";
pub const MAXIMIZE: &str = "caption/maximize";
pub const CLOSE: &str = "caption/close";

/// The title band's height.
pub const TITLE: f32 = 44.0;
/// One line of a list, a table or a sidebar, with air above and below its words.
pub const ROW: f32 = 36.0;
/// What a band full of tabs keeps free to drag the window by.
const GRIP: f32 = 36.0;
/// A quiet well for panels that come and go: one step from the window's surface. (The columns and
/// bars that are always there lie on the window itself.)
pub const SIDE: Paint =
    Paint::Theme(|t| t.color.well.with_alpha(t.color.well.a * 0.65));
/// The surface content lies on ([`sheet`]). The window around it is a step darker ([`ground`]) and
/// the cards on it a step lighter, so the parts of a window stand apart without lines.
pub const SHEET: Paint = Paint::Theme(|t| sheet_fill(t.dark()));
/// A sheet that lets nothing through ([`paper`]).
pub const PAPER: Paint = Paint::Theme(|t| paper(t.dark(), t.color.surface));
/// The corners of a sheet, and the room between it and the window's edges.
pub const SHEET_RADIUS: f32 = 10.0;
pub const SHEET_GAP: f32 = 8.0;
/// The place one is at, in a sidebar.
pub const HERE: Paint = Paint::Theme(|t| t.color.fill);
/// The wash of something chosen.
pub const CHOSEN: Paint = Paint::Theme(|t| t.color.accent_wash);
/// Words and icons on that wash: the accent, as far from it as reading takes.
pub const CHOSEN_INK: Paint =
    Paint::Theme(|t| kit::readable(t.color.accent, kit::surface(t, t.color.accent_wash), 7.0));
/// The hover wash.
pub const HOVER: Paint = Paint::Theme(|t| t.color.hover);
/// Something that went wrong or cannot be undone.
pub const DANGER: Paint = Paint::Theme(|t| t.color.destructive);
/// Behind pictures and video: the same in every look, so colours read true.
pub const STAGE: Paint = Paint::Theme(|t| {
    if t.dark() {
        Rgba::new(0.0, 0.0, 0.0, 0.32)
    } else {
        Rgba::new(0.0, 0.0, 0.0, 0.05)
    }
});

/// A title band and what is under it.
pub fn page<M: Model>(window: &Window, title: TitleBar<M>, body: El<M>) -> El<M> {
    col()
        .child(title.build(window.is_maximized()))
        .child(row().w_full().h(0.0).grow(1.0).child(body.grow(1.0).min_w(0.0)))
}

/// The band at the top of a window: its name, its tools and Windows' own three buttons.
/// Windows drags the window by every part of it that isn't a control.
pub struct TitleBar<M> {
    title: Arc<str>,
    detail: Option<Arc<str>>,
    leading: Vec<El<M>>,
    strip: Option<El<M>>,
    centre: Option<El<M>>,
    trailing: Vec<El<M>>,
}
impl<M: Model> TitleBar<M> {
    /// A band naming what the window shows.
    pub fn new(title: impl Into<Arc<str>>) -> Self {
        Self {
            title: title.into(),
            detail: None,
            leading: Vec::new(),
            strip: None,
            centre: None,
            trailing: Vec::new(),
        }
    }
    /// A quieter line beside the title, first to go when room is short.
    pub fn detail(mut self, detail: impl Into<Arc<str>>) -> Self {
        self.detail = Some(detail.into());
        self
    }
    /// A tool before the title.
    pub fn leading(mut self, tool: El<M>) -> Self {
        self.leading.push(tool);
        self
    }
    /// Tabs in the title's place, with all the room the tools leave.
    pub fn strip(mut self, strip: El<M>) -> Self {
        self.strip = Some(strip);
        self
    }
    /// What sits in the middle of the band, such as a mode switch.
    pub fn centre(mut self, centre: El<M>) -> Self {
        self.centre = Some(centre);
        self
    }
    /// A tool before the window buttons.
    pub fn trailing(mut self, tool: El<M>) -> Self {
        self.trailing.push(tool);
        self
    }
    /// Builds the title bar element directly (for apps that float it over content).
    pub fn build(self, maximized: bool) -> El<M> {
        let mut name = row()
            .gap(10.0)
            .align(Align::Center)
            .min_w(0.0)
            .child(text(self.title).font(TextRole::Headline).color(token::LABEL));
        if let Some(detail) = self.detail {
            name = name.child(
                text(detail)
                    .font(TextRole::Footnote)
                    .color(token::SECONDARY)
                    .min_w(0.0),
            );
        }
        let size = if maximized { icons::RESTORE } else { icons::MAXIMIZE };
        let side = || row().w(0.0).grow(1.0).gap(4.0).align(Align::Center);
        let start = side().children(self.leading);
        let (start, end) = match self.strip {
            // However many tabs there are, a piece of the band stays free to drag the window by.
            Some(strip) => (start.child(strip.w(0.0).grow(1.0)).child(row().w(GRIP)), row().gap(4.0).align(Align::Center)),
            None => (start.child(name.pad_x(6.0)), side().justify(Justify::End)),
        };
        let end = end.children(self.trailing);
        row()
            .key(CAPTION)
            .drags_window()
            .w_full()
            .h(TITLE)
            .align(Align::Center)
            .child(start.pad_x(14.0))
            .children(self.centre)
            .child(end.pad_x(8.0))
            .child(caption_button(MINIMIZE, Icon::Remove, "Minimize", |m: &mut M| {
                m.window().minimize();
            }))
            .child(caption_button(MAXIMIZE, size, "Maximize or restore", |m: &mut M| {
                m.window().toggle_maximize();
            }))
            .child(
                caption_button(CLOSE, Icon::Close, "Close", |m: &mut M| {
                    if m.may_close() {
                        m.window().close();
                    }
                })
                .hovered(|e| e.fill(DANGER).color(Rgba::new(1.0, 1.0, 1.0, 1.0))),
            )
    }
}

fn caption_button<M: Model>(
    key: &'static str,
    glyph: Icon,
    label: &'static str,
    press: impl Fn(&mut M) + 'static,
) -> El<M> {
    row()
        .key(key)
        .w(46.0)
        .h(TITLE)
        .align(Align::Center)
        .justify(Justify::Center)
        .role(Role::Button)
        .label(label)
        .color(token::LABEL)
        .cascade_ink()
        .skip_tab()
        .on_press(press)
        .child(icon(glyph).size(16.0))
}

/// A quiet icon button with its name as a tooltip.
pub fn tool<M: 'static>(
    glyph: Icon,
    label: impl Into<Arc<str>>,
    press: impl Fn(&mut M) + 'static,
) -> El<M> {
    let label = label.into();
    row()
        .key(format!("tool/{label}"))
        .size(32.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .radius(8.0)
        .role(Role::Button)
        .label(label.clone())
        .tooltip(label)
        .color(token::LABEL)
        .cascade_ink()
        .on_press(press)
        .child(icon(glyph).size(17.0))
}

/// Marks a tool as the one in use.
pub fn chosen<M>(tool: El<M>, on: bool) -> El<M> {
    if on {
        tool.fill(CHOSEN).color(CHOSEN_INK).selected(true)
    } else {
        tool.selected(false)
    }
}

/// Dims a control and stops it taking input, with its place kept.
pub fn enabled<M>(control: El<M>, on: bool) -> El<M> {
    if on {
        control
    } else {
        control.disabled(true).opacity(0.38)
    }
}

/// Some room between groups of tools.
pub fn rule<M>() -> El<M> {
    el::el().w(8.0).h(16.0)
}

/// A number of things, by their names for one and for several: "1 word", "12,045 words".
pub fn counted(n: usize, one: &str, several: &str) -> String {
    format!("{} {}", count(n), if n == 1 { one } else { several })
}

/// A number with its thousands apart: 12045 as 12,045.
pub fn count(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// The window's own colour, under its title, its sidebar and its bars: a step darker than
/// `surface`.
pub fn ground(dark: bool, surface: Rgba) -> Rgba {
    let keep = if dark { 0.82 } else { 0.945 };
    Rgba::new(surface.r * keep, surface.g * keep, surface.b * keep, surface.a)
}

/// [`SHEET`], for windows that draw themselves.
pub fn sheet_fill(dark: bool) -> Rgba {
    Rgba::new(1.0, 1.0, 1.0, if dark { 0.06 } else { 0.5 })
}

/// The colour of a sheet, solid: for what can't let the window through, such as Windows' own
/// text fields.
pub fn paper(dark: bool, surface: Rgba) -> Rgba {
    over(sheet_fill(dark), ground(dark, surface.with_alpha(1.0)))
}

/// Puts a window's content on its sheet. `beside` a sidebar the sheet needs no room to its left.
pub fn sheet<M>(content: El<M>, beside: bool) -> El<M> {
    let sheet = col()
        .w_full()
        .h(0.0)
        .grow(1.0)
        .fill(SHEET)
        .radius(SHEET_RADIUS)
        .clip()
        .child(content.w_full().h(0.0).grow(1.0));
    let gap = || el::el().w(SHEET_GAP);
    row()
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .children((!beside).then(gap))
        .child(col().w(0.0).grow(1.0).h_full().child(sheet).child(el::el().h(SHEET_GAP)))
        .child(gap())
}

/// The quiet column down the left of a window, on the window itself.
pub fn sidebar<M>(width: f32) -> El<M> {
    col()
        .w(width)
        .h_full()
        .pad(10.0)
        .gap(2.0)
        .scroll(el::Axis::Vertical)
}

/// A heading over sidebar rows or a group of controls.
pub fn heading<M>(title: impl Into<Arc<str>>) -> El<M> {
    let title = title.into();
    // Nearer to what it names than to what is above it.
    col().h(40.0).pad_x(12.0).justify(Justify::End).gap(6.0).child(
        text(title.clone())
            .font(TextRole::Subheadline)
            .color(token::SECONDARY)
            .role(Role::Heading)
            .label(title),
    ).child(el::el().h(1.0))
}

/// A place in a sidebar.
pub fn place<M: 'static>(
    glyph: Icon,
    title: impl Into<Arc<str>>,
    count: Option<usize>,
    here: bool,
    press: impl Fn(&mut M) + 'static,
) -> El<M> {
    let title = title.into();
    let ink = if here { token::ACCENT } else { token::SECONDARY };
    let mut line = row()
        .key(format!("place/{title}"))
        .h(ROW)
        .pad_x(12.0)
        .gap(12.0)
        .align(Align::Center)
        .radius(8.0)
        .role(Role::Button)
        .label(title.clone())
        .selected(here)
        .on_press(press)
        .child(icon(glyph).size(16.0).color(ink))
        .child(text(title).grow(1.0).min_w(0.0).color(token::LABEL));
    if let Some(count) = count {
        line = line.child(
            text(count.to_string())
                .font(TextRole::Footnote)
                .color(token::SECONDARY),
        );
    }
    if here { line.fill(HERE) } else { line }
}

/// What a window shows when it has nothing to show, and the one thing to do about it.
pub fn empty<M: 'static>(
    glyph: Icon,
    title: impl Into<Arc<str>>,
    detail: impl Into<Arc<str>>,
    action: Option<El<M>>,
) -> El<M> {
    col()
        .w_full()
        .h_full()
        .pad(32.0)
        .gap(8.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .child(icon(glyph).size(44.0).color(token::TERTIARY))
        .child(el::el().h(6.0))
        .child(text(title).font(TextRole::Title3).color(token::LABEL))
        .child(
            text(detail)
                .wrap(3)
                .max_w(380.0)
                .text_align(TextAlign::Center)
                .color(token::SECONDARY),
        )
        .children(action.map(|action| row().pad_y(10.0).child(action)))
}

#[test]
fn counts_have_their_thousands_apart() {
    assert_eq!([0, 999, 1000, 1_204_500].map(count), ["0", "999", "1,000", "1,204,500"]);
}
