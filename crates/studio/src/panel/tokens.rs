//! Desktop palette and radius scale for the standalone Studio workbench and docked panel.

use glaze_ui::Rgba;
use glaze_ui::controls::Palette;
use glaze_ui::theme::{contrast, luminance, over};

/// Studio's desktop radius scale, independent of the desktop style being edited.
/// Controls use crisp rounded corners (`CONTROL`) rather than full pills.
pub mod radius {
    pub const XS: f32 = 4.0;
    pub const SMALL: f32 = 5.0;
    pub const CONTROL: f32 = 7.0;
    pub const MEDIUM: f32 = 10.0;
    pub const CARD: f32 = 12.0;
}

pub fn hex(v: u32) -> Rgba {
    Rgba::rgb8([(v >> 16) as u8, (v >> 8) as u8, v as u8], 1.0)
}

/// Semantic emerald for healthy / playing / connected indicators.
pub fn status_ok(dark: bool) -> Rgba {
    hex(if dark { 0x34d399 } else { 0x059669 })
}

/// Semantic amber for paused / warning indicators.
pub fn status_warn(dark: bool) -> Rgba {
    hex(if dark { 0xfbbf24 } else { 0xd97706 })
}

/// Semantic rose for stopped / error indicators.
pub fn status_err(dark: bool) -> Rgba {
    hex(if dark { 0xf87171 } else { 0xdc2626 })
}

pub fn palette(dark: bool) -> Palette {
    let mut p = if dark {
        Palette::dark()
    } else {
        Palette::light()
    };
    let choose = |d, l| hex(if dark { d } else { l });
    // Three planes, told apart by their tone and not by lines: chrome (sidebar and frame), bg (the
    // sheets) and panel (cards). What is pressed stands out from a card as a card does from its
    // sheet; what is typed into or slides along (well) lies deeper than both.
    p.chrome = choose(0x0c0d10, 0xeceef2);
    p.bg = choose(0x111318, 0xf3f5f8);
    p.panel = choose(0x1d2028, 0xffffff);
    p.fill = choose(0x2a2e39, 0xdce1e9);
    p.well = choose(0x0b0c0f, 0xe8ebf0);
    p.hover = choose(0x333845, 0xd2d8e2);
    p.selected = choose(0x363d4e, 0xcbd5e6);
    p.line = choose(0x2c313d, 0xdde1ea);
    p.edge = choose(0x3c4252, 0xbac2d0);
    p.ink1 = choose(0xf3f5f8, 0x111318);
    p.ink2 = choose(0xc2c7d4, 0x3e4454);
    p.ink3 = choose(0x878ea0, 0x6a7285);
    p.ink4 = choose(0x626878, 0x8a92a4);
    p.solid = p.ink1;
    p.on_solid = p.chrome;
    p.solid_hover = choose(0xdce0ea, 0x2c3140);
    p
}

/// The person's theme as Studio's planes, controls and text: the surface, tint and accent the
/// shell and the other apps use. Everything here is opaque; only the window itself is frosted.
pub fn themed(theme: &glaze_ui::Theme) -> Palette {
    let window = theme.color.surface.with_alpha(1.0);
    // A strong tint decides which text can be read on it, whatever the scheme says.
    let dark = luminance(window) < 0.18;
    let surface = glaze_app::parts::paper(dark, window);
    let (white, ink) = (hex(0xffffff), hex(if dark { 0xffffff } else { 0x000000 }));
    let pick = |d: f32, l: f32| if dark { d } else { l };
    let wash = |a: f32| over(ink.with_alpha(a), surface);
    let mut p = palette(dark);
    p.chrome = glaze_app::parts::ground(dark, window);
    p.bg = surface;
    p.panel = over(white.with_alpha(pick(0.09, 0.80)), surface);
    p.well = over(hex(0x000000).with_alpha(pick(0.35, 0.06)), surface);
    // In a light theme the frame is the darkest plane: what stands on it must be darker still.
    let low = if dark { surface } else { p.chrome };
    p.fill = over(ink.with_alpha(pick(0.15, 0.06)), low);
    p.hover = over(ink.with_alpha(pick(0.20, 0.10)), low);
    p.line = wash(0.10);
    p.edge = wash(0.22);
    p.control = wash(0.55);
    p.solid = legible(theme.color.accent.with_alpha(1.0), ink, p.fill, 3.0);
    p.on_solid = if contrast(white, p.solid) >= 3.0 { white } else { hex(0x111113) };
    p.solid_hover = over(ink.with_alpha(0.12), p.solid);
    p.selected = over(p.solid.with_alpha(pick(0.24, 0.16)), low);
    p.ink1 = legible(wash(0.96), ink, p.selected, 7.0);
    p.ink2 = legible(wash(0.80), ink, p.selected, 4.5);
    // Of the planes it stands on, the one nearest the ink.
    let near = if !dark && luminance(p.chrome) < luminance(p.fill) { p.chrome } else { p.fill };
    p.ink3 = legible(wash(0.60), ink, near, 4.5);
    p.ink4 = legible(wash(0.44), ink, p.panel, 3.0);
    p
}

/// `color` moved toward `ink` until it reaches `floor` contrast on `on`, or `ink` itself.
fn legible(color: Rgba, ink: Rgba, on: Rgba, floor: f32) -> Rgba {
    let mut c = color;
    for _ in 0..24 {
        if contrast(c, on) >= floor { return c; }
        c = over(ink.with_alpha(0.12), c);
    }
    ink
}

#[cfg(test)]
mod tests {
    use super::*;
    use glaze_ui::{Scheme, Style, Theme};

    #[test]
    fn every_theme_and_tint_keeps_studio_readable() {
        for style in Style::ALL {
            for scheme in [Scheme::Dark, Scheme::Light] {
                for accent in [0x0a84ff, 0xffd60a, 0x1c1c1e, 0xffffff] {
                    for tint in [None, Some(0x000000), Some(0x7a1f3d), Some(0x808080), Some(0xffe066), Some(0xffffff)] {
                        let mut theme = Theme::new(style, scheme, hex(accent));
                        if let Some(tint) = tint { theme.color.surface = hex(tint); }
                        let p = themed(&theme);
                        let at = format!("{style:?} {scheme:?} accent {accent:x} tint {tint:x?}");
                        // A mid grey can't give 7:1 to anything; the strongest ink is the best it has.
                        for plane in [p.chrome, p.bg, p.panel] {
                            assert!(contrast(p.ink1, plane) >= 3.9, "{at}: ink1 {}", contrast(p.ink1, plane));
                            assert!(contrast(p.ink3, plane) >= 3.3, "{at}: ink3 {}", contrast(p.ink3, plane));
                        }
                        assert!(contrast(p.solid, p.fill) >= 2.9, "{at}: solid {}", contrast(p.solid, p.fill));
                        assert!(contrast(p.on_solid, p.solid) >= 3.0, "{at}: on solid");
                    }
                }
            }
        }
    }

    /// Studio under the person's theme, for review: set GLAZE_STUDIO_WINDOW_SHOTS to a folder.
    #[test]
    fn render_themes() {
        use crate::panel::{Command, Page};
        let Some(out) = std::env::var_os("GLAZE_STUDIO_WINDOW_SHOTS").map(std::path::PathBuf::from) else { return };
        let mut ui = glaze_ui::Ui::new().unwrap();
        for (name, style, scheme, accent, tint) in [
            ("rose-dark", Style::Liquid, Scheme::Dark, 0xff5c8a, Some(0x24141c)),
            ("blue-light", Style::Fluent, Scheme::Light, 0x0067c0, None),
            ("sand", Style::Solid, Scheme::Light, 0x9a5b13, Some(0xf3e3c3)),
            ("mono-dark", Style::Mono, Scheme::Dark, 0x0a84ff, None),
        ] {
            let mut theme = Theme::new(style, scheme, hex(accent));
            if let Some(tint) = tint { theme.color.surface = hex(tint); }
            for page in [Page::Dock, Page::General] {
                let mut app = crate::goldens::window_app(true, &ui, (1280, 800));
                app.theme.palette = themed(&theme);
                app.run(crate::actions::Action::Panel(Command::Open(page)));
                let image = crate::goldens::shot(&mut app, &mut ui);
                glaze_ui::golden::write(&image, &out.join(format!("theme-{name}-{page:?}.png"))).unwrap();
            }
        }
    }
}
