//! Resolves the active Glaze kit theme (style, scheme, accent, glass material, corner radii,
//! typography, icons) matching `glaze-shell`'s flyouts (`crates/shell/src/flyouts/look.rs`) so
//! Transparency Board's chrome looks identical to Control Center, Launcher, and Edit mode.

use glaze_bars::config::{BarsConfig, Preset};
use glaze_config::{Config, look};
use glaze_theme::{LoadedTheme, TextTone};
use glaze_ui::theme::Knobs;
use glaze_ui::{GlassMaterial, Rgba, Scheme, Style, Theme};

/// Loads the active Glaze kit theme for Transparency Board chrome.
pub fn load() -> Theme {
    let config = Config::load().unwrap_or_default();
    let bars = glaze_bars::config::path()
        .and_then(|path| BarsConfig::load(&path))
        .unwrap_or_default();
    let system = glaze_bars::accent::read();
    let loaded = glaze_theme::locate(Some(&config.theme))
        .and_then(LoadedTheme::load)
        .ok();
    let inherited = loaded
        .as_ref()
        .and_then(|t| t.theme.bars.as_ref())
        .and_then(|skin| skin.appearance.as_ref())
        .cloned()
        .unwrap_or_default();
    let merged = bars.appearance.over(&inherited);
    let palette = glaze_tweaks::palette::read()
        .filter(|snapshot| loaded.as_ref().is_some_and(|t| snapshot.is_for(&t.dir)))
        .map(|snapshot| snapshot.palette);

    let bar = &bars.top.look;
    let family = config.look.menus.as_ref();

    let style = family
        .and_then(|f| f.style)
        .or(config.look.style)
        .map(map_style)
        .unwrap_or_else(|| match bar.native_style() {
            glaze_bars::style::NativeStyle::Liquid => Style::Liquid,
            glaze_bars::style::NativeStyle::OneUi => Style::OneUi,
            glaze_bars::style::NativeStyle::Solid => Style::Solid,
            glaze_bars::style::NativeStyle::Fluent => Style::Fluent,
            glaze_bars::style::NativeStyle::Mono => Style::Mono,
        });

    let scheme = match config.look.appearance {
        Some(look::Scheme::Dark) => Scheme::Dark,
        Some(look::Scheme::Light) => Scheme::Light,
        Some(look::Scheme::Auto) => {
            if system.scheme == glaze_bars::accent::Scheme::Light {
                Scheme::Light
            } else {
                Scheme::Dark
            }
        }
        None => match bar.scheme {
            Some(glaze_bars::style::Scheme::Light) => Scheme::Light,
            Some(glaze_bars::style::Scheme::Dark) => Scheme::Dark,
            Some(glaze_bars::style::Scheme::Auto) => {
                if system.scheme == glaze_bars::accent::Scheme::Light {
                    Scheme::Light
                } else {
                    Scheme::Dark
                }
            }
            None => {
                if merged.text == Some(TextTone::Dark) {
                    Scheme::Light
                } else {
                    Scheme::Dark
                }
            }
        },
    };

    let monochrome = style == Style::Mono
        || (bars.preset == Preset::Monochrome
            && config.look.accent.is_none()
            && merged.accent.is_none());

    let accent = if monochrome {
        match scheme {
            Scheme::Dark => Rgba::rgb8([242, 242, 244], 1.0),
            Scheme::Light => Rgba::rgb8([23, 23, 26], 1.0),
        }
    } else {
        match config.look.accent.or(merged.accent) {
            Some(glaze_config::Paint::Color(glaze_config::Color(rgb))) => Rgba::rgb8(rgb, 1.0),
            Some(glaze_config::Paint::Auto) if palette.is_some() => {
                Rgba::rgb8(palette.unwrap().accent.0, 1.0)
            }
            _ => parse_color(&system.accent[0]).unwrap_or(glaze_ui::theme::SYSTEM_BLUE),
        }
    };

    let mut theme = Theme::new(style, scheme, accent);
    if monochrome {
        theme.color.accent = accent;
        theme.color.on_accent = match scheme {
            Scheme::Dark => Rgba::rgb8([17, 17, 19], 1.0),
            Scheme::Light => Rgba::rgb8([246, 246, 248], 1.0),
        };
        theme.color.accent_wash = accent.with_alpha(0.16);
    }

    // Preserve the style's native panel radius (e.g. One UI / Liquid concentric corners matching
    // `edit-pill.png` and `flyouts/look.rs`), overriding only when the user sets explicit corners.
    if let Some(corners) = config.look.shape.corners {
        theme = theme.with_surface_radius(corners);
        theme.radius.small = corners.min(theme.radius.small);
        theme.radius.control = Some(corners.min(theme.radius.control.unwrap_or(corners)));
    }
    if let Some(edge) = config.look.shape.edge {
        theme.border = edge.then_some(theme.color.separator);
    }

    // Typography and icon set follow the desktop's configured look.
    if let Some(font) = config
        .look
        .text
        .font
        .as_ref()
        .or(bar.font.family.as_ref())
        .or(merged.font.as_ref())
    {
        theme.font.family = font.as_str().into();
    }
    if let Some(size) = config.look.text.size {
        for role in &mut theme.font.roles {
            role.size *= size;
            role.line *= size;
        }
    }
    match config.look.text.icons {
        Some(look::Icons::Lucide) => theme.icons = glaze_ui::icons::IconSet::Vector,
        Some(look::Icons::Fluent) => {
            theme.icons = glaze_ui::icons::IconSet::Font(glaze_ui::icons::SYSTEM_FAMILY.into())
        }
        None => {}
    }

    // Material & glass: match `glaze_ui::theme::material` and `flyouts/look.rs` so DWM frost
    // looks identical to Glaze's native flyouts (Control Center, Launcher, Notifications).
    let material_cfg = family.map_or(config.look.material, |f| {
        f.material.over(&config.look.material)
    });
    let performance = bars.performance.active(glaze_desktop::on_battery());
    let glass_allowed = !performance
        && bar.glass.style != Some(glaze_bars::style::GlassKind::None)
        && merged.surface != Some(glaze_theme::Surface::Solid);

    let default_tint = match scheme {
        Scheme::Dark => Rgba::rgb8([23, 24, 28], 1.0),
        Scheme::Light => Rgba::rgb8([243, 243, 247], 1.0),
    };
    let tint_rgb = match material_cfg.tint {
        Some(glaze_config::Paint::Color(glaze_config::Color(rgb))) => Rgba::rgb8(rgb, 1.0),
        Some(glaze_config::Paint::Auto) if palette.is_some() => {
            Rgba::rgb8(palette.unwrap().dominant.0, 1.0)
        }
        _ => merged
            .tint
            .map_or(default_tint, |c| Rgba::rgb8(c.0, 1.0)),
    };
    let base_tint = tint_rgb.with_alpha(merged.opacity.unwrap_or(0.22));

    theme.glass = if glass_allowed {
        glaze_ui::theme::material(style, base_tint).map(|base| {
            let knobs = Knobs {
                clarity: material_cfg
                    .clarity
                    .or_else(|| bar.flyouts.tint.map(|t| 1.0 - t.clamp(0.0, 1.0)))
                    .or(bar.glass.clarity),
                blur: material_cfg.blur.or(bar.glass.blur).or(merged.blur),
                refraction: material_cfg.refraction.or(bar.glass.refraction),
                highlight: material_cfg.highlight.or(bar.glass.highlight),
            };
            let mut glass = base.tuned(style, &knobs);
            if let Some(clarity) = knobs.clarity {
                glass.tint.a = 1.0 - clarity.clamp(0.0, 1.0);
            } else if let Some(t) = bar.flyouts.tint.or(bar.glass.tint) {
                glass.tint.a = t.clamp(0.0, 1.0);
            }
            if bar.glass.style == Some(glaze_bars::style::GlassKind::Frosted) {
                glass.refraction = 0.0;
                glass.highlight = 0.0;
            }
            if bar.flyouts.blur == Some(false) {
                GlassMaterial { blur: 0.0, ..glass }
            } else {
                glass
            }
        })
    } else {
        None
    };

    if theme.glass.is_some() && config.look.shape.edge.is_none() {
        // Glass surfaces never draw a custom outline stroke (Glaze's "No outlines" rule).
        theme.border = None;
    }

    theme
}

fn map_style(style: look::Style) -> Style {
    match style {
        look::Style::Liquid => Style::Liquid,
        look::Style::Oneui => Style::OneUi,
        look::Style::Solid => Style::Solid,
        look::Style::Fluent => Style::Fluent,
        look::Style::Mono => Style::Mono,
    }
}

fn parse_color(value: &str) -> Option<Rgba> {
    let value = value.strip_prefix('#')?;
    if value.len() != 6 {
        return None;
    }
    let value = u32::from_str_radix(value, 16).ok()?;
    Some(Rgba::rgb8(
        [(value >> 16) as u8, (value >> 8) as u8, value as u8],
        1.0,
    ))
}
