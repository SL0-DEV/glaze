//! The top bar and dock as kit display lists, shared by the live windows, Studio's preview and
//! the goldens.
//!
//! Everything is drawn with [`kit::Frame`] from the bar's [`Theme`](glaze_ui::Theme)
//! (`look.rs`): the body is the kit's surface (an invisible hit fill over engine glass, or the
//! style's own fill), items are washes, the kit's icons and the theme's type, and hover, press
//! and keyboard focus come from the kit's [`Interaction`]. The native backdrop provides frost
//! and tint. The shell supplies the rim there, while engine glass has its own optics.
//! Items sit on whole device pixels, so text, icons and tray bitmaps stay crisp at every DPI.
use super::{
    live::{Live, Pill, still},
    look::Tokens,
    modules::{self as readouts, Drawing, Facts},
    services::Model,
};
use glaze_bars::{
    BarsConfig, Module, ModuleRef,
    actions::BarKind,
    appbar::Edge,
    apps::Item,
    config::{
        AppIcons, BarAlign, Dimension, DockPosition, DockStyle, Extra, Graph, IndicatorStyle,
        ItemsAlign, ModuleOptions, Show, TopLayout, TopPosition,
    },
    modules::{about, parts},
    network,
    presets::TopDesign,
    style::{Family, Paint},
};
use crate::widgets::views::plugin::brands;
use glaze_ui::{
    Align, DisplayList, Image, Insets, Interaction, Op, Point, Rect, Rgba, Role, TextRole,
    TextStyle, Ui, icons::Icon, interact::State, kit,
};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum Target {
    Module(ModuleRef),
    Workspace(usize),
    Tray(String),
    Dock(Item),
    Extra(Extra),
}

/// Whether a click on `target` activates the bar: modules that open a flyout or start
/// something, and tray icons (which hand their app the foreground), need it, or Windows refuses
/// them while a shell window (Search, Start, a toast) holds the foreground. Media and the app
/// title act in place and leave the app in front focused; dock items must too, since a click
/// on the active app's icon minimizes it.
pub fn claims_foreground(target: &Target) -> bool {
    match target {
        Target::Module(ModuleRef::Builtin(m)) => !matches!(m, Module::Media | Module::App),
        Target::Module(_) | Target::Tray(_) => true,
        Target::Workspace(_) | Target::Dock(_) | Target::Extra(_) => false,
    }
}

/// A bar's display list, what each hit id targets (id − 1 indexes `targets`), and the bodies
/// the engine puts glass under.
pub struct Frame {
    pub list: DisplayList,
    pub targets: Vec<Target>,
    pub shapes: Vec<(Rect, f32)>,
    pub size: (u32, u32),
    /// The dock's magnifiable slots (apps, then extras): their resting centres along it.
    pub rest: Vec<f32>,
    /// Where a click means a dock icon although it isn't on it: its half of the gap to its
    /// neighbour, the plate above and below it, and the space down to the screen's edge.
    pub slots: Vec<(Rect, u32)>,
    /// A split dock's islands in their order.
    pub islands: Vec<Island>,
}

/// Where one island of a split dock rests: from and to along the dock, from the dock's middle,
/// without what magnification or a glide does to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Island {
    /// Which it is, whatever it holds right now.
    pub key: String,
    pub from: f32,
    pub to: f32,
}

impl Frame {
    /// The item at `at`, or the dock icon whose slot it is in.
    pub fn hit_at(&self, at: Point) -> Option<&glaze_ui::Hit> {
        self.list.hit_at(at).or_else(|| {
            let (_, id) = self.slots.iter().find(|(slot, _)| slot.contains(at))?;
            self.list.hits.iter().find(|h| h.id == *id)
        })
    }

    pub fn target(&self, at: Point) -> Option<(u32, Target)> {
        self.hit_at(at)
            .map(|h| (h.id, self.targets[h.id as usize - 1].clone()))
    }

    /// Lets a dock that floats `margin` px off its screen edge answer there too: a pointer
    /// thrown against the edge stops below the icon, and that click would go to the window behind.
    /// `grow` is how much of it the window doesn't cover yet.
    pub fn reach_edge(&mut self, edge: Edge, margin: f32, grow: f32) {
        let (x, y) = match edge {
            Edge::Top => (0.0, grow),
            Edge::Left => (grow, 0.0),
            Edge::Bottom | Edge::Right => (0.0, 0.0),
        };
        if grow > 0.0 {
            match edge {
                Edge::Top | Edge::Bottom => self.size.1 += grow as u32,
                Edge::Left | Edge::Right => self.size.0 += grow as u32,
            }
        }
        if x + y > 0.0 {
            self.list = std::mem::take(&mut self.list).translated(x, y);
            for rect in self.shapes.iter_mut().map(|s| &mut s.0).chain(self.slots.iter_mut().map(|s| &mut s.0)) {
                *rect = rect.offset(x, y);
            }
        }
        let below = |r: &Rect| match edge {
            Edge::Top => Rect::new(r.left, r.top - margin, r.width(), margin),
            Edge::Bottom => Rect::new(r.left, r.bottom, r.width(), margin),
            Edge::Left => Rect::new(r.left - margin, r.top, margin, r.height()),
            Edge::Right => Rect::new(r.right, r.top, margin, r.height()),
        };
        // Clicks fall through a window's fully transparent pixels.
        let bodies: Vec<Rect> = if self.shapes.is_empty() {
            self.slots.iter().map(|s| s.0).collect()
        } else {
            self.shapes.iter().map(|s| s.0).collect()
        };
        self.list.ops.extend(bodies.iter().map(|body| Op::Fill {
            rect: below(body),
            radius: 0.0,
            color: Rgba::HIT,
        }));
        for (slot, _) in &mut self.slots {
            *slot = slot.union(below(slot));
        }
    }

    /// A cropped island keeps its original hit IDs, with only its own accessible focus node.
    pub fn crop(&self, crop: Rect) -> (DisplayList, Point, (u32, u32)) {
        let offset = Point::new(crop.left.floor(), crop.top.floor());
        // Unclip has no bounds. Dropping it leaves the next label (or the entire rest of
        // a strip) clipped to the first label. Skip whole off-island clip scopes together.
        let mut list = DisplayList::default();
        let mut skip = 0;
        for op in &self.list.ops {
            match op {
                Op::Clip { rect } if skip > 0 || !rect.intersects(&crop) => {
                    skip += 1;
                    continue;
                }
                Op::Unclip if skip > 0 => {
                    skip -= 1;
                    continue;
                }
                Op::Unclip => {}
                _ if skip > 0 || !op.bounds().intersects(&crop) => continue,
                _ => {}
            }
            let mut op = op.clone();
            op.translate(-offset.x, -offset.y);
            list.ops.push(op);
        }
        for hit in self.list.hits.iter().filter(|h| h.rect.intersects(&crop)) {
            let mut hit = hit.clone();
            if hit.shape.is_some() {
                hit.transform(glaze_ui::Transform::new(
                    Point::default(),
                    0.0,
                    (1.0, 1.0),
                    (-offset.x, -offset.y),
                ));
            } else {
                hit.rect = hit.rect.offset(-offset.x, -offset.y);
            }
            list.hits.push(hit);
        }
        list.focus = self
            .list
            .focus
            .filter(|id| list.hits.iter().any(|h| h.id == *id));
        let size = (
            (crop.right.ceil() - offset.x) as u32,
            (crop.bottom.ceil() - offset.y) as u32,
        );
        (list, offset, size)
    }
}

pub use super::icons::Images;

/// Targets and glass bodies collected while the kit frame draws.
#[derive(Default)]
struct Out {
    targets: Vec<Target>,
    shapes: Vec<(Rect, f32)>,
    slots: Vec<(Rect, u32)>,
    islands: Vec<Island>,
}

impl Out {
    /// The hit id of a new target.
    fn add(&mut self, target: Target) -> u32 {
        self.targets.push(target);
        self.targets.len() as u32
    }

    fn finish(self, list: DisplayList, size: (u32, u32)) -> Frame {
        Frame {
            list,
            targets: self.targets,
            shapes: self.shapes,
            size,
            rest: vec![],
            slots: self.slots,
            islands: self.islands,
        }
    }
}

/// A body: the surface's hit fill, then the kit's surface (nothing over glass; the style's fill,
/// and Solid's hairline, without) or the config's own background colour.
fn panel(f: &mut kit::Frame, out: &mut Out, rect: Rect, radius: f32, tokens: &Tokens) {
    out.shapes.push((rect, radius));
    f.fill_continuous(rect, radius, tokens.glass_style.smoothing, Rgba::HIT);
    let glass = tokens.material.is_some();
    let state = if f.input.pressed.is_some() {
        2
    } else if f.input.hover.is_some() {
        1
    } else {
        0
    };
    if let Some(shadow) = tokens.styles.shadows[state].filter(|_| tokens.shadow && !glass) {
        f.push(Op::Shadow {
            rect: rect
                .offset(shadow.x * f.s, 0.0)
                .inflate(shadow.spread * f.s),
            radius,
            spread: (shadow.blur * f.s).max(0.0),
            drop: shadow.y * f.s,
            color: shadow.color,
        });
    }
    if let Some(gradient) = &tokens.styles.background {
        f.push(Op::Gradient {
            rect,
            radius,
            width: 0.0,
            gradient: gradient.clone(),
        });
    } else if !glass {
        f.fill_continuous(
            rect,
            radius,
            tokens.glass_style.smoothing,
            tokens.fill.unwrap_or(tokens.theme.color.surface),
        );
    }
    let edge = tokens.styles.edges[state];
    let width = edge.width * f.s;
    if width > 0.0 {
        if let Some(gradient) = &tokens.styles.edge_gradients[state] {
            f.push(Op::Gradient {
                rect: rect.inflate(-width / 2.0),
                radius: (radius - width / 2.0).max(0.0),
                width,
                gradient: gradient.clone(),
            });
        } else {
            f.push(if tokens.glass_style.smoothing > 0.0 {
                Op::Continuous {
                    rect: rect.inflate(-width / 2.0),
                    radius: (radius - width / 2.0).max(0.0),
                    smoothing: tokens.glass_style.smoothing,
                    width,
                    color: edge.color,
                }
            } else {
                Op::Stroke {
                    rect: rect.inflate(-width / 2.0),
                    radius: (radius - width / 2.0).max(0.0),
                    width,
                    color: edge.color,
                }
            });
        }
    } else if tokens.native_frost
        && radius > 0.0
        && let Some(rim) = &tokens.styles.rim
    {
        let width = f.s.max(1.0);
        f.push(Op::Gradient {
            rect: rect.inflate(-width * 0.5),
            radius: (radius - width * 0.5).max(0.0),
            width,
            gradient: rim.clone(),
        });
    }
}

fn item_wash(f: &mut kit::Frame, rect: Rect, radius: f32, visual: super::styling::Item) {
    f.fill(rect, radius, visual.fill);
    let width = visual.edge.width * f.s;
    if width > 0.0 {
        f.push(Op::Stroke {
            rect: rect.inflate(-width / 2.0),
            radius: (radius - width / 2.0).max(0.0),
            width,
            color: visual.edge.color,
        });
    }
}

/// What leads an item.
#[derive(Clone)]
enum Glyph {
    None,
    /// The theme's icon.
    Icon(Icon),
    /// A bitmap at its exact device size (tray icons, app icons, icon packs).
    Image(Arc<Image>),
    /// A short text icon (an emoji from a custom module), drawn in colour.
    Emoji(String),
}

/// One styled segment inside a bar item (used for primary/secondary/state hierarchy, inline
/// vector arrows, and compact monochrome counter pills).
#[derive(Clone)]
struct Span {
    /// Optional inline vector icon drawn directly ahead of `text`.
    icon: Option<Icon>,
    text: String,
    color: Rgba,
    weight: Option<u16>,
    /// Optional multiplier on the module's base font size (e.g. `0.85` for quiet `CPU`/`RAM`
    /// labels so values lead the eye).
    size_scale: Option<f32>,
    /// Optional capsule fill drawn behind this span (e.g. unread notification count).
    pill: Option<Rgba>,
}

impl Span {
    fn text(text: impl Into<String>, color: Rgba, weight: Option<u16>) -> Self {
        Self {
            icon: None,
            text: text.into(),
            color,
            weight,
            size_scale: None,
            pill: None,
        }
    }

    fn scaled(text: impl Into<String>, color: Rgba, weight: Option<u16>, size_scale: f32) -> Self {
        Self {
            size_scale: Some(size_scale),
            ..Self::text(text, color, weight)
        }
    }

    fn icon(icon: Icon, text: impl Into<String>, color: Rgba, weight: Option<u16>) -> Self {
        Self {
            icon: Some(icon),
            ..Self::text(text, color, weight)
        }
    }

    fn pill(text: impl Into<String>, color: Rgba, fill: Rgba) -> Self {
        Self {
            icon: None,
            text: text.into(),
            color,
            weight: Some(600),
            size_scale: Some(0.84),
            pill: Some(fill),
        }
    }

    /// Resolves this span's concrete text style against the module's scaled base font.
    fn style(&self, base: &TextStyle) -> TextStyle {
        let mut style = base.clone();
        if let Some(weight) = self.weight {
            style.weight = weight;
        }
        if let Some(scale) = self.size_scale {
            style.size = (base.size * scale).round().max(9.0);
            style.optical = style.size * 0.75;
        }
        style
    }
}

/// Measures a sequence of styled spans (including inline icons and pills) in device px.
fn measure_spans(
    text: &mut glaze_ui::Text,
    spans: &[Span],
    base_font: &TextStyle,
    icon_px: f32,
    scale: f32,
) -> (f32, f32) {
    let mut total_w = 0.0_f32;
    let mut max_h = 0.0_f32;
    let inline_icon = (icon_px * 0.76).round();
    let inline_gap = (2.5 * scale).round();
    let pill_h = (16.0 * scale).round();
    let pill_pad = (5.0 * scale).round();
    for span in spans {
        let style = span.style(base_font);
        let (tw, th) = if span.text.is_empty() {
            (0.0, 0.0)
        } else {
            text.measure(&span.text, &style)
        };
        if span.pill.is_some() {
            total_w += (tw.ceil() + 2.0 * pill_pad).max(pill_h);
            max_h = max_h.max(pill_h);
        } else {
            if span.icon.is_some() {
                total_w += inline_icon
                    + if span.text.is_empty() {
                        0.0
                    } else {
                        inline_gap
                    };
                max_h = max_h.max(inline_icon);
            }
            total_w += tw;
            max_h = max_h.max(th);
        }
    }
    (total_w, max_h)
}

#[derive(Clone)]
struct Content {
    kind: BarKind,
    text: String,
    /// Optional multi-span text; when non-empty, replaces single-color rendering of `text`.
    spans: Vec<Span>,
    glyph: Glyph,
    /// Optional override for the glyph's ink color (e.g. muted icon beside primary values, or
    /// state tint for low battery / high load).
    glyph_color: Option<Rgba>,
    target: Target,
    /// Device px, whole.
    width: f32,
    /// Minimum width when the top bar overflows and shrinks flexible text modules.
    min_width: f32,
    /// Whether this module can shrink and ellipsize when the top bar runs out of room.
    flexible: bool,
    /// The glyph's size, device px, whole.
    icon: f32,
    tooltip: Option<String>,
    color: Rgba,
    /// Device px.
    font: TextStyle,
    /// The current desktop's workspace dot, or the app in front among the running ones.
    current: bool,
    /// A picture of the module's measure: around the glyph, or beside the text.
    graph: Option<Drawing>,
    /// The live pill, which draws itself.
    live: Option<Pill>,
}

impl Content {
    /// The glyph stands inside the graph's ring.
    fn ringed(&self) -> bool {
        !matches!(self.glyph, Glyph::None) && self.graph.as_ref().is_some_and(|g| g.kind == Graph::Ring)
    }

    /// The graph comes after the text.
    fn trails(&self) -> bool {
        !self.text.is_empty() && self.graph.as_ref().is_some_and(Drawing::trails)
    }

    /// The room a graph takes after the text, `gap` before it.
    fn trail(&self, gap: f32) -> f32 {
        self.graph.as_ref().filter(|_| self.trails()).map_or(0.0, |g| g.width + gap)
    }

    /// The room the glyph and the graph take ahead of the text, `gap` after each.
    fn lead(&self, gap: f32) -> f32 {
        let glyph = if matches!(self.glyph, Glyph::None) || self.ringed() { 0.0 } else { self.icon };
        let graph = self.graph.as_ref().filter(|_| !self.trails()).map_or(0.0, |g| g.width);
        let mut lead = glyph + graph;
        if glyph > 0.0 && graph > 0.0 {
            lead += gap;
        }
        if lead > 0.0 && !self.text.is_empty() {
            lead += gap;
        }
        lead
    }
}

/// The user's own choices for a module's item: which parts show, its text and hint, its graph
/// and the limits that turn its color. `values` fill the templates.
#[allow(clippy::too_many_arguments)]
fn present(
    c: &mut Content,
    module: Module,
    facts: &Facts,
    options: &ModuleOptions,
    model: &Model,
    theme: &glaze_ui::Theme,
    color: Rgba,
    height: f32,
    scale: f32,
) {
    let about = about(module);
    let plain = options.style.color.is_some();
    // A text only where the user asks for one: its first value.
    let first = about.fields.first().map(|(name, _)| format!("{{{name}}}"));
    let format = options.format.clone().or_else(|| {
        let wanted = matches!(options.show, Some(Show::Text | Show::Both));
        first.filter(|_| wanted && c.text.is_empty())
    });
    if let Some(format) = format {
        c.text = facts.say(&format);
        c.spans = if plain { vec![] } else { template_spans(&format, facts, theme, color) };
    }
    if options.show == Some(Show::Text) && !c.text.is_empty() {
        c.glyph = Glyph::None;
    }
    if matches!(options.show, Some(Show::Icon | Show::Both))
        && matches!(c.glyph, Glyph::None)
        && let Some(icon) = readouts::own_icon(module)
    {
        c.glyph = Glyph::Icon(icon);
    }
    if options.show == Some(Show::Icon) && !matches!(c.glyph, Glyph::None) {
        c.text.clear();
        c.spans.clear();
    }
    if let (Some(graph), Some(level)) = (options.graph, facts.level) {
        // A ring goes around the icon; in a bar too low for both it takes the icon's place.
        let mut ring = (height * 0.64).min(28.0 * scale).round();
        if graph == Graph::Ring {
            if ring < 20.0 * scale {
                (ring, c.glyph) = (c.icon, Glyph::None);
            } else {
                c.icon = (ring * 0.5).round();
            }
        }
        let mut drawing = Drawing::new(module, graph, model, level, ring, scale);
        drawing.ink = (!plain).then_some(theme.color.accent);
        c.graph = Some(drawing);
    }
    if let Some(tooltip) = &options.tooltip {
        c.tooltip = Some(facts.say(tooltip));
    }
}

/// `format` filled in: what the user typed stays quiet beside the values, as `CPU 42%` does.
fn template_spans(format: &str, facts: &Facts, theme: &glaze_ui::Theme, color: Rgba) -> Vec<Span> {
    let parts = parts(format, &facts.values);
    let values = parts.iter().any(|(_, value)| *value);
    if !values || facts.say(format).is_empty() {
        return vec![];
    }
    parts
        .into_iter()
        .map(|(text, value)| Span::text(text, if value { color } else { theme.color.secondary }, None))
        .collect()
}

/// Paints an item in the color of its limit, keeping its quiet parts quiet. With a graph, that
/// and the icon say it, and the text stays calm.
fn tint(c: &mut Content, from: Rgba, to: Rgba) {
    c.glyph_color = Some(to);
    if let Some(graph) = &mut c.graph {
        graph.ink = Some(to);
        return;
    }
    c.color = to;
    for span in &mut c.spans {
        if span.color == from {
            span.color = to;
        }
    }
}

/// The theme's icon for a built-in module, from the live model.
fn module_icon(module: Module, model: &Model) -> Option<Icon> {
    Some(match module {
        Module::Start => Icon::Apps,
        Module::Search => Icon::Search,
        Module::Network => match model.network.as_ref().map(|n| n.kind) {
            Some(network::Kind::Wifi) => {
                let signal = model.network.as_ref().and_then(|n| n.signal).unwrap_or(100);
                Icon::Wifi((signal / 25).min(3) as u8)
            }
            Some(network::Kind::Ethernet) => Icon::Ethernet,
            _ => Icon::Offline,
        },
        Module::Volume => {
            let v = model.volume.as_ref()?;
            if v.muted {
                Icon::Mute
            } else {
                Icon::Volume((v.level * 3.0).ceil().clamp(0.0, 3.0) as u8)
            }
        }
        Module::Battery => {
            let b = model.battery.as_ref()?;
            if b.charging {
                Icon::Charging
            } else if b.percent <= 10 {
                Icon::BatteryWarning
            } else {
                Icon::Battery(((b.percent as f32 + 5.0) / 10.0).clamp(0.0, 10.0) as u8)
            }
        }
        Module::Stats => Icon::Cpu,
        Module::Quick => Icon::Controls,
        Module::Power => Icon::Power,
        Module::Notifications => Icon::Bell,
        Module::Media => {
            if model.media.as_ref()?.playing {
                Icon::Pause
            } else {
                Icon::Play
            }
        }
        _ => return readouts::icon(module, model),
    })
}

/// The icon-pack key that replaces `icon` (a user's pack can draw its own).
fn pack_key(icon: Icon) -> Option<&'static str> {
    Some(match icon {
        Icon::Apps => "start",
        Icon::Search => "search",
        Icon::Wifi(0) => "wifi-1",
        Icon::Wifi(1) => "wifi-2",
        Icon::Wifi(2) => "wifi-3",
        Icon::Wifi(_) => "wifi-4",
        Icon::Ethernet => "ethernet",
        Icon::Offline => "offline",
        Icon::Mute => "volume-mute",
        Icon::Volume(0 | 1) => "volume-low",
        Icon::Volume(2) => "volume-mid",
        Icon::Volume(_) => "volume-high",
        Icon::Controls => "quick",
        Icon::Power => "power",
        Icon::Battery(_) | Icon::Charging => "battery",
        Icon::ChevronDown | Icon::ChevronUp => "chevron",
        Icon::Play => "play",
        Icon::Pause => "pause",
        Icon::Delete => "trash",
        Icon::Desktop => "desktop",
        _ => return None,
    })
}

/// `icon`, or a user icon pack's image for it at `px` device px.
fn themed(icon: Icon, color: Rgba, px: u32, ui: &Ui, images: &mut Images, full: bool) -> Glyph {
    let key = match (icon, full) {
        (Icon::Delete, true) => Some("trash-full"),
        _ => pack_key(icon),
    };
    key.and_then(|key| images.custom(key))
        .and_then(|(source, mono)| images.sized(ui, &source, mono.then_some(color), px))
        .map_or(Glyph::Icon(icon), Glyph::Image)
}

/// The text style of a module: the bar's font, the design's weight, the module's overrides.
fn module_font(
    module: &ModuleRef,
    config: &BarsConfig,
    kind: BarKind,
    tokens: &Tokens,
) -> TextStyle {
    let design = if kind == BarKind::Top {
        config.top.design
    } else {
        TopDesign::Monochrome
    };
    let weight = match (module, design) {
        // The macOS menu bar's bold app name.
        (ModuleRef::Builtin(Module::App), TopDesign::Macos) if kind == BarKind::Top => 700,
        (ModuleRef::Builtin(Module::Clock), TopDesign::Monochrome) if kind == BarKind::Top => {
            tokens.theme.font.font(TextRole::Headline).weight
        }
        _ => tokens.font.weight,
    };
    let style = config.modules.get(module).map(|o| &o.style);
    // A short top bar takes smaller type, so text keeps clear of the bar's rim (macOS's 24 px
    // menu bar sets 13 px).
    let room = if kind == BarKind::Top {
        (config.top.height as f32 * 0.56).round()
    } else {
        f32::MAX
    };
    let size = style
        .and_then(|s| s.size)
        .unwrap_or(tokens.font.size.min(room));
    TextStyle {
        size,
        weight: style.and_then(|s| s.weight).unwrap_or(weight),
        optical: size * 0.75,
        ..tokens.font.clone()
    }
}

/// A module glyph's size in design px: the bar's `icon`, else for a top bar a little over half
/// its height up to 16 (14 in macOS's 24 px menu bar), and in a taskbar 16 with Start at the
/// app icons' size (Windows' 24 px logo).
fn icon_size(
    module: &ModuleRef,
    config: &BarsConfig,
    kind: BarKind,
    theme: &glaze_ui::Theme,
) -> f32 {
    if kind == BarKind::Top {
        return config.top.icon.map_or_else(
            || {
                (config.top.height as f32 * 0.58)
                    .round()
                    .clamp(12.0, theme.metrics.icon)
            },
            |v| v as f32,
        );
    }
    match (module, config.dock.icon) {
        (_, Some(icon)) => icon as f32,
        (ModuleRef::Builtin(Module::Start), None) => (config.dock.size() as f32).min(24.0),
        _ => theme.metrics.icon,
    }
}

#[allow(clippy::too_many_arguments)] // Explicit view inputs; no retained renderer state.
fn contents(
    module: &ModuleRef,
    model: &Model,
    config: &BarsConfig,
    kind: BarKind,
    ui: &mut Ui,
    images: &mut Images,
    tokens: &Tokens,
    scale: f32,
) -> Vec<Content> {
    let theme = &tokens.theme;
    let px = |v: f32| (v * scale).round();
    let options = config.modules.get(module);
    let font = module_font(module, config, kind, tokens).scaled(scale);
    let color = options
        .and_then(|o| o.style.color.as_ref())
        .map_or(theme.color.label, |c| tokens.color(c));
    let icon_px = px(icon_size(module, config, kind, theme)) as u32;
    let height = match kind {
        BarKind::Top => px(config.top.height as f32),
        BarKind::Dock => dock_pads(config, scale).thickness(config, scale),
    };
    // One horizontal inner padding for icons and text alike so visual gaps between any pair of
    // neighbouring modules match at every bar height and DPI.
    let item_pad = px(options.and_then(|o| o.style.padding).unwrap_or(6.0));
    let min_hit = if kind == BarKind::Top {
        px((config.top.height as f32).clamp(24.0, theme.metrics.hit))
    } else {
        px(theme.metrics.hit)
    };
    let target = Target::Module(module.clone());
    let fluent_search = matches!(module, ModuleRef::Builtin(Module::Search))
        && tokens.family == Family::Fluent
        && (kind == BarKind::Top
            || matches!(
                config.dock.position,
                DockPosition::Top | DockPosition::Bottom
            ));
    let mut output = Vec::new();
    let gap = px(theme.metrics.item);
    let widest = options.and_then(|o| o.max).unwrap_or(240.0);
    // Numbers that run keep their width, or the bar would move with every digit.
    let runs = matches!(module, ModuleRef::Builtin(m) if *m == Module::Clock || about(*m).level.is_some());
    let steady = |text: &str| match text {
        _ if !runs => text.to_owned(),
        text if text.len() == 2 && text.ends_with('%') => "00%".into(),
        text => still(text),
    };
    // As wide as what it shows, its text up to `widest`.
    let fitted = |c: &Content, widest: f32, ui: &mut Ui| {
        let text = if c.text.is_empty() {
            0.0
        } else if c.spans.is_empty() {
            ui.text.measure(&steady(&c.text), &c.font).0
        } else {
            let spans: Vec<_> = c.spans.iter().map(|span| Span { text: steady(&span.text), ..span.clone() }).collect();
            measure_spans(&mut ui.text, &spans, &c.font, c.icon, scale).0
        };
        (text.min(px(widest)).ceil() + c.lead(gap) + c.trail(gap) + 2.0 * item_pad).max(min_hit)
    };
    // An item's glyph from the module's own `icon` option, else `glyph`.
    let mut add = |text: String, glyph: Glyph, target: Target, ui: &mut Ui, images: &mut Images| {
        let glyph = options
            .and_then(|o| o.icon.as_deref())
            .and_then(|source| own_glyph(source, color, icon_px, ui, images))
            .unwrap_or(glyph);
        let mut item = Content {
            kind,
            text,
            spans: vec![],
            glyph,
            glyph_color: None,
            target,
            width: 0.0,
            min_width: 0.0,
            flexible: false,
            icon: icon_px as f32,
            tooltip: None,
            color,
            font: font.clone(),
            current: false,
            graph: None,
            live: None,
        };
        item.width = if fluent_search {
            px(if kind == BarKind::Top { 116.0 } else { 160.0 })
        } else {
            fitted(&item, widest, ui)
        };
        item.min_width = item.width;
        output.push(item);
    };
    let explicit_color = options.is_some_and(|o| o.style.color.is_some());
    let explicit_weight = options.is_some_and(|o| o.style.weight.is_some());
    let ModuleRef::Builtin(builtin) = module else {
        if let ModuleRef::Custom(id) = module
            && let Some(out) = model.custom.outputs.get(id)
        {
            let facts = Facts { values: vec![("text", out.text.clone())], ..Facts::default() };
            let format = options.and_then(|o| o.format.as_deref()).unwrap_or("{text}");
            let label = if out.error { "—".into() } else { facts.say(format) };
            let glyph = out
                .icon
                .as_deref()
                .and_then(|source| own_glyph(source, color, icon_px, ui, images))
                .unwrap_or(Glyph::None);
            if options.is_some_and(|o| o.quiet) && out.text.trim().is_empty() && !out.error {
                return output;
            }
            add(label, glyph, target, ui, images);
            if let Some(c) = output.last_mut() {
                c.tooltip = match options.and_then(|o| o.tooltip.as_deref()) {
                    Some(tooltip) => Some(facts.say(tooltip)),
                    None => out.tooltip.clone(),
                };
                c.flexible = !c.text.is_empty();
                c.min_width = px(64.0).min(c.width);
                if out.error {
                    c.color = theme.color.tertiary;
                }
            }
        } else if let ModuleRef::Custom(id) = module
            && let Some(bv) = super::plugin_modules::bar_view(id)
        {
            // A plugin's bar module (`custom:<plugin>--<bar>`): leading icon + structured spans.
            let glyph = bv.icon.map_or(Glyph::None, |i| {
                themed(i, color, icon_px, ui, images, false)
            });
            let spans = if explicit_color {
                vec![]
            } else {
                plugin_spans(&bv.text, theme, color)
            };
            add(bv.text, glyph, target, ui, images);
            if let Some(c) = output.last_mut() {
                let any_attention = spans.iter().any(|s| s.color == theme.color.warning);
                let any_active = spans.iter().any(|s| s.color == color && s.weight.is_some());
                c.glyph_color = Some(if any_attention {
                    theme.color.warning
                } else if any_active {
                    color
                } else {
                    theme.color.secondary
                });
                c.spans = spans;
                if !c.spans.is_empty() {
                    c.width = fitted(c, widest, ui);
                }
                c.tooltip = bv.tooltip;
                c.flexible = true;
                c.min_width = px(72.0).min(c.width);
            }
        } else if let ModuleRef::Custom(_) = module
            && let Some(o) = options.filter(|o| o.command.is_none())
            && (o.text.is_some() || o.icon.is_some())
        {
            // A button: a label, an icon, or both.
            add(o.text.clone().unwrap_or_default(), Glyph::None, target, ui, images);
            if let Some(c) = output.last_mut() {
                c.tooltip = o.tooltip.clone().or_else(|| o.text.clone());
            }
        }
        return output;
    };
    let facts = readouts::facts(*builtin, model, options);
    if options.is_some_and(|o| o.quiet) && facts.as_ref().is_none_or(|f| f.quiet) {
        return output;
    }
    // The bell and its tooltip should describe the same snapshot.
    let notif_count = match builtin {
        Module::Notifications => crate::integrations::notification_count().or(model.notifications),
        Module::Shelf => Some(model.more.shelf),
        _ => None,
    };
    let icon = |ui: &Ui, images: &mut Images| {
        module_icon(*builtin, model).map_or(Glyph::None, |icon| {
            themed(icon, color, icon_px, ui, images, false)
        })
    };
    match builtin {
        Module::Start | Module::Quick | Module::Power => {
            let glyph = icon(ui, images);
            add(String::new(), glyph, target, ui, images)
        }
        Module::Search => {
            let glyph = icon(ui, images);
            let text = if fluent_search { "Search" } else { "" };
            add(text.into(), glyph, target, ui, images)
        }
        // Dots, drawn by `item`; with one desktop there is nothing to switch to, so nothing.
        Module::Workspaces if model.workspaces.count > 1 => {
            for i in 0..model.workspaces.count.min(16) {
                add(String::new(), Glyph::None, Target::Workspace(i), ui, images);
            }
        }
        Module::Workspaces => {}
        Module::App => {
            let glyph = model
                .app_icon
                .as_deref()
                .and_then(|source| images.sized(ui, source, None, icon_px))
                .map_or(Glyph::None, Glyph::Image);
            add(
                crate::integrations::app_title(&model.app_name),
                glyph,
                target,
                ui,
                images,
            );
            if let Some(c) = output.last_mut() {
                c.flexible = true;
                c.min_width = px(64.0).min(c.width);
            }
        }
        Module::Window => {
            if !model.window_title.is_empty() {
                let has_app = if kind == BarKind::Top {
                    config
                        .top
                        .left
                        .iter()
                        .chain(&config.top.center)
                        .chain(&config.top.right)
                        .any(|m| *m == ModuleRef::Builtin(Module::App))
                } else {
                    config
                        .dock
                        .left
                        .iter()
                        .chain(&config.dock.right)
                        .any(|m| *m == ModuleRef::Builtin(Module::App))
                };
                add(model.window_title.clone(), Glyph::None, target, ui, images);
                if let Some(c) = output.last_mut() {
                    if !explicit_color && has_app {
                        c.color = theme.color.secondary;
                    }
                    c.flexible = true;
                    c.min_width = px(72.0).min(c.width);
                }
            }
        }
        Module::NetworkSpeed => {
            if let Some(speed) = &model.network_speed {
                let down = network::format_rate(speed.down_bps);
                let up = network::format_rate(speed.up_bps);
                let text = format!("↓ {down} · ↑ {up}");
                let down_active = speed.down_bps > 0;
                let up_active = speed.up_bps > 0;
                let spans = if !explicit_color {
                    vec![
                        Span::icon(
                            Icon::ArrowDown,
                            down,
                            if down_active {
                                color
                            } else {
                                theme.color.secondary
                            },
                            (!explicit_weight).then_some(if down_active { 500 } else { 400 }),
                        ),
                        Span::scaled(" · ", theme.color.tertiary, None, 0.88),
                        Span::icon(
                            Icon::ArrowUp,
                            up,
                            if up_active {
                                color
                            } else {
                                theme.color.secondary
                            },
                            (!explicit_weight).then_some(if up_active { 500 } else { 400 }),
                        ),
                    ]
                } else {
                    vec![]
                };
                add(text, Glyph::None, target, ui, images);
                if let Some(c) = output.last_mut() {
                    c.spans = spans;
                }
            }
        }
        Module::Clock => {
            let cfg = if kind == BarKind::Top {
                &config.top.clock
            } else {
                &config.dock.clock
            };
            let formatted = glaze_bars::clock::format(cfg, &model.clock);
            let headline = (!explicit_weight).then_some(theme.font.font(TextRole::Headline).weight);
            let body = (!explicit_weight).then_some(theme.font.font(TextRole::Body).weight);
            let spans = if !explicit_color {
                if let Some((first, second)) = formatted.split_once("  ") {
                    if first.contains(':') && !second.contains(':') {
                        vec![
                            Span::text(first, color, headline),
                            Span::text("  ", theme.color.tertiary, None),
                            Span::text(second, theme.color.secondary, body),
                        ]
                    } else {
                        vec![
                            Span::text(first, theme.color.secondary, body),
                            Span::text("  ", theme.color.tertiary, None),
                            Span::text(second, color, headline),
                        ]
                    }
                } else {
                    vec![Span::text(formatted.clone(), color, headline)]
                }
            } else {
                vec![]
            };
            add(formatted, Glyph::None, target, ui, images);
            if let Some(c) = output.last_mut() {
                c.spans = spans;
            }
        }
        Module::Media => {
            if let Some(m) = &model.media {
                let separator = if m.artist.is_empty() { "" } else { " — " };
                let glyph = icon(ui, images);
                let text = format!("{}{separator}{}", m.title, m.artist);
                let spans = if !explicit_color && !m.artist.is_empty() {
                    vec![
                        Span::text(&m.title, color, (!explicit_weight).then_some(500)),
                        Span::text(
                            format!(" — {}", m.artist),
                            theme.color.secondary,
                            (!explicit_weight).then_some(400),
                        ),
                    ]
                } else {
                    vec![]
                };
                add(text, glyph, target, ui, images);
                if let Some(c) = output.last_mut() {
                    c.spans = spans;
                    c.glyph_color = Some(if m.playing {
                        color
                    } else {
                        theme.color.secondary
                    });
                    c.flexible = true;
                    c.min_width = px(80.0).min(c.width);
                }
            }
        }
        Module::Tray => {
            let mut tints = Vec::new();
            for item in model.tray.iter().filter(|i| {
                i.id != glaze_bars::tray::OVERFLOW
                    && glaze_bars::tray_data::is_pinned(i, &config.tray.pinned)
            }) {
                let bitmap = item
                    .icon
                    .as_deref()
                    .and_then(|source| images.sized(ui, source, None, icon_px));
                let (glyph, tint) =
                    if let Some(resolved) = super::tray_icons::resolve(item, bitmap.as_deref()) {
                        let tint = super::tray_icons::color(resolved.state, theme, color);
                        (Glyph::Icon(resolved.icon), Some(tint))
                    } else {
                        (bitmap.map_or(Glyph::Icon(Icon::Apps), Glyph::Image), None)
                    };
                add(
                    String::new(),
                    glyph,
                    Target::Tray(item.id.clone()),
                    ui,
                    images,
                );
                tints.push(tint);
            }
            // The overflow opens toward the screen: down from a top bar.
            let up = kind == BarKind::Dock || config.top.position == TopPosition::Bottom;
            let chevron = if up {
                Icon::ChevronUp
            } else {
                Icon::ChevronDown
            };
            let glyph = themed(chevron, color, icon_px, ui, images, false);
            add(
                String::new(),
                glyph,
                Target::Tray(glaze_bars::tray::OVERFLOW.into()),
                ui,
                images,
            );
            for (c, tint) in output.iter_mut().zip(tints) {
                if let Some(tint) = tint {
                    c.glyph_color = Some(tint);
                }
            }
        }
        Module::Network => {
            let glyph = icon(ui, images);
            add(String::new(), glyph, target, ui, images);
            if let Some(c) = output.last_mut()
                && !explicit_color
                && model
                    .network
                    .as_ref()
                    .is_none_or(|n| n.kind == network::Kind::None)
            {
                c.glyph_color = Some(theme.color.secondary);
            }
        }
        Module::Volume => {
            if let Some(v) = &model.volume {
                let glyph = icon(ui, images);
                add(String::new(), glyph, target, ui, images);
                if let Some(c) = output.last_mut()
                    && !explicit_color
                    && v.muted
                {
                    c.glyph_color = Some(theme.color.secondary);
                }
            }
        }
        Module::Battery => {
            if let Some(b) = &model.battery {
                let glyph = icon(ui, images);
                add(format!("{}%", b.percent), glyph, target, ui, images);
                if let Some(c) = output.last_mut()
                    && !explicit_color
                {
                    let state_color = if !b.charging {
                        limit(Module::Battery, f64::from(b.percent), options, theme)
                    } else if b.percent >= 95 {
                        Some(theme.color.success)
                    } else {
                        None
                    };
                    if let Some(tint) = state_color {
                        c.color = tint;
                        c.glyph_color = Some(tint);
                    }
                }
            }
        }
        Module::Stats => {
            if let Some(s) = &model.stats {
                let memory = 100.0 * s.memory.used as f64 / s.memory.total.max(1) as f64;
                let cpu_text = format!("{:.0}%", s.cpu);
                let mem_text = format!("{memory:.0}%");
                let text = format!("CPU {cpu_text} · RAM {mem_text}");
                let glyph = icon(ui, images);
                let cpu_limit = limit(Module::Cpu, s.cpu, options, theme);
                let mem_limit = limit(Module::Memory, memory, options, theme);
                let cpu_color = cpu_limit.unwrap_or(color);
                let mem_color = mem_limit.unwrap_or(color);
                let spans = if !explicit_color {
                    vec![
                        Span::scaled(
                            "CPU ",
                            theme.color.secondary,
                            (!explicit_weight).then_some(500),
                            0.84,
                        ),
                        Span::text(cpu_text, cpu_color, (!explicit_weight).then_some(600)),
                        Span::scaled(" · ", theme.color.tertiary, None, 0.88),
                        Span::scaled(
                            "RAM ",
                            theme.color.secondary,
                            (!explicit_weight).then_some(500),
                            0.84,
                        ),
                        Span::text(mem_text, mem_color, (!explicit_weight).then_some(600)),
                    ]
                } else {
                    vec![]
                };
                add(text, glyph, target, ui, images);
                if let Some(c) = output.last_mut() {
                    c.spans = spans;
                    if !explicit_color {
                        let alarm = [cpu_limit, mem_limit]
                            .into_iter()
                            .flatten()
                            .max_by_key(|tone| *tone == theme.color.destructive);
                        c.glyph_color = Some(alarm.unwrap_or(theme.color.secondary));
                    }
                }
            }
        }
        // Windows' indicator is two lines ("ENG\nUS"); a bar shows the language only.
        Module::Language => {
            let short = model.language.lines().next().unwrap_or_default().trim();
            if !short.is_empty() {
                add(short.into(), Glyph::None, target, ui, images);
                if let Some(c) = output.last_mut()
                    && !explicit_weight
                {
                    c.font.weight = 500;
                }
            }
        }
        Module::Notifications | Module::Shelf => {
            let glyph = icon(ui, images);
            let count = notif_count
                .filter(|&n| n > 0)
                .map_or_else(String::new, |n| {
                    if n > 99 { "99+".into() } else { n.to_string() }
                });
            add(count, glyph, target, ui, images);
            if let Some(c) = output.last_mut()
                && !explicit_color
                && !c.text.is_empty()
            {
                c.spans = vec![Span::pill(c.text.clone(), color, theme.color.fill)];
            }
        }
        // The open apps, as a taskbar shows them; with titles when text is asked for.
        Module::Windows => {
            let titled = matches!(options.and_then(|o| o.show), Some(Show::Text | Show::Both));
            let running = &model.more.running;
            let title = |app: &Item| {
                let shown = app.windows.iter().find(|w| w.active).or(app.windows.first());
                shown.map_or(app.name.clone(), |w| w.title.clone())
            };
            for app in running {
                let glyph = app_icon(ui, images, app, color, icon_px, AppIcons::Color)
                    .map_or(Glyph::Icon(Icon::Window), Glyph::Image);
                let text = if titled { title(app) } else { String::new() };
                add(text, glyph, Target::Dock(app.clone()), ui, images);
            }
            for (c, app) in output.iter_mut().zip(running) {
                c.current = app.windows.iter().any(|w| w.active);
                c.tooltip = Some(if app.windows.len() > 1 {
                    format!("{} · {} windows", app.name, app.windows.len())
                } else {
                    title(app)
                });
                if titled {
                    c.width = fitted(c, options.and_then(|o| o.max).unwrap_or(120.0), ui);
                    c.flexible = true;
                    c.min_width = px(44.0).min(c.width);
                }
                if app.windows.iter().any(|w| w.attention) {
                    c.glyph_color = Some(theme.color.warning);
                }
            }
        }
        // `fold` turns the arrow to where the hidden items are.
        Module::Fold => add(String::new(), Glyph::Icon(Icon::ChevronLeft), target, ui, images),
        Module::Live => {
            let Some(live) = Live::now(model) else { return output };
            let pill = Pill { live, height };
            add(String::new(), Glyph::None, target, ui, images);
            if let Some(c) = output.last_mut() {
                c.width = pill.width(&mut ui.text, &c.font, scale);
                c.min_width = c.width;
                c.live = Some(pill);
            }
        }
        Module::Visualizer => {
            add(String::new(), Glyph::None, target, ui, images);
            if let Some(c) = output.last_mut() {
                c.graph = Some(Drawing::spectrum(&model.more.spectrum, scale));
                c.width = fitted(c, widest, ui);
                c.min_width = c.width;
                if model.more.spectrum.iter().all(|v| *v == 0.0) && !explicit_color {
                    c.color = theme.color.tertiary;
                }
            }
        }
        // A ring for each subscription with its mark inside; the number beside it where asked for.
        Module::Limits => {
            let shown = readouts::used_accounts(&model.more.limits);
            let said = matches!(options.and_then(|o| o.show), Some(Show::Text | Show::Both));
            let graph = options.and_then(|o| o.graph).unwrap_or(Graph::Ring);
            let ring = (height * 0.72).min(28.0 * scale).round();
            let mark = if graph == Graph::Ring { (ring * 0.52).round() } else { icon_px as f32 };
            for account in &shown {
                let used = account.tightest().map_or(0.0, |l| l.used);
                let text = if said { format!("{used:.0}%") } else { String::new() };
                let picture = brands::mark(&account.id, theme.dark(), mark as u32);
                add(text, picture.map_or(Glyph::Icon(Icon::Sparkles), Glyph::Image), target.clone(), ui, images);
            }
            for (c, account) in output.iter_mut().zip(shown) {
                let used = account.tightest().map_or(0.0, |l| l.used);
                let mut drawing = Drawing::new(*builtin, graph, model, used, ring, scale);
                drawing.ink = (!explicit_color).then_some(theme.color.accent);
                c.graph = Some(drawing);
                c.icon = mark;
                if let Some(ink) = limit(*builtin, used, options, theme).filter(|_| !explicit_color) {
                    tint(c, color, ink);
                }
                c.width = fitted(c, widest, ui);
                c.min_width = c.width;
                c.tooltip = Some(crate::flyouts::limits::says(account, glaze_config::limits::now()));
            }
        }
        // Green for the camera and orange for the microphone, as macOS and phones have it.
        Module::Privacy => {
            let in_use = &model.more.in_use;
            let shown: Vec<_> = [
                (in_use.iter().any(|u| u.camera), Icon::Camera, theme.color.success),
                (in_use.iter().any(|u| u.microphone), Icon::Mic, theme.color.warning),
            ]
            .into_iter()
            .filter(|(on, ..)| *on)
            .collect();
            for (_, icon, _) in &shown {
                add(String::new(), Glyph::Icon(*icon), target.clone(), ui, images);
            }
            for (c, (.., ink)) in output.iter_mut().zip(shown).filter(|_| !explicit_color) {
                c.glyph_color = Some(ink);
            }
        }
        // The rest says its first value, or is an icon alone.
        _ => {
            let Some(facts) = &facts else { return output };
            let glyph = icon(ui, images);
            add(facts.say(about(*builtin).text), glyph, target, ui, images);
            if let Some(c) = output.last_mut()
                && !explicit_color
            {
                if facts.faint {
                    c.color = theme.color.secondary;
                    c.glyph_color = Some(theme.color.tertiary);
                }
                if model.more.timer.as_ref().is_some_and(|t| t.over()) && *builtin == Module::Timer {
                    tint(c, color, theme.color.warning);
                }
            }
        }
    }
    // The tray, the desktops, the running apps and the AI limits are rows of their own things.
    let single = !matches!(builtin, Module::Tray | Module::Workspaces | Module::Windows | Module::Limits);
    let own = options.zip(facts.as_ref()).filter(|_| single);
    for c in &mut output {
        if let Some((options, facts)) = own {
            present(c, *builtin, facts, options, model, theme, color, height, scale);
        }
        // Battery and Stats color their own parts, each by its own limit.
        if let Some(facts) = &facts
            && let Some(level) = facts.level
            && single
            && !explicit_color
            && !matches!(builtin, Module::Battery | Module::Stats)
            && let Some(ink) = limit(*builtin, level, options, theme)
        {
            tint(c, color, ink);
        }
        // Re-measure multi-span items accurately so bold weights, inline icons, and pills
        // keep exact symmetric padding at every DPI.
        if (!c.spans.is_empty() || own.is_some()) && !fluent_search && c.live.is_none() {
            let widest = match (builtin, options.and_then(|o| o.max)) {
                (Module::Media, None) => 220.0,
                _ => widest,
            };
            c.width = fitted(c, widest, ui);
            if options.is_some_and(|o| o.max.is_some()) && !c.text.is_empty() && !c.flexible {
                c.flexible = true;
                c.min_width = px(44.0).min(c.width);
            }
            if !c.flexible {
                c.min_width = c.width;
            } else {
                c.min_width = c.min_width.min(c.width);
            }
        }
        if let Target::Workspace(i) = c.target {
            c.current = i == model.workspaces.current;
            // A fixed slot keeps the pointer and neighbouring text still when changing
            // desktops. Terminal needs room for double-digit desktop numbers.
            c.width = px(match config.top.design {
                TopDesign::Terminal if kind == BarKind::Top => 24.0,
                TopDesign::Macos if kind == BarKind::Top => 16.0,
                _ => {
                    if c.current {
                        22.0
                    } else {
                        16.0
                    }
                }
            });
            c.min_width = c.width;
        }
        if options.is_some_and(|o| o.tooltip.is_some()) && single {
            continue;
        }
        c.tooltip = match builtin {
            Module::Start => Some("Launcher (Win)".into()),
            Module::Search => Some("Search (Win+S)".into()),
            Module::Workspaces => match c.target {
                Target::Workspace(i) if i == model.workspaces.current => Some(format!(
                    "Desktop {} of {} (current) · scroll to switch",
                    i + 1,
                    model.workspaces.count
                )),
                Target::Workspace(i) => Some(format!(
                    "Switch to Desktop {} of {}",
                    i + 1,
                    model.workspaces.count
                )),
                _ => None,
            },
            Module::App => Some(if model.app_name.is_empty() {
                "Desktop".into()
            } else if !model.window_title.is_empty()
                && !model.window_title.eq_ignore_ascii_case(&model.app_name)
            {
                format!("{} — {}", model.app_name, model.window_title)
            } else {
                model.app_name.clone()
            }),
            Module::Window => (!model.window_title.is_empty()).then(|| model.window_title.clone()),
            Module::NetworkSpeed => model.network_speed.as_ref().map(|s| {
                format!(
                    "Download {} · Upload {} · click for network",
                    network::format_rate(s.down_bps),
                    network::format_rate(s.up_bps),
                )
            }),
            Module::Clock => {
                let full = glaze_bars::clock::format(
                    &glaze_bars::config::ClockConfig {
                        seconds: false,
                        format: Some("dddd, d MMMM yyyy".into()),
                    },
                    &model.clock,
                );
                Some(full)
            }
            Module::Media => model.media.as_ref().map(|m| {
                let state = if m.playing { "Playing" } else { "Paused" };
                if m.artist.is_empty() {
                    format!("{state}: {} · click to toggle, scroll to skip", m.title)
                } else {
                    format!(
                        "{state}: {} — {} · click to toggle, scroll to skip",
                        m.title, m.artist
                    )
                }
            }),
            Module::Network => Some(model.network.as_ref().map_or(
                "Offline".into(),
                |n| match n.kind {
                    network::Kind::Wifi => format!(
                        "{} · {}% signal",
                        n.name.as_deref().unwrap_or("Wi-Fi"),
                        n.signal.unwrap_or(0)
                    ),
                    network::Kind::Ethernet => "Ethernet · Connected".into(),
                    network::Kind::None => "Offline".into(),
                },
            )),
            Module::Volume => model.volume.as_ref().map(|v| {
                format!(
                    "Volume {}%{} · scroll to adjust, middle-click to mute",
                    (v.level * 100.0).round(),
                    if v.muted { " (muted)" } else { "" }
                )
            }),
            Module::Battery => model.battery.as_ref().map(|b| {
                format!(
                    "Battery {}% · {}",
                    b.percent,
                    if b.charging { "Charging" } else { "On battery" }
                )
            }),
            Module::Stats => model.stats.as_ref().map(|s| {
                let gib = 1024.0 * 1024.0 * 1024.0;
                let used = s.memory.used as f64 / gib;
                let total = s.memory.total as f64 / gib;
                let pct = 100.0 * s.memory.used as f64 / s.memory.total.max(1) as f64;
                format!(
                    "CPU {:.0}% · Memory {used:.1} / {total:.1} GB ({pct:.0}%)",
                    s.cpu
                )
            }),
            Module::Quick => Some("Control Center (Win+A)".into()),
            Module::Power => Some("Power menu".into()),
            Module::Language => {
                let mut lines = model.language.lines();
                let lang = lines.next().unwrap_or("Unknown");
                let region = lines.next();
                Some(match region {
                    Some(r) if !r.is_empty() => format!("Keyboard layout: {lang} ({r})"),
                    _ => format!("Keyboard layout: {lang}"),
                })
            }
            Module::Notifications => Some(match notif_count {
                Some(n) if n > 0 => {
                    format!("{n} notification{} (Win+N)", if n == 1 { "" } else { "s" })
                }
                _ => "Notifications (Win+N)".into(),
            }),
            Module::Tray => match &c.target {
                Target::Tray(id) if id == glaze_bars::tray::OVERFLOW => Some("Hidden icons".into()),
                Target::Tray(id) => model.tray.iter().find(|i| &i.id == id).map(|i| {
                    if i.name.is_empty() {
                        "System tray icon".into()
                    } else {
                        i.name.clone()
                    }
                }),
                _ => None,
            },
            Module::Windows | Module::Limits => c.tooltip.take(),
            _ => facts.as_ref().and_then(|f| readouts::tooltip(*builtin, model, f)),
        };
    }
    output
}

/// The color of a limit `level` has reached, if any.
fn limit(module: Module, level: f64, options: Option<&ModuleOptions>, theme: &glaze_ui::Theme) -> Option<Rgba> {
    about(module).level.and_then(|at| readouts::tone(&at, level, options).color(theme))
}

/// The user's own icon: a kit icon by name, a short text such as an emoji, or a picture's path.
fn own_glyph(source: &str, color: Rgba, px: u32, ui: &Ui, images: &mut Images) -> Option<Glyph> {
    if let Some(icon) = readouts::named(source) {
        return Some(Glyph::Icon(icon));
    }
    if source.chars().count() <= 4 {
        return Some(Glyph::Emoji(source.into()));
    }
    images.sized(ui, source, svg(source).then_some(color), px).map(Glyph::Image)
}

/// Turns each zone's fold arrow, and while it is folded leaves out what it hides: the items
/// between it and the bar's middle.
fn fold(zones: &mut [Vec<Vec<Content>>], unfolded: bool) {
    let last = zones.len() - 1;
    let is_fold = |c: &Content| matches!(c.target, Target::Module(ModuleRef::Builtin(Module::Fold)));
    for (z, zone) in zones.iter_mut().enumerate() {
        let at = zone
            .iter()
            .enumerate()
            .find_map(|(g, items)| items.iter().position(is_fold).map(|i| (g, i)));
        let Some((g, i)) = at else { continue };
        // The right zone hides to the left of its arrow, the others to the right of theirs.
        let before = z == last;
        let arrow = &mut zone[g][i];
        arrow.glyph = Glyph::Icon(if before == unfolded { Icon::ChevronRight } else { Icon::ChevronLeft });
        arrow.tooltip = Some(if unfolded { "Hide these items" } else { "Show more items" }.into());
        if unfolded {
            continue;
        }
        if before {
            zone.drain(..g);
            zone[0].drain(..i);
        } else {
            zone.truncate(g + 1);
            zone[g].truncate(i + 1);
        }
    }
}

/// Breaks a plugin bar module's `·`-separated status line into calm typographic spans: zero
/// counts stay quiet secondary, active counts stand out in label ink, and attention/error counts
/// take the warning state colour.
fn plugin_spans(text: &str, theme: &glaze_ui::Theme, label_color: Rgba) -> Vec<Span> {
    let c = theme.color;
    let parts: Vec<&str> = text
        .split(" · ")
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        return vec![];
    }
    let mut spans = Vec::new();
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::scaled(" · ", c.tertiary, None, 0.88));
        }
        let lower = part.to_ascii_lowercase();
        let attention = ["need", "error", "fail", "unhealthy", "warn", "offline"]
            .iter()
            .any(|kw| lower.contains(kw));
        if let Some((head, tail)) = part.split_once(' ')
            && let Ok(n) = head.parse::<u64>()
        {
            let count_color = if n == 0 {
                c.secondary
            } else if attention {
                c.warning
            } else {
                label_color
            };
            spans.push(Span::text(head, count_color, (n > 0).then_some(600)));
            spans.push(Span::scaled(
                format!(" {tail}"),
                if n > 0 && attention {
                    c.warning
                } else {
                    c.secondary
                },
                Some(400),
                0.88,
            ));
        } else {
            spans.push(Span::text(
                *part,
                if attention { c.warning } else { label_color },
                None,
            ));
        }
    }
    spans
}

fn svg(source: &str) -> bool {
    source.to_ascii_lowercase().ends_with(".svg")
}

// A hit position is visual. In a right-to-left run it can point near the END of
// the string even when there is almost no room. Fit logical grapheme prefixes by
// measuring their actual shaped width, including the ellipsis.
pub(super) fn bar_label(text: &mut glaze_ui::Text, value: &str, style: &TextStyle, room: f32) -> Arc<str> {
    use unicode_segmentation::UnicodeSegmentation;
    if room <= 0.0 {
        return "".into();
    }
    if text.measure(value, style).0 <= room {
        return value.into();
    }
    if text.measure("…", style).0 > room {
        return "".into();
    }
    if value.is_ascii() {
        let quick = text.fit(value, style, room);
        if text.measure(&quick, style).0 <= room {
            return quick;
        }
    }
    let rtl = value.chars().find(|c| c.is_alphabetic()).is_some_and(
        |c| matches!(c,'\u{590}'..='\u{8ff}'|'\u{fb1d}'..='\u{fdff}'|'\u{fe70}'..='\u{feff}'),
    );
    let suffix = if rtl { "…\u{200f}" } else { "…" };
    let ends: Vec<_> = value.grapheme_indices(true).map(|(i, _)| i).collect();
    let mut best: Arc<str> = "…".into();
    let mut lo = 1;
    let mut hi = ends.len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let candidate = format!("{}{suffix}", value[..ends[mid]].trim_end());
        if text.measure(&candidate, style).0 <= room {
            best = candidate.into();
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    best
}

/// One bar item in `rect`: its wash (always in the list, transparent at rest), its glyph and
/// text centred as one line, its focus ring and its hit. `shadow` puts a soft copy under the
/// text and glyph, for a bar drawn with no surface straight on the wallpaper.
fn item(
    f: &mut kit::Frame,
    out: &mut Out,
    content: &Content,
    rect: Rect,
    config: &BarsConfig,
    tokens: &Tokens,
    shadow: bool,
) {
    let theme = f.theme;
    let c = theme.color;
    let id = out.add(content.target.clone());
    let options = match &content.target {
        Target::Module(m) => config.modules.get(m),
        _ => None,
    };
    // Consistent highlight pill height: 20 px in a 24 px menu bar, 24 px in a 32 px bar,
    // 26 px in a 34 px islands bar, capped at 32 px in tall 48 px taskbars.
    let inset = ((rect.height() / f.s - 20.0) / 3.0).round().clamp(2.0, 4.0);
    let inset_px = f
        .px(inset)
        .max(((rect.height() - f.px(32.0)) / 2.0).floor());
    let wash = rect.inset(Insets::xy(f.px(1.0), inset_px));
    let radius = options
        .and_then(|o| o.style.radius)
        .or(tokens.styles.item_radius)
        .map_or_else(|| f.control_radius(wash.height()), |r| f.px(r))
        .min(wash.height() / 2.0);
    let search = tokens.family == Family::Fluent
        && !content.text.is_empty()
        && matches!(
            content.target,
            Target::Module(ModuleRef::Builtin(Module::Search))
        );
    let radius = if search && options.and_then(|o| o.style.radius).is_none() {
        wash.height() / 2.0
    } else {
        radius
    };
    // Keep the outer keyboard focus ring inside the bar's height even on compact 24 px bars.
    let ring_outset = f.px(2.0) + f.px(2.0).max(2.0);
    let v_trim = (ring_outset - (wash.top - rect.top)).max(0.0);
    let ring_rect = wash.inset(Insets::xy(0.0, v_trim));
    let ring_radius = (radius - v_trim).max(0.0);
    if let Some(Paint::Color(background)) = options.and_then(|o| o.style.background.as_ref()) {
        f.fill(wash, radius, tokens.color(background));
    } else if search {
        // Windows 11's search box: a well, not an outline.
        f.fill(wash, radius, c.well);
    }
    // A border the user set on this module (never one of ours).
    if let Some(border) = options.and_then(|o| o.style.border.as_ref()) {
        let width = (border.width.unwrap_or(1.0) * f.s).round();
        let color = match &border.color {
            Some(Paint::Color(color)) => tokens.color(color),
            _ => c.separator,
        };
        if width > 0.0 {
            f.push(Op::Stroke {
                rect: wash.inflate(-width / 2.0),
                radius,
                width,
                color,
            });
        }
    }
    // Workspace markers carry their own selection state.
    let is_workspace = matches!(content.target, Target::Workspace(_));
    let visual = tokens.item(
        id,
        f.state(id, true),
        !is_workspace && content.current && tokens.styles.configured_items,
    );
    item_wash(f, wash, radius, visual);
    let mut shown = content.clone();
    shown.font = shown.font.scaled(visual.scale);
    shown.icon = (shown.icon * visual.scale).round();
    if tokens.styles.item_color && options.is_none_or(|o| o.style.color.is_none()) {
        shown.color = visual.color;
    }
    let content = &shown;
    let label = if let Target::Workspace(i) = content.target {
        format!("Desktop {}", i + 1)
    } else if content.text.is_empty() {
        match &content.target {
            Target::Module(ModuleRef::Builtin(Module::Live)) => content.live.as_ref().map_or_else(String::new, |pill| pill.live.says()),
            Target::Module(ModuleRef::Builtin(m)) => about(*m).name.to_owned(),
            Target::Dock(app) => app.name.clone(),
            Target::Tray(id) => id.clone(),
            _ => String::new(),
        }
    } else {
        content.text.clone()
    };
    if let Target::Workspace(index) = content.target {
        let current = content.current;
        let design = if content.kind == BarKind::Top {
            config.top.design
        } else {
            TopDesign::Monochrome
        };
        let ink = if current {
            content.color
        } else if f.state(id, true) == State::Rest {
            c.tertiary
        } else {
            c.secondary
        };
        if design == TopDesign::Terminal {
            let number = (index + 1).to_string();
            let (width, height) = f.text.measure(&number, &content.font);
            let digit = rect.place(width.ceil(), height.ceil(), Align::Center, Align::Center);
            f.label_styled(
                digit.left,
                digit.top,
                &number,
                &content.font,
                ink,
                digit.width(),
            );
            if current {
                f.fill(
                    Rect::new(
                        digit.left,
                        wash.bottom - f.px(2.0),
                        digit.width(),
                        f.px(2.0),
                    ),
                    0.0,
                    ink,
                );
            }
        } else {
            let (w, h, radius) = match design {
                TopDesign::Graphite => (if current { 14.0 } else { 8.0 }, 3.0, 0.0),
                TopDesign::Macos => (if current { 11.0 } else { 4.0 }, 4.0, 2.0),
                _ => (if current { 14.0 } else { 5.0 }, 5.0, 2.5),
            };
            let dot = rect.place(f.px(w), f.px(h), Align::Center, Align::Center);
            f.fill(dot, (radius * f.s).min(dot.height() / 2.0), ink);
        }
        f.focus_ring(id, ring_rect, ring_radius);
        let hint = content.tooltip.as_deref().unwrap_or(&label);
        f.hit(id, rect, Role::Button, hint, true, None);
        return;
    }
    if let Some(pill) = &content.live {
        pill.draw(f, rect, &content.font, content.color);
        f.focus_ring(id, ring_rect, ring_radius);
        f.hit(id, rect, Role::Button, content.tooltip.as_deref().unwrap_or(&label), true, None);
        return;
    }
    // Glyph and text as one centred line.
    let icon_px = content.icon;
    let gap = f.px(theme.metrics.item);
    let lead = content.lead(gap);
    let trail = content.trail(gap);
    let inset = if content.flexible {
        f.px(options.and_then(|o| o.style.padding).unwrap_or(6.0))
    } else {
        0.0
    };
    let text_budget = (rect.width() - lead - trail - 2.0 * inset).max(0.0);
    let mut plain: Arc<str> = "".into();
    let (text_w, text_h) = if content.text.is_empty() {
        (0.0, 0.0)
    } else if !content.spans.is_empty() {
        let (total_w, max_h) = measure_spans(f.text, &content.spans, &content.font, icon_px, f.s);
        (total_w.min(text_budget), max_h)
    } else {
        plain = bar_label(f.text, &content.text, &content.font, text_budget);
        f.text.measure(&plain, &content.font)
    };
    let line = rect
        .place(
            (lead + text_w.ceil() + trail).min(rect.width()),
            rect.height(),
            if search { Align::Start } else { Align::Center },
            Align::Start,
        )
        .offset(if search { f.px(12.0) } else { 0.0 }, 0.0);
    let glyph_rect = match &content.graph {
        Some(ring) if content.ringed() => line
            .place(ring.width, ring.width, Align::Start, Align::Center)
            .place(icon_px, icon_px, Align::Center, Align::Center),
        _ => line.place(icon_px, icon_px, Align::Start, Align::Center),
    };
    let glyph_ink = content.glyph_color.unwrap_or(content.color);
    let drop = f.px(1.0).max(1.0);
    let shadow_ink = c.shadow;
    match &content.glyph {
        Glyph::None => {}
        Glyph::Icon(icon) => {
            // Media's play/pause is small and solid, as macOS draws it beside its title.
            let size = icon_px / f.s
                * if matches!(icon, Icon::Play | Icon::Pause) {
                    theme.metrics.icon_small / theme.metrics.icon
                } else {
                    1.0
                };
            if shadow {
                f.icon(glyph_rect.offset(0.0, drop), *icon, size, shadow_ink);
            }
            f.icon(glyph_rect, *icon, size, glyph_ink);
        }
        Glyph::Image(image) => {
            f.push(Op::Image {
                rect: fit(image, glyph_rect),
                image: image.clone(),
                opacity: 1.0,
                source: None,
            });
        }
        Glyph::Emoji(emoji) => {
            let style = TextStyle {
                size: icon_px * 0.85,
                ..content.font.clone()
            };
            let (w, h) = f.text.measure(emoji, &style);
            f.push(Op::Text {
                rect: glyph_rect.place(w, h, Align::Center, Align::Center),
                text: emoji.as_str().into(),
                style,
                color: glyph_ink,
            });
        }
    }
    if let Some(graph) = &content.graph {
        let after = match content.glyph {
            _ if content.trails() => line.width() - graph.width,
            Glyph::Icon(_) | Glyph::Image(_) | Glyph::Emoji(_) if !content.ringed() => icon_px + gap,
            _ => 0.0,
        };
        let slot = Rect::new(line.left + after, rect.top, graph.width, rect.height());
        // As tall as the icon, a little less for a line so it keeps off the text's baseline.
        graph.draw(f, slot, icon_px * 0.88, content.color);
    }
    // The app in front among the running ones, and any that asks for attention. Beside a title
    // the wash behind them says it already.
    if let Target::Dock(app) = &content.target
        && content.text.is_empty()
        && (content.current || app.windows.iter().any(|w| w.attention))
    {
        let mark = Rect::new(
            (rect.left + (rect.width() - f.px(10.0)) / 2.0).round(),
            wash.bottom - f.px(2.0),
            f.px(10.0),
            f.px(2.0),
        );
        f.fill(mark, f.px(1.0), content.glyph_color.unwrap_or(content.color));
    }
    if !content.text.is_empty() && text_budget > 0.0 {
        let mut x = line.left + lead;
        // Clip ink overhang and shadows too. Keep focus, background and the full hover hint outside.
        let clip = Rect::new(
            x.round(),
            rect.top,
            (rect.right - inset - trail - x.round()).max(0.0),
            rect.height(),
        );
        f.push(Op::Clip { rect: clip });
        let base_h = f.text.measure("Ag", &content.font).1;
        let base_y = (rect.top + (rect.height() - base_h) / 2.0).round();
        let y = (rect.top + (rect.height() - text_h) / 2.0).round();
        let right = line.right.min(clip.right);
        if !content.spans.is_empty() {
            let inline_icon = (icon_px * 0.76).round();
            let inline_gap = f.px(2.5);
            let pill_h = f.px(16.0);
            let pill_pad = f.px(5.0);
            for (idx, span) in content.spans.iter().enumerate() {
                let room = right - x;
                if room < 4.0 {
                    break;
                }
                // Avoid drawing a dangling " —" separator when a trailing artist span has no room.
                if idx > 0 && span.text.starts_with(" —") && room < f.px(28.0) {
                    break;
                }
                let style = span.style(&content.font);
                if let Some(fill) = span.pill {
                    let (tw, th) = f.text.measure(&span.text, &style);
                    let pw = (tw.ceil() + 2.0 * pill_pad).max(pill_h).min(room);
                    let pr = Rect::new(
                        x.round(),
                        (rect.top + (rect.height() - pill_h) / 2.0).round(),
                        pw,
                        pill_h,
                    );
                    f.fill(pr, pill_h / 2.0, fill);
                    let fitted = bar_label(
                        f.text,
                        &span.text,
                        &style,
                        (pr.width() - pill_pad * 2.0).max(0.0),
                    );
                    let tw = f.text.measure(&fitted, &style).0;
                    let tx = (pr.left + (pr.width() - tw) / 2.0).round();
                    let ty = (pr.top + (pr.height() - th) / 2.0).round();
                    f.label_styled(tx, ty, &fitted, &style, span.color, pr.width());
                    x += pw;
                    continue;
                }
                if let Some(icon) = span.icon {
                    if room < inline_icon {
                        break;
                    }
                    let ir = Rect::new(
                        x.round(),
                        (rect.top + (rect.height() - inline_icon) / 2.0).round(),
                        inline_icon,
                        inline_icon,
                    );
                    if shadow {
                        f.icon(ir.offset(0.0, drop), icon, inline_icon / f.s, shadow_ink);
                    }
                    f.icon(ir, icon, inline_icon / f.s, span.color);
                    x += inline_icon
                        + if span.text.is_empty() {
                            0.0
                        } else {
                            inline_gap
                        };
                }
                let text_room = right - x;
                if span.text.is_empty() || text_room < 4.0 {
                    continue;
                }
                let fitted = bar_label(f.text, &span.text, &style, text_room);
                let (w, h) = f.text.measure(&fitted, &style);
                // Smaller label spans sit on the primary baseline instead of floating high.
                let sy = if span.size_scale.is_some() {
                    (base_y + (base_h - h) * 0.72).round()
                } else {
                    (rect.top + (rect.height() - h) / 2.0).round()
                };
                if shadow {
                    f.label_styled(x, sy + drop, &fitted, &style, shadow_ink, text_room);
                }
                f.label_styled(x, sy, &fitted, &style, span.color, text_room);
                x += w;
                if fitted.as_ref() != span.text.as_str() {
                    break;
                }
            }
        } else {
            let room = (right - x).max(0.0);
            if shadow {
                f.label_styled(x, y + drop, &plain, &content.font, shadow_ink, room);
            }
            f.label_styled(x, y, &plain, &content.font, content.color, room);
        }
        f.push(Op::Unclip);
    }
    f.focus_ring(id, ring_rect, ring_radius);
    let hint = content.tooltip.as_deref().unwrap_or(&label);
    f.hit(id, rect, Role::Button, hint, true, None);
}

#[allow(clippy::too_many_arguments)]
fn zones(
    entries: &[&[ModuleRef]],
    model: &Model,
    config: &BarsConfig,
    kind: BarKind,
    ui: &mut Ui,
    images: &mut Images,
    tokens: &Tokens,
    scale: f32,
) -> Vec<Vec<Vec<Content>>> {
    let mut seen = std::collections::BTreeSet::new();
    entries
        .iter()
        .map(|zone| {
            let mut groups = vec![vec![]];
            for module in *zone {
                if *module == ModuleRef::Break {
                    groups.push(vec![]);
                    continue;
                }
                if seen.insert(module.clone()) {
                    groups.last_mut().unwrap().extend(contents(
                        module, model, config, kind, ui, images, tokens, scale,
                    ));
                }
            }
            groups.into_iter().filter(|g| !g.is_empty()).collect()
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub fn top(
    width: u32,
    config: &BarsConfig,
    model: &Model,
    tokens: &Tokens,
    scale: f32,
    ui: &mut Ui,
    images: &mut Images,
    hot: Option<&Interaction>,
) -> Frame {
    let t = &config.top;
    let minimal = tokens.bare;
    let px = |v: f32| (v * scale).round();
    let m = px(t.margin() as f32);
    let h = px(t.height as f32);
    // A rounded bar or island keeps its first and last item off the curve of its corners.
    let corner = if t.layout == TopLayout::Strip && !tokens.explicit_radius {
        0.0
    } else {
        (px(tokens.radius) * 0.4).round()
    };
    let pad = px(t.padding.unwrap_or(5.0) as f32).max(corner);
    let gap = px(t.spacing.unwrap_or(2.0) as f32);
    let islands = t.layout == TopLayout::Islands;
    let sep_line = 1.0_f32.max(scale.floor());
    // On strip/floating bars, a `|` separator is a compact hairline slot between groups instead of
    // doubling the bar's outer padding.
    let sep_slot = px(9.0).max(sep_line + 2.0 * px(3.0));
    let mut groups = zones(
        &[&t.left, &t.center, &t.right],
        model,
        config,
        BarKind::Top,
        ui,
        images,
        tokens,
        scale,
    );
    fold(&mut groups, tokens.unfolded);
    let items_width = |g: &Vec<Content>| {
        g.iter().map(|c| c.width).sum::<f32>() + gap * g.len().saturating_sub(1) as f32
    };
    let group_width = |g: &Vec<Content>| items_width(g) + if islands { pad * 2.0 } else { 0.0 };
    let zone_width = |z_idx: usize, z: &Vec<Vec<Content>>| {
        if z.is_empty() {
            return 0.0;
        }
        if islands {
            z.iter().map(group_width).sum::<f32>() + m * z.len().saturating_sub(1) as f32
        } else {
            let edge_pad = if z_idx == 1 { 0.0 } else { pad };
            z.iter().map(items_width).sum::<f32>()
                + sep_slot * z.len().saturating_sub(1) as f32
                + edge_pad
        }
    };
    let available = (width as f32 - 2.0 * m).max(1.0);
    // Room between the zones, so a hugging bar never packs them into one clump.
    let zone_gap = px(24.0);
    let initial_widths: Vec<_> = groups
        .iter()
        .enumerate()
        .map(|(z, g)| zone_width(z, g))
        .collect();
    let w = match t.width.unwrap_or(Dimension::Full) {
        Dimension::Full => available,
        // Hugging its content with the centre zone still centred: as wide as the wider side
        // twice, plus the centre.
        Dimension::Auto if initial_widths[1] > 0.0 => {
            initial_widths[1] + 2.0 * (initial_widths[0].max(initial_widths[2]) + zone_gap)
        }
        Dimension::Auto => initial_widths[0] + initial_widths[2] + zone_gap,
        Dimension::Dips(d) => px(d as f32),
        Dimension::Percent(p) => (available * p as f32 / 100.0).round(),
    }
    .min(available);
    // Shrink flexible text modules (app, media, custom/plugin) cleanly before zones can collide.
    let inter_zone = px(8.0).max(m);
    let active_zones = initial_widths.iter().filter(|&&zw| zw > 0.0).count();
    let min_zone_gaps = inter_zone * active_zones.saturating_sub(1) as f32;
    let total_needed: f32 = initial_widths.iter().sum::<f32>() + min_zone_gaps;
    if total_needed > w {
        let mut excess = total_needed - w;
        let shrinkable: f32 = groups
            .iter()
            .flatten()
            .flatten()
            .filter(|c| c.flexible)
            .map(|c| (c.width - c.min_width).max(0.0))
            .sum();
        if shrinkable > 0.0 {
            let ratio = (excess / shrinkable).min(1.0);
            for zone in &mut groups {
                for group in zone {
                    for c in group {
                        if c.flexible && excess > 0.0 {
                            let cut = ((c.width - c.min_width).max(0.0) * ratio)
                                .ceil()
                                .min(c.width - c.min_width)
                                .min(excess);
                            c.width = (c.width - cut).max(c.min_width);
                            excess -= cut;
                        }
                    }
                }
            }
        }
    }
    let widths: Vec<_> = groups
        .iter()
        .enumerate()
        .map(|(z, g)| zone_width(z, g))
        .collect();
    let left = match t.align {
        BarAlign::Start => m,
        BarAlign::Center => ((width as f32 - w) / 2.0).round(),
        BarAlign::End => width as f32 - w - m,
    };
    let right_edge = left + w;
    let input = hot.cloned().unwrap_or_default();
    let mut out = Out::default();
    let mut f = kit::Frame::new(&mut ui.text, &tokens.theme, scale, &input);
    let radius = px(tokens.radius);
    if let Some(window) = tokens.blend {
        f.fill(Rect::new(0.0, 0.0, width as f32, h + 2.0 * m), 0.0, window);
    }
    if !islands && minimal {
        // Nothing to see, but one bar for the mouse: its menu and what is dropped on it.
        f.fill(Rect::new(left, m, w, h), 0.0, Rgba::HIT);
    } else if !islands {
        let r = if t.layout == TopLayout::Strip && !tokens.explicit_radius {
            0.0
        } else {
            radius
        };
        panel(&mut f, &mut out, Rect::new(left, m, w, h), r, tokens);
    }
    // Non-overlapping zone bounds: right keeps its anchor, centre centres within remaining room,
    // and left never paints into centre or right.
    let right_start = (right_edge - widths[2]).max(left);
    let center_start = if widths[1] > 0.0 {
        let centred = (left + (w - widths[1]) / 2.0).round();
        let min_c = if widths[0] > 0.0 {
            left + widths[0] + inter_zone
        } else {
            left
        };
        let max_c = if widths[2] > 0.0 {
            (right_start - inter_zone - widths[1]).max(left)
        } else {
            (right_edge - widths[1]).max(left)
        };
        centred.clamp(min_c.min(max_c), max_c)
    } else {
        left
    };
    let left_limit = if widths[1] > 0.0 {
        (center_start - inter_zone).max(left)
    } else if widths[2] > 0.0 {
        (right_start - inter_zone).max(left)
    } else {
        right_edge
    };
    let center_limit = if widths[2] > 0.0 {
        (right_start - inter_zone).max(center_start)
    } else {
        right_edge
    };
    let zone_bounds = [
        (left, left_limit),
        (center_start, center_limit),
        (right_start, right_edge),
    ];
    let sep_h = (h * 0.5).round().clamp(px(10.0), px(16.0));
    let sep_top = (m + (h - sep_h) / 2.0).round();
    for (z, groups) in groups.iter().enumerate() {
        let (start_x, limit_x) = zone_bounds[z];
        let mut x = start_x;
        if islands {
            for group in groups {
                let gw = group_width(group);
                if x >= limit_x {
                    break;
                }
                let drawn_gw = gw.min(limit_x - x);
                if drawn_gw > pad * 2.0 && !minimal {
                    panel(
                        &mut f,
                        &mut out,
                        Rect::new(x, m, drawn_gw, h),
                        radius,
                        tokens,
                    );
                }
                let item_limit = (x + drawn_gw - pad).max(x);
                x += pad;
                for c in group {
                    let remaining = (item_limit - x).max(0.0);
                    let drawn_w = if c.width <= remaining + 0.5 {
                        c.width
                    } else if c.flexible && remaining >= px(44.0) {
                        remaining.floor()
                    } else {
                        0.0
                    };
                    if drawn_w > 0.0 {
                        let rect = Rect::new(x, m, drawn_w, h);
                        if rect.left >= left && rect.right <= right_edge + 0.5 {
                            if minimal {
                                f.fill(rect, f.control_radius(h), Rgba::HIT);
                            }
                            item(
                                &mut f,
                                &mut out,
                                c,
                                rect,
                                config,
                                tokens,
                                tokens.text_shadow,
                            );
                        }
                        x += drawn_w + gap;
                    } else {
                        x += c.width + gap;
                    }
                }
                x += pad - gap + m;
            }
        } else {
            if z == 0 {
                x += pad;
            }
            let item_limit = if z == 2 {
                (limit_x - pad).max(start_x)
            } else {
                limit_x
            };
            let mut drew_group = false;
            for (gi, group) in groups.iter().enumerate() {
                if x >= item_limit {
                    break;
                }
                if gi > 0 && drew_group {
                    // Only draw the hairline if the next group has room to show at least one item.
                    let next_fits = group.first().is_some_and(|first| {
                        let rem = (item_limit - (x + sep_slot)).max(0.0);
                        first.width <= rem + 0.5 || (first.flexible && rem >= px(44.0))
                    });
                    if !next_fits {
                        break;
                    }
                    let sep_x = (x + (sep_slot - sep_line) / 2.0).round();
                    if minimal {
                        if tokens.text_shadow {
                            let drop = px(1.0).max(1.0);
                            f.fill(
                                Rect::new(sep_x, sep_top + drop, sep_line, sep_h),
                                0.0,
                                tokens.theme.color.shadow,
                            );
                        }
                        f.fill(
                            Rect::new(sep_x, sep_top, sep_line, sep_h),
                            0.0,
                            tokens.theme.color.quaternary,
                        );
                    } else {
                        f.separator_v(sep_top, sep_top + sep_h, sep_x);
                    }
                    x += sep_slot;
                }
                let mut drew_any = false;
                for (ci, c) in group.iter().enumerate() {
                    let remaining = (item_limit - x).max(0.0);
                    let drawn_w = if c.width <= remaining + 0.5 {
                        c.width
                    } else if c.flexible && remaining >= px(44.0) {
                        remaining.floor()
                    } else {
                        0.0
                    };
                    if drawn_w > 0.0 {
                        let rect = Rect::new(x, m, drawn_w, h);
                        if rect.left >= left && rect.right <= right_edge + 0.5 {
                            if minimal {
                                let r = f.control_radius(h);
                                f.fill(rect, r, Rgba::HIT);
                            }
                            item(
                                &mut f,
                                &mut out,
                                c,
                                rect,
                                config,
                                tokens,
                                tokens.text_shadow,
                            );
                            drew_any = true;
                        }
                        x += drawn_w;
                    } else {
                        x += c.width;
                    }
                    if ci + 1 < group.len() {
                        x += gap;
                    }
                }
                drew_group |= drew_any;
            }
        }
    }
    let list = f.list;
    out.finish(list, (width, (h + 2.0 * m).ceil() as u32))
}

/// Live pin-reorder visual state while dragging a dock item (none at rest).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockDrag {
    /// Key of the dock item being dragged.
    pub key: String,
    /// Target pin slot index (`0..=pinned_count`) where releasing will insert it, or `None` when
    /// dragged far enough off the dock to unpin.
    pub insert_before: Option<usize>,
    /// Dragged past the unpin threshold.
    pub unpin: bool,
}

/// Which of the groups between the `|` of `list` holds `content`.
fn place(list: &[ModuleRef], content: &Content) -> usize {
    let module = match &content.target {
        Target::Module(module) => module.clone(),
        Target::Tray(_) => ModuleRef::Builtin(Module::Tray),
        Target::Workspace(_) => ModuleRef::Builtin(Module::Workspaces),
        _ => ModuleRef::Builtin(Module::Windows),
    };
    list.iter().take_while(|m| **m != module).filter(|m| **m == ModuleRef::Break).count()
}

/// A dock's paddings, device px: at the icons' sides, and towards the screen's middle and edge.
struct DockPads {
    pad: f32,
    side: f32,
    inner: f32,
    edge: f32,
}

impl DockPads {
    /// The plate's, or the taskbar's.
    fn thickness(&self, config: &BarsConfig, scale: f32) -> f32 {
        (config.dock.size() as f32 * scale).round() + self.inner + self.edge
    }
}

/// Floating docks get Tahoe-proportioned side padding and dedicated edge room so running
/// indicator dots sit comfortably inside the plate instead of clipping its bottom rim.
fn dock_pads(config: &BarsConfig, scale: f32) -> DockPads {
    let d = &config.dock;
    let px = |v: f32| (v * scale).round();
    let pad = px(d.padding.unwrap_or(5.0) as f32);
    if d.style == DockStyle::Taskbar {
        return DockPads { pad, side: pad, inner: pad, edge: pad };
    }
    let inner = pad.max(px(6.0));
    let marked = !matches!(d.indicator, IndicatorStyle::None | IndicatorStyle::Tile);
    DockPads { pad, side: pad.max(px(8.0)), inner, edge: if marked { pad.max(px(10.0)) } else { inner } }
}

/// The macOS Dock, or a taskbar. A stable cropped envelope: magnification changes content and
/// plates, never monitor-sized buffers.
#[allow(clippy::too_many_arguments)]
pub fn dock(
    config: &BarsConfig,
    model: &Model,
    apps: &[Item],
    tokens: &Tokens,
    scale: f32,
    extent: (u32, u32),
    zoom: &[(f32, f32)],
    hops: &[f32],
    ui: &mut Ui,
    images: &mut Images,
    hot: Option<&Interaction>,
) -> Frame {
    dock_with_drag(
        config, model, apps, tokens, scale, extent, zoom, hops, ui, images, hot, None,
    )
}

/// Like [`dock`], with optional live pin-drag insertion feedback.
#[allow(clippy::too_many_arguments)]
pub(super) fn dock_with_drag(
    config: &BarsConfig,
    model: &Model,
    apps: &[Item],
    tokens: &Tokens,
    scale: f32,
    extent: (u32, u32),
    zoom: &[(f32, f32)],
    hops: &[f32],
    ui: &mut Ui,
    images: &mut Images,
    hot: Option<&Interaction>,
    drag: Option<&DockDrag>,
) -> Frame {
    let d = &config.dock;
    let theme = &tokens.theme;
    let c = theme.color;
    let horizontal = matches!(d.position, DockPosition::Bottom | DockPosition::Top);
    let taskbar = d.style == DockStyle::Taskbar;
    let titled = taskbar && d.titles && horizontal;
    let px = |v: f32| (v * scale).round();
    let size = px(d.size() as f32);
    let DockPads { pad, side: side_pad, inner: inner_pad, edge: edge_pad } = dock_pads(config, scale);
    let gap = px(d.spacing.unwrap_or(6.0) as f32);
    // Islands: one plate per group (the modules between two `|`, pinned, running, extras), apart
    // by a gap of wallpaper.
    let islands = d.islands && !taskbar && !tokens.bare;
    // macOS's dividers: between the kept apps and the others, and before the trash. A divider
    // takes one more gap and its hairline; between islands, both plates' padding and a gap.
    let divider = if islands {
        2.0 * side_pad + px(8.0)
    } else {
        gap + px(1.0).max(1.0)
    };
    let split = (!taskbar)
        .then(|| apps.iter().position(|a| !a.pinned))
        .flatten()
        .filter(|&i| i > 0);
    let extras_divider = !taskbar && !apps.is_empty() && !d.extras.is_empty();
    // Between two runs of icons, on top of the gap every icon has after it.
    let run_divider = if islands { divider - gap } else { divider };
    let dividers = split.map_or(0.0, |_| run_divider) + if extras_divider { run_divider } else { 0.0 };
    let module_lists = [config.dock.left.as_slice(), &config.dock.right];
    let mut groups = zones(
        &module_lists,
        model,
        config,
        BarKind::Dock,
        ui,
        images,
        tokens,
        scale,
    );
    fold(&mut groups, tokens.unfolded);
    for zone in &mut groups {
        zone.retain(|group| !group.is_empty());
    }
    let group_width = |group: &[Content]| group.iter().map(|c| c.width + gap).sum::<f32>();
    let sides = [0, 1].map(|i: usize| {
        let own = if islands { divider - gap } else { 0.0 };
        groups[i].iter().map(|group| group_width(group) + own).sum::<f32>()
    });
    let along = if horizontal { extent.0 } else { extent.1 } as f32;
    // Keep all apps and extras on a narrow display. On a floating dock the
    // configured size is an upper bound, with the same size for every slot.
    let slots = apps.len() + d.extras.len();
    let size = if !taskbar && slots > 0 {
        let fixed = sides[0] + sides[1] + 2.0 * side_pad + dividers + (slots - 1) as f32 * gap;
        size.min(((along - fixed) / slots as f32).floor().max(1.0))
    } else {
        size
    };
    let plate_thickness = size + inner_pad + edge_pad;
    let plate_radius = if taskbar
        && d.margin.unwrap_or_default() == 0.0
        && !tokens.explicit_radius
        && d.look.radius.is_none()
    {
        0.0
    } else if taskbar
        || tokens.explicit_radius
        || d.look.radius.is_some()
        || theme.style == glaze_ui::Style::Fluent
    {
        px(tokens.radius)
    } else {
        px(tokens.radius).max((size * 0.225 + side_pad).round().min(px(20.0)))
    }
    .min(plate_thickness / 2.0);
    let length = if taskbar {
        px(if titled {
            d.button.unwrap_or(168.0)
        } else {
            d.button.unwrap_or(d.size() + 16.0)
        } as f32)
    } else {
        size
    };
    // Show Desktop is anchored after the tray. It takes no space in the centred group.
    let sliver = taskbar && d.extras.contains(&Extra::Desktop);
    let end_pad = if sliver {
        side_pad.max(px(6.0))
    } else {
        side_pad
    };
    let extras = (d.extras.len() - usize::from(sliver)) as f32 * (size + gap);
    let length = if taskbar && !apps.is_empty() {
        let room = along - sides[0] - sides[1] - side_pad - end_pad - extras + gap;
        length.min(((room / apps.len() as f32).floor() - gap).max(size))
    } else {
        length
    };
    let base = apps.len() as f32 * (length + gap) + extras + 2.0 * side_pad - gap + dividers;
    // Off unless asked for: no zoom, no room kept for one.
    let magnified = if d.magnify.enabled {
        d.magnify.scale as f32
    } else {
        1.0
    };
    let extra = if taskbar {
        0.0
    } else {
        size * (magnified - 1.0) * d.magnify.range as f32 * 2.0
    };
    // Islands still on their way can reach past where they will rest.
    let slack = tokens.glide.values().map(|(from, to)| from.abs().max(to.abs())).fold(0.0, f32::max);
    let envelope = if taskbar {
        along
    } else {
        (base + sides[0] + sides[1] + extra + px(24.0) + 2.0 * slack.ceil()).min(along)
    }
    .max(1.0);
    let across = if taskbar {
        size + 2.0 * pad
    } else {
        (size * magnified + inner_pad + edge_pad + px(24.0)).round()
    };
    let dimensions = if horizontal {
        (envelope.ceil() as u32, across.ceil() as u32)
    } else {
        (across.ceil() as u32, envelope.ceil() as u32)
    };
    let convert = |a: f32, b: f32, w: f32, h: f32| {
        if horizontal {
            Rect::new(a, b, w, h)
        } else {
            Rect::new(b, a, h, w)
        }
    };
    let forward = matches!(d.position, DockPosition::Top | DockPosition::Left);
    let edge = if forward {
        edge_pad
    } else {
        across - size - edge_pad
    };
    let plate_top = if forward {
        edge - edge_pad
    } else {
        edge - inner_pad
    };
    let start = if taskbar {
        if d.align == ItemsAlign::Start {
            sides[0]
        } else {
            // Windows 11: Start leads the centred apps, the group centred as one.
            let last = envelope - end_pad - sides[1] - base + side_pad;
            ((envelope - base + sides[0]) / 2.0).min(last).max(sides[0])
        }
    } else {
        (envelope - base - sides[0] - sides[1]) / 2.0 + sides[0]
    }
    .round();
    // Where app `i` starts along the dock, past the dividers before it.
    let along_at = |i: usize, shift: f32| {
        start
            + side_pad
            + i as f32 * (length + gap)
            + shift
            + split.filter(|&s| i >= s).map_or(0.0, |_| run_divider)
    };
    let count = apps.len();
    let first_extra = along_at(count, 0.0) + if extras_divider { run_divider } else { 0.0 };
    // The magnifiable slots' resting centres: the apps, then the extras. `zoom` gives each its
    // scale and the shift of its centre, so a magnified icon pushes its neighbours (and the
    // dividers between them) along instead of growing over them.
    let rest: Vec<f32> = (0..count)
        .map(|i| along_at(i, 0.0) + length / 2.0)
        .chain((0..d.extras.len()).map(|e| first_extra + e as f32 * (size + gap) + size / 2.0))
        .collect();
    // On a crowded dock the lens must fit in the space left at both ends.
    // Limit scale and displacement together so the outer icons never pop out.
    let room = (start - sides[0])
        .min(envelope - start - base - sides[1])
        .max(0.0);
    let growth = zoom
        .iter()
        .map(|&(s, x)| x.abs() + (s - 1.0) * size * 0.5)
        .fold(0.0_f32, f32::max);
    let strength = if growth > room { room / growth } else { 1.0 };
    // The runs of apps and extras that are islands of their own, and each one's glide.
    let runs = [(0..split.unwrap_or(count), "pinned"), (split.unwrap_or(count)..count, "running"), (count..rest.len(), "extras")];
    let glide = |key: &str| tokens.glide.get(key).copied().filter(|_| islands).unwrap_or_default();
    let drift = |k: usize| {
        let (from, to) = runs.iter().find(|(run, _)| run.contains(&k)).map_or((0.0, 0.0), |(_, key)| glide(key));
        (from + to) / 2.0
    };
    let zoomed = |k: usize| {
        let (s, x) = zoom.get(k).copied().unwrap_or((1.0, 0.0));
        (1.0 + (s - 1.0) * strength, x * strength + drift(k))
    };
    // Where slot `k`'s icon spans along the dock, magnified and pushed.
    let span = |k: usize| {
        let (factor, shift) = zoomed(k);
        let centre = rest.get(k).copied().unwrap_or(start) + shift;
        let half = size * factor / 2.0;
        (centre - half, centre + half)
    };
    // How far the magnified icons push what stands before and after them.
    let push = rest.first().zip(rest.last()).map_or((0.0, 0.0), |(first, last)| {
        let end = rest.len() - 1;
        (span(0).0 - drift(0) - (first - size / 2.0), span(end).1 - drift(end) - (last + size / 2.0))
    });
    // Icons come in size buckets from resting to fully magnified, all built while the dock rests
    // (so a magnification sweep never decodes or rasterizes one); a frame draws each icon from the
    // smallest bucket at or above its size, so the renderer scales it by at most one step.
    const STEPS: usize = 3;
    let buckets: [u32; STEPS + 1] = std::array::from_fn(|k| {
        (size * (1.0 + (magnified - 1.0) * k as f32 / STEPS as f32)).round() as u32
    });
    let icons: Vec<Option<Arc<Image>>> = apps
        .iter()
        .enumerate()
        .map(|(i, app)| {
            let factor = zoomed(i).0;
            if d.magnify.enabled && magnified > 1.001 && factor <= 1.001 {
                for &bucket in &buckets[1..] {
                    app_icon(ui, images, app, c.label, bucket, d.app_icons);
                }
            }
            let want = (size * factor).round() as u32;
            let at = buckets
                .into_iter()
                .find(|&b| b >= want)
                .unwrap_or(buckets[STEPS]);
            app_icon(ui, images, app, c.label, at, d.app_icons)
        })
        .collect();
    let extra_glyphs: Vec<Glyph> = d
        .extras
        .iter()
        .map(|extra| {
            let (icon, full) = match extra {
                Extra::Desktop => (Icon::Desktop, false),
                Extra::Trash => (Icon::Delete, model.trash_full),
            };
            themed(icon, c.label, size as u32, ui, images, full)
        })
        .collect();
    let input = hot.cloned().unwrap_or_default();
    let mut out = Out::default();
    let mut f = kit::Frame::new(&mut ui.text, theme, scale, &input);
    // The plate hugs the magnified run, as the Dock's does: from the first icon to the last.
    let (panel_start, panel_length) = if taskbar {
        (0.0, envelope)
    } else if rest.is_empty() {
        (start - sides[0], base + sides[0] + sides[1])
    } else {
        let from = rest[0] - size / 2.0 + push.0 - side_pad - sides[0];
        let to = rest[rest.len() - 1] + size / 2.0 + push.1 + side_pad + sides[1];
        (from, to - from)
    };
    let plate = |a: f32, length: f32| convert(a, plate_top, length, plate_thickness);
    let middle = envelope / 2.0;
    if islands {
        // Pinned apps, the other running apps, the extras: each its own plate.
        for (run, key) in runs.iter().filter(|(run, _)| !run.is_empty()) {
            let (first, last) = (run.start, run.end - 1);
            let half = size / 2.0 + side_pad;
            let (from, to) = (rest[first] - half, rest[last] + half);
            out.islands.push(Island { key: (*key).into(), from: from - middle, to: to - middle });
            // The ends of the run, whose icons went half of the island's own growth along.
            let grown = (glide(key).1 - glide(key).0) / 2.0;
            let (from, to) = (span(first).0 - side_pad - grown, span(last).1 + side_pad + grown);
            panel(&mut f, &mut out, plate(from, to - from), plate_radius.min((to - from) / 2.0), tokens);
        }
    } else if !tokens.bare {
        panel(
            &mut f,
            &mut out,
            plate(panel_start, panel_length),
            plate_radius,
            tokens,
        );
    } else {
        f.fill(plate(panel_start, panel_length), plate_radius, Rgba::HIT);
    }
    // The live pill comes and goes. Its island is the last one, so the others keep their windows.
    let mut pill = None;
    if taskbar || sides[0] > 0.0 || sides[1] > 0.0 {
        for (i, zone) in groups.iter().enumerate().take(2) {
            let mut a = if i == 0 {
                if !taskbar {
                    panel_start + side_pad
                } else if d.align == ItemsAlign::Start {
                    side_pad
                } else {
                    start + side_pad - sides[0]
                }
            } else if taskbar {
                envelope - sides[1] - end_pad
            } else if islands {
                panel_start + panel_length - side_pad - sides[1] + divider
            } else {
                panel_start + panel_length - sides[1] - side_pad
            };
            for group in zone {
                let mut drift = 0.0;
                let mut cut = false;
                if islands {
                    let key = format!("{i}-{}", place(module_lists[i], &group[0]));
                    let (from, to) = (a - side_pad, a - side_pad + group_width(group) - gap + 2.0 * side_pad);
                    let (late_from, late_to) = glide(&key);
                    let pushed = if i == 0 { push.0 } else { push.1 } + middle;
                    out.islands.push(Island { key, from: from - pushed, to: to - pushed });
                    let body = plate(from + late_from, (to + late_to - from - late_from).max(1.0));
                    let along = if horizontal { body.width() } else { body.height() };
                    panel(&mut f, &mut out, body, plate_radius.min(along / 2.0), tokens);
                    if group.iter().any(|c| c.live.is_some()) {
                        pill = Some(out.shapes.len() - 1);
                    }
                    drift = ((late_from + late_to) / 2.0).round();
                    // One that is still growing shows no more than it has room for.
                    cut = late_to - late_from < -1.0;
                    if cut {
                        f.push(Op::Clip { rect: body });
                    }
                }
                for content in group {
                    let rect = if taskbar {
                        convert(a, 0.0, content.width, across)
                    } else {
                        convert(a + drift, plate_top, content.width, plate_thickness)
                    };
                    item(&mut f, &mut out, content, rect, config, tokens, tokens.bare);
                    a += content.width + gap;
                }
                if cut {
                    f.push(Op::Unclip);
                }
                if islands {
                    a += divider - gap;
                }
            }
        }
    }
    if let Some(i) = pill {
        let shape = out.shapes.remove(i);
        out.shapes.push(shape);
    }
    // Layered windows pass clicks through completely transparent pixels. Keep a
    // continuous hit area above the plate as the pointer crosses icon cutouts
    // and the narrow gaps between magnified neighbors.
    if !taskbar && !islands {
        for k in 0..rest.len() {
            let reach = (size * (zoomed(k).0 - 1.0)).round() - inner_pad;
            if reach > 0.0 {
                let (left, right) = span(k);
                let from = if k == 0 {
                    left
                } else {
                    (span(k - 1).1 + left) * 0.5
                };
                let to = if k + 1 == rest.len() {
                    right
                } else {
                    (right + span(k + 1).0) * 0.5
                };
                let across = if forward {
                    plate_top + plate_thickness
                } else {
                    plate_top - reach
                };
                f.fill(
                    convert(from.floor(), across, to.ceil() - from.floor(), reach),
                    0.0,
                    Rgba::HIT,
                );
            }
        }
    }
    // What slot `k` answers for: up to halfway to its neighbour. A divider and the plate's ends
    // stay the dock's own, for its menu.
    let slot = |k: usize| {
        let extent = |k: usize| {
            if taskbar && k < count {
                let a = along_at(k, zoomed(k).1);
                (a, a + length)
            } else {
                span(k)
            }
        };
        let divided = |k: usize| split == Some(k) || (extras_divider && k == count);
        let (left, right) = extent(k);
        let from = if k == 0 || divided(k) { left - gap / 2.0 } else { (extent(k - 1).1 + left) / 2.0 };
        let to = if k + 1 == rest.len() || divided(k + 1) {
            right + gap / 2.0
        } else {
            (right + extent(k + 1).0) / 2.0
        };
        if taskbar {
            convert(from, 0.0, to - from, across)
        } else {
            convert(from, plate_top, to - from, plate_thickness)
        }
    };
    let press_opacity = |id, state| {
        let press = tokens
            .interaction
            .get(&id)
            .map_or(f32::from(state == State::Pressed), |v| v.1.clamp(0.0, 1.0));
        1.0 - 0.28 * press
    };
    let badges = crate::integrations::dock_badges(apps);
    for (i, app) in apps.iter().enumerate() {
        let (factor, shift) = zoomed(i);
        let a = along_at(i, shift);
        let rect = convert(a, edge, length, size);
        if (taskbar && a + length > envelope - sides[1] - end_pad)
            || rect.right > dimensions.0 as f32
            || rect.bottom > dimensions.1 as f32
            || rect.left < 0.0
            || rect.top < 0.0
        {
            continue;
        }
        let s = (size * factor).round();
        let motion = hops.get(i).copied().unwrap_or(0.0);
        let hop = motion.max(0.0);
        let b = if forward {
            edge + hop
        } else {
            edge + size - s - hop
        };
        let icon_rect = convert(
            (a + if titled { 0.0 } else { (length - s) / 2.0 }).round(),
            b.round(),
            s,
            s,
        );
        let id = out.add(Target::Dock(app.clone()));
        let active = app.windows.iter().any(|w| w.active);
        let selected = tokens
            .activation
            .get(&i)
            .copied()
            .unwrap_or(f32::from(active));
        let state = f.state(id, true);
        let wash = if !taskbar {
            icon_rect.inflate(f.px(2.0))
        } else {
            // The wash fits its own button, with room above and below for focus and
            // the running mark. Adjacent buttons never paint over one another.
            let inset = px(4.0).min(pad);
            convert(a, inset, length, across - 2.0 * inset)
        };
        let radius = tokens.styles.item_radius.map_or_else(
            || {
                if taskbar {
                    f.control_radius(wash.height())
                        .min(f.px(theme.radius.small + 2.0))
                } else {
                    // Concentric with the squircle icon tile inside the 2 px wash inflate.
                    (s * 0.225 + f.px(2.0)).round()
                }
            },
            |r| f.px(r).min(wash.height() / 2.0),
        );
        let visual = tokens.item(id, state, false);
        if taskbar {
            // Selection is independent of press: a foreground app stays full size.
            let current = if tokens.styles.configured_items {
                tokens.styles.items[2].fill
            } else {
                c.hover
            };
            f.fill(wash, radius, current.with_alpha(current.a * selected));
            item_wash(&mut f, wash, radius, visual);
        } else if state != State::Rest || tokens.interaction.contains_key(&id) {
            // Floating dock icons stay clean at rest (running/active state is the indicator dot);
            // hover/press draw a quiet concentric wash inside the padding.
            item_wash(&mut f, wash, radius, visual);
        }
        // A pressed icon sinks a little and darkens, as the Dock's do; the rest is the
        // magnification and the name's tooltip.
        let dragged = drag.is_some_and(|d| d.key == app.key);
        let sink = icon_rect.width() * (1.0 - visual.scale) / 2.0;
        let shown = icon_rect.inflate(-sink.round());
        // Booby mode: the icon stands on its lower edge and bulges sideways as it flattens.
        let squashed = |at: Rect| match tokens.squash.get(&i) {
            Some(squash) => {
                let (dw, dh) = (at.width() * 0.16 * squash, at.height() * 0.24 * squash);
                Rect::new(at.left - dw / 2.0, at.top + dh, at.width() + dw, at.height() - dh)
            }
            None => at,
        };
        let fade = (if motion < 0.0 { -motion } else { 1.0 })
            * if dragged {
                if drag.is_some_and(|d| d.unpin) {
                    0.28
                } else {
                    0.48
                }
            } else if d.dim {
                0.5 + 0.5 * selected
            } else {
                1.0
            };
        let attention = app.windows.iter().any(|w| w.attention);
        let mark = {
            let indicator = &d.look.indicator;
            let color = if attention {
                indicator
                    .attention
                    .as_ref()
                    .map_or(c.warning, |v| tokens.color(v))
            } else {
                let running = indicator
                    .running
                    .as_ref()
                    .map_or(c.secondary, |v| tokens.color(v));
                let foreground = indicator
                    .active
                    .as_ref()
                    .map_or(c.label, |v| tokens.color(v));
                super::styling::mix_ink(running, foreground, selected)
            };
            color.with_alpha(color.a * fade)
        };
        // A tile behind the icon in place of a mark under it.
        if d.indicator == IndicatorStyle::Tile && !app.windows.is_empty() {
            let tile = if taskbar { wash } else { icon_rect.inflate(f.px(4.0).min(gap / 2.0 - 1.0).max(1.0)) };
            let strength = if attention { 0.34 } else { 0.10 + 0.12 * selected };
            f.fill(tile, radius + f.px(1.0), mark.with_alpha(mark.a * strength));
        }
        match &icons[i] {
            Some(image) => {
                f.push(Op::Image {
                    rect: squashed(fit(image, shown)),
                    image: image.clone(),
                    opacity: fade * press_opacity(id, state),
                    source: None,
                });
            }
            None => {
                // No icon: a tile with the app's initial, at the corner ratio of app icons.
                f.fill(
                    squashed(shown),
                    shown.width() * 0.225,
                    c.fill.with_alpha(c.fill.a * fade),
                );
                let letter = app
                    .name
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string();
                f.text_in(
                    shown,
                    &letter,
                    TextRole::Title2,
                    if tokens.styles.item_color {
                        visual.color.with_alpha(fade)
                    } else {
                        c.label.with_alpha(fade)
                    },
                    Align::Center,
                );
            }
        }
        if titled && length > size + px(8.0) {
            let title = app
                .windows
                .first()
                .map_or(app.name.as_str(), |w| w.title.as_str());
            let text = Rect::new(a + size + px(8.0), edge, length - size - px(8.0), size);
            let font = tokens.font.scaled(scale);
            let (_, h) = f.text.measure("Ag", &font);
            let y = text.top + ((text.height() - h) / 2.0).round();
            let fitted = bar_label(f.text, title, &font, text.width());
            f.label_styled(
                text.left,
                y,
                &fitted,
                &font,
                if tokens.styles.item_color {
                    visual.color
                } else {
                    c.label
                },
                text.width(),
            );
        }
        if !app.windows.is_empty() && !matches!(d.indicator, IndicatorStyle::None | IndicatorStyle::Tile) {
            let dots = app.windows.len().min(4) as f32;
            let (w, thickness) = match d.indicator {
                IndicatorStyle::Dots => (px(4.0) * dots + px(3.0) * (dots - 1.0), px(4.0)),
                IndicatorStyle::Line => (size, px(3.0)),
                // Active floating-dock dot is 5 px vs 4 px for background running apps so the
                // foreground app reads at a glance.
                IndicatorStyle::Dot if !taskbar => (px(4.0 + selected), px(4.0 + selected)),
                IndicatorStyle::Dot => (px(4.0), px(4.0)),
                IndicatorStyle::Bar => ((length * 0.65).round(), px(2.0)),
                // Windows 11's pill: 6 px running, 16 px for the app in front, 3 px thick.
                IndicatorStyle::Pill => (px(6.0 + 10.0 * selected), px(3.0)),
                _ => (px(8.0 + 8.0 * selected), px(4.0)),
            };
            let color = mark;
            // Centred cleanly in the dedicated indicator edge padding between icon and plate rim.
            let middle = if forward {
                edge - edge_pad / 2.0
            } else {
                edge + size + edge_pad / 2.0
            };
            let along = (a + (length - w) / 2.0).round();
            let dot = convert(along, (middle - thickness / 2.0).round(), w, thickness);
            let radius = if d.indicator == IndicatorStyle::Bar {
                0.0
            } else {
                thickness / 2.0
            };
            if d.indicator == IndicatorStyle::Glow && selected > 0.0 {
                for (spread, alpha) in [(3.0, 0.10), (1.5, 0.22)] {
                    let spread = px(spread);
                    f.fill(
                        dot.inflate(spread),
                        radius + spread,
                        color.with_alpha(color.a * alpha * selected),
                    );
                }
            }
            if d.indicator == IndicatorStyle::Dots {
                for i in 0..dots as usize {
                    let at = along + i as f32 * px(7.0);
                    f.fill(convert(at, (middle - thickness / 2.0).round(), thickness, thickness), radius, color);
                }
            } else {
                f.fill(dot, radius, color);
            }
        }
        let notifications = badges.get(i).copied().unwrap_or_default();
        let badge_label;
        let label = if notifications > 0 {
            if !dragged {
                notification_badge(&mut f, shown, notifications, fade, dimensions);
            }
            badge_label = format!(
                "{} · {notifications} retained Windows notification{}",
                app.name,
                if notifications == 1 { "" } else { "s" }
            );
            &badge_label
        } else {
            &app.name
        };
        if notifications == 0 && d.counter && app.windows.len() > 1 && !dragged {
            let count = app.windows.len().min(99).to_string();
            let badge_style = f.font(TextRole::Caption);
            let badge_w = (f.text.measure(&count, &badge_style).0 + f.px(12.0)).max(f.px(18.0));
            let x = (shown.right - badge_w + f.px(4.0))
                .clamp(0.0, (dimensions.0 as f32 - badge_w).max(0.0));
            let y = (shown.top + f.px(6.0)).max(f.px(9.0));
            f.badge(x, y, &count, Some(c.accent));
        }
        f.focus_ring(id, wash, radius);
        let hit = if taskbar {
            convert(a, 0.0, length, across)
        } else {
            rect.union(icon_rect)
        };
        out.slots.push((slot(i), id));
        f.hit(id, hit, Role::Button, label, true, None);
    }
    // Live pin-drag insertion bar between dock pins (only while actively dragging).
    let mut drag_at_split = false;
    if let Some(drag) = drag
        && !drag.unpin
        && let Some(slot) = drag.insert_before
    {
        let pinned_indices: Vec<usize> = apps
            .iter()
            .enumerate()
            .filter(|(_, a)| a.pinned && a.key != drag.key)
            .map(|(i, _)| i)
            .collect();
        drag_at_split = split.is_some() && slot == pinned_indices.len();
        let bar_at = if pinned_indices.is_empty() {
            Some(start + side_pad - gap / 2.0)
        } else if slot == 0 {
            Some(along_at(pinned_indices[0], 0.0) - gap / 2.0)
        } else if let Some(&prev) = pinned_indices.get(slot.saturating_sub(1)) {
            Some(along_at(prev, 0.0) + length + gap / 2.0)
        } else {
            None
        };
        if let Some(at) = bar_at {
            let thick = px(3.0).max(2.0);
            let inset = px(4.0);
            let line = convert(
                (at - thick / 2.0).round(),
                edge + inset,
                thick,
                (size - 2.0 * inset).max(px(8.0)),
            );
            f.fill(line, thick / 2.0, c.accent);
        }
    }
    // The divider between the kept apps and the others (suppressed while the drag bar sits there).
    let across_line = |f: &kit::Frame| {
        let inset = f.px(6.0);
        (edge + inset, edge + size - inset)
    };
    // Dividers sit midway between their neighbours' magnified edges, so nothing covers one.
    let between = |k: usize| ((span(k - 1).1 + span(k).0) / 2.0).round();
    if let Some(s) = split.filter(|_| !islands && !drag_at_split) {
        let (from, to) = across_line(&f);
        divide(&mut f, horizontal, from, to, between(s));
    }
    for (i, extra) in d.extras.iter().enumerate() {
        let label = if *extra == Extra::Desktop {
            "Show desktop"
        } else if model.trash_full {
            "Recycle Bin (full)"
        } else {
            "Recycle Bin"
        };
        if taskbar && *extra == Extra::Desktop {
            // Windows' sliver at the far end, after a hairline.
            let sliver = f.px(6.0);
            let rect = convert(envelope - sliver, 0.0, sliver, across);
            let id = out.add(Target::Extra(*extra));
            f.wash(id, rect, 0.0, true);
            let inset = f.px(4.0);
            divide(&mut f, horizontal, inset, across - inset, envelope - sliver);
            f.hit(id, rect, Role::Button, label, true, None);
            continue;
        }
        let k = count + i;
        if i == 0 && extras_divider && !islands {
            let (from, to) = across_line(&f);
            divide(&mut f, horizontal, from, to, between(k));
        }
        // The extras magnify with the apps, growing away from the screen edge.
        let s = (size * zoomed(k).0).round();
        let b = if forward { edge } else { edge + size - s };
        let rect = convert(span(k).0.round(), b.round(), s, s);
        let id = out.add(Target::Extra(*extra));
        let state = f.state(id, true);
        let visual = tokens.item(id, state, false);
        let wash = rect.inflate(f.px(2.0));
        let radius = tokens.styles.item_radius.map_or_else(
            || {
                if taskbar {
                    f.px(theme.radius.small + 2.0)
                } else {
                    (rect.width() * 0.225 + f.px(2.0)).round()
                }
            },
            |r| f.px(r).min(wash.height() / 2.0),
        );
        if state != State::Rest || tokens.interaction.contains_key(&id) {
            item_wash(&mut f, wash, radius, visual);
        }
        let sink = (rect.width() * (1.0 - visual.scale) / 2.0).round();
        let shown = rect.inflate(-sink);
        match &extra_glyphs[i] {
            Glyph::Image(image) => {
                f.push(Op::Image {
                    rect: fit(image, shown),
                    image: image.clone(),
                    opacity: press_opacity(id, state),
                    source: None,
                });
            }
            Glyph::Icon(icon) => {
                // On floating docks, anchor the Recycle Bin / Show Desktop inside the same quiet
                // squircle geometry as app tiles so wireframe icons match their neighbours' weight.
                if !taskbar {
                    let tile_fill = if *extra == Extra::Trash && model.trash_full {
                        c.accent_wash
                    } else {
                        c.fill
                    };
                    f.fill(shown, shown.width() * 0.225, tile_fill);
                }
                let ink = if *extra == Extra::Trash && model.trash_full {
                    c.accent
                } else {
                    c.label
                };
                let ink = if tokens.styles.item_color {
                    visual.color
                } else if state == State::Pressed {
                    c.secondary
                } else {
                    ink
                };
                let glyph_ratio = if taskbar { 0.56 } else { 0.46 };
                f.icon(
                    shown,
                    *icon,
                    (size / scale) * glyph_ratio * zoomed(k).0 * visual.scale,
                    ink,
                );
            }
            _ => {}
        }
        f.focus_ring(id, wash, radius);
        out.slots.push((slot(k), id));
        f.hit(id, rect, Role::Button, label, true, None);
    }
    let mut frame = out.finish(f.list, dimensions);
    frame.rest = rest;
    let outset = tokens.shadow_outset(scale);
    if outset > 0.0 {
        frame.list = frame.list.translated(outset, outset);
        for (rect, _) in &mut frame.shapes {
            *rect = rect.offset(outset, outset);
        }
        for (rect, _) in &mut frame.slots {
            *rect = rect.offset(outset, outset);
        }
        for center in &mut frame.rest {
            *center += outset;
        }
        frame.size = (
            frame.size.0 + 2 * outset as u32,
            frame.size.1 + 2 * outset as u32,
        );
    }
    frame
}

/// `app`'s icon at `px` device pixels (its packaged logo, tinted `ink` when monochrome, else its
/// exe's icon); shared by the dock and its window previews.
pub fn app_icon(
    ui: &Ui,
    images: &mut Images,
    app: &Item,
    ink: Rgba,
    px: u32,
    look: AppIcons,
) -> Option<Arc<Image>> {
    images
        .app(app)
        .and_then(|(source, mono)| if mono { images.sized(ui, &source, Some(ink), px) } else { images.app_sized(ui, &source, look, ink, px) })
        .or_else(|| {
            app.icon
                .as_deref()
                .and_then(|s| images.app_sized(ui, s, look, ink, px))
        })
}

/// Where `image` draws in `slot`: its longer side the slot's, centred on whole pixels. Images
/// come at the slot's size ([`Images::sized`]), so this is 1:1; an app that sent a smaller
/// tray icon is scaled up to match its neighbours, as Windows does.
fn fit(image: &Image, slot: Rect) -> Rect {
    let k = slot.width().min(slot.height()) / image.width.max(image.height).max(1) as f32;
    slot.place(
        (image.width as f32 * k).round(),
        (image.height as f32 * k).round(),
        Align::Center,
        Align::Center,
    )
}

fn notification_badge(f: &mut kit::Frame, icon: Rect, count: usize, fade: f32, size: (u32, u32)) {
    let text = if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    };
    let max_h = f.px(16.0);
    // Keep 48 DIP floating dock badges at 16 DIP; scale down proportionally on compact 24 DIP
    // taskbar icons so the badge never covers two-thirds of the icon.
    let height = max_h.min((icon.height() * 0.56).round().max(f.px(12.0)));
    let font_size = if height < max_h {
        (f.px(10.0) * (height / max_h)).round().max(8.0)
    } else {
        f.px(10.0)
    };
    let style = TextStyle::new("Segoe UI", font_size);
    let (w, h) = f.text.measure(&text, &style);
    let width = height.max((w + f.px(6.0)).ceil());
    let rect = Rect::new(
        (icon.right + f.px(2.0) - width).clamp(0.0, (size.0 as f32 - width).max(0.0)),
        (icon.bottom - height).clamp(0.0, (size.1 as f32 - height).max(0.0)),
        width,
        height,
    );
    f.fill(rect, height / 2.0, Rgba::rgb8([207, 59, 68], fade));
    f.push(Op::Text {
        rect: rect.place(w, h, Align::Center, Align::Center),
        text: text.into(),
        style,
        color: Rgba::rgb8([255, 255, 255], fade),
    });
}

/// A hairline across the dock at `at` along it, from `from` to `to` across.
fn divide(f: &mut kit::Frame, horizontal: bool, from: f32, to: f32, at: f32) {
    if horizontal {
        f.separator_v(from, to, at);
    } else {
        f.separator(from, to, at);
    }
}
