//! One monochrome One UI palette for the standalone window and docked panel.

use glaze_ui::Rgba;
use glaze_ui::controls::Palette;

/// Studio's radius scale, independent of the desktop style being edited. Buttons, segments,
/// fields and dropdowns are pills (the kit's `radius.control` is left unset); `CONTROL` is for
/// washes inside rows and small boxes.
pub mod radius {
    pub const XS: f32 = 4.0;
    pub const SMALL: f32 = 6.0;
    pub const CONTROL: f32 = 10.0;
    pub const MEDIUM: f32 = 12.0;
    pub const CARD: f32 = 24.0;
}

pub fn hex(v: u32) -> Rgba {
    Rgba::rgb8([(v >> 16) as u8, (v >> 8) as u8, v as u8], 1.0)
}

pub fn palette(dark: bool) -> Palette {
    let mut p = if dark {
        Palette::dark()
    } else {
        Palette::light()
    };
    let choose = |d, l| hex(if dark { d } else { l });
    // Dark: a near-black window, cards at #171717, and each grey step clearly apart.
    p.chrome = choose(0x000000, 0xf2f2f2);
    p.bg = choose(0x080808, 0xe9e9e9);
    p.panel = choose(0x171717, 0xffffff);
    p.fill = choose(0x2a2a2a, 0xe3e3e3);
    p.well = p.fill;
    p.hover = choose(0x222222, 0xeeeeee);
    p.selected = choose(0x333333, 0xd4d4d4);
    p.line = choose(0x262626, 0xe6e6e6);
    p.edge = choose(0x777777, 0x8a8a8a);
    p.ink1 = choose(0xf5f5f5, 0x0a0a0a);
    p.ink2 = choose(0xc8c8c8, 0x333333);
    p.ink3 = choose(0xababab, 0x555555);
    p.ink4 = p.ink3;
    p.solid = p.ink1;
    p.on_solid = p.chrome;
    p.solid_hover = p.ink2;
    p
}
