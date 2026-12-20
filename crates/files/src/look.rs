//! The same kit style, scheme, accent, family and type as the active shell panels.
use glaze_config::{Config, look};
use glaze_ui::{Rgba, Scheme, Style, Theme, theme::Knobs};

pub fn load(override_scheme: Option<Scheme>) -> Theme {
    let config = Config::load().unwrap_or_default();
    let bars = glaze_bars::config::path()
        .and_then(|path| glaze_bars::BarsConfig::load(&path))
        .unwrap_or_default();
    let system = glaze_bars::accent::read();
    let wallpaper = glaze_theme::locate(Some(&config.theme))
        .and_then(glaze_theme::LoadedTheme::load)
        .ok();
    let inherited = wallpaper
        .as_ref()
        .and_then(|loaded| loaded.theme.bars.as_ref())
        .and_then(|skin| skin.appearance.as_ref())
        .cloned()
        .unwrap_or_default();
    let merged = bars.appearance.over(&inherited);
    let appearance = Some(&merged);
    let palette = glaze_tweaks::palette::read()
        .filter(|snapshot| {
            wallpaper
                .as_ref()
                .is_some_and(|loaded| snapshot.is_for(&loaded.dir))
        })
        .map(|snapshot| snapshot.palette);
    let bar = &bars.top.look;
    let family = config.look.menus.as_ref();
    let style = family
        .and_then(|f| f.style)
        .or(config.look.style)
        .map(|style| match style {
            look::Style::Liquid => Style::Liquid,
            look::Style::Oneui => Style::OneUi,
            look::Style::Solid => Style::Solid,
            look::Style::Fluent => Style::Fluent,
            look::Style::Mono => Style::Mono,
        })
        .unwrap_or_else(|| match bar.native_style() {
            glaze_bars::style::NativeStyle::Liquid => Style::Liquid,
            glaze_bars::style::NativeStyle::OneUi => Style::OneUi,
            glaze_bars::style::NativeStyle::Solid => Style::Solid,
            glaze_bars::style::NativeStyle::Fluent => Style::Fluent,
            glaze_bars::style::NativeStyle::Mono => Style::Mono,
        });
    let scheme = override_scheme.unwrap_or_else(|| match config.look.appearance {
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
                if merged.text == Some(glaze_theme::TextTone::Dark) {
                    Scheme::Light
                } else {
                    Scheme::Dark
                }
            }
        },
    });
    let accent = match config.look.accent.or(merged.accent) {
        Some(glaze_config::Paint::Color(glaze_config::Color(rgb))) => Rgba::rgb8(rgb, 1.0),
        Some(glaze_config::Paint::Auto) if palette.is_some() => {
            Rgba::rgb8(palette.unwrap().accent.0, 1.0)
        }
        _ => parse_color(&system.accent[0]).unwrap_or(glaze_ui::theme::SYSTEM_BLUE),
    };
    let mut theme = Theme::new(style, scheme, accent);
    let material = family.map_or(config.look.material, |f| {
        f.material.over(&config.look.material)
    });
    if bar.glass.style == Some(glaze_bars::style::GlassKind::None)
        || merged.surface == Some(glaze_theme::Surface::Solid)
    {
        theme.glass = None;
    }
    if let Some(radius) = config.look.shape.corners.or(bar.radius).or(merged.radius) {
        theme.radius.surface = radius;
    }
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
    let size = config.look.text.size.unwrap_or(1.0)
        * bar.font.size.map_or(1.0, |size| {
            size / theme.font.font(glaze_ui::TextRole::Body).size
        });
    for role in &mut theme.font.roles {
        role.size *= size;
        role.line *= size;
        if let Some(weight) = bar.font.weight {
            role.weight = weight;
        }
    }
    match config.look.text.icons {
        Some(look::Icons::Lucide) => theme.icons = glaze_ui::icons::IconSet::Vector,
        Some(look::Icons::Fluent) => {
            theme.icons = glaze_ui::icons::IconSet::Font(glaze_ui::icons::SYSTEM_FAMILY.into())
        }
        None => {}
    }
    // Wallpaper tint is the inherited surface when the user has not set a material tint.
    if let Some(tint) = material.tint.or_else(|| {
        appearance
            .and_then(|a| a.tint)
            .map(glaze_config::Paint::Color)
    }) && let glaze_config::Paint::Color(glaze_config::Color(rgb)) = tint
    {
        theme.color.surface = Rgba::rgb8(rgb, 1.0);
    }
    if material.tint == Some(glaze_config::Paint::Auto)
        && let Some(palette) = palette
    {
        let tint = Rgba::rgb8(palette.dominant.0, 1.0);
        let base = theme.color.surface;
        // Carry the wallpaper hue while keeping the chosen scheme's readable luminance.
        theme.color.surface = Rgba::new(
            base.r * 0.8 + tint.r * 0.2,
            base.g * 0.8 + tint.g * 0.2,
            base.b * 0.8 + tint.b * 0.2,
            1.0,
        );
    }
    // The fallback frame must be opaque even when a panel preset has a translucent fill.
    theme.color.surface = theme.color.surface.with_alpha(1.0);
    // Windows supplies the frost. Only its on/off switch and the tint are
    // supported on app windows, which have no wallpaper capture or lens.
    if theme.glass.is_some() {
        let base = glaze_ui::GlassMaterial {
            clarity: 0.14,
            blur: 12.0,
            refraction: 0.0,
            highlight: 0.0,
            tint: theme.color.surface.with_alpha(0.86),
        };
        let mut glass = base.tuned(
            style,
            &Knobs {
                clarity: material.clarity,
                blur: material.blur,
                ..Default::default()
            },
        );
        if let Some(glaze_config::Paint::Color(glaze_config::Color(rgb))) = material.tint {
            glass.tint = Rgba::rgb8(rgb, glass.tint.a);
        }
        theme.glass = Some(glass);
    }
    theme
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
