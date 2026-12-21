//! Desktop palette and radius scale for the standalone Studio workbench and docked panel.

use glaze_ui::Rgba;
use glaze_ui::controls::Palette;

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
    // Three distinct planes: chrome (sidebar/frame), bg (canvas/inspector), panel (grouped cards).
    p.chrome = choose(0x0c0d10, 0xeceef2);
    p.bg = choose(0x111318, 0xf4f6f9);
    p.panel = choose(0x181a20, 0xffffff);
    p.fill = choose(0x22252e, 0xe7eaf0);
    p.well = choose(0x15171d, 0xeef0f4);
    p.hover = choose(0x2a2e39, 0xdfe3eb);
    p.selected = choose(0x313746, 0xd5dce8);
    p.line = choose(0x252934, 0xdde1ea);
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
