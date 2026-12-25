//! Audited T3 provider brand marks for SDK plugin views (`View::Icon` and `View::ListRow`).
//!
//! Only static, compile-time embedded artwork from `assets/providers/` (extracted from the
//! MIT-licensed T3 Code sources; see `assets/providers/CREDITS.md` and `THIRD-PARTY-NOTICES.md`)
//! is rendered here. External URLs and arbitrary plugin-supplied images are never loaded.
//! Vector marks rasterize through `resvg` and the embedded Antigravity PNG decodes through WIC
//! into a bounded, per-DPI/per-scheme premultiplied BGRA cache; unknown `provider-<slug>` names
//! fall back to a legible theme-aware circular monogram.
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use glaze_ui::kit::{Frame, Lead};
use glaze_ui::layout::Align;
use glaze_ui::{Image, Op, Rect, Scheme, TextStyle};

/// Hard upper bound on rasterized mark dimensions (device pixels per side).
const MAX_RASTER_PX: u32 = 128;
/// Hard upper bound on cached `(provider, scheme, px)` bitmaps.
const CACHE_CAP: usize = 64;

const CODEX_SVG: &[u8] = include_bytes!("../../../../../../assets/providers/codex.svg");
const CLAUDE_SVG: &[u8] = include_bytes!("../../../../../../assets/providers/claude.svg");
const ANTIGRAVITY_PNG: &[u8] = include_bytes!("../../../../../../assets/providers/antigravity.png");
const GROK_SVG: &[u8] = include_bytes!("../../../../../../assets/providers/grok.svg");
const OPENCODE_LIGHT_SVG: &[u8] =
    include_bytes!("../../../../../../assets/providers/opencode-light.svg");
const OPENCODE_DARK_SVG: &[u8] =
    include_bytes!("../../../../../../assets/providers/opencode-dark.svg");
const CURSOR_SVG: &[u8] = include_bytes!("../../../../../../assets/providers/cursor.svg");
const PI_SVG: &[u8] = include_bytes!("../../../../../../assets/providers/pi.svg");
const FX_SVG: &[u8] = include_bytes!("../../../../../../assets/providers/fx.svg");
const KIRO_SVG: &[u8] = include_bytes!("../../../../../../assets/providers/kiro.svg");
const MUSE_SVG: &[u8] = include_bytes!("../../../../../../assets/providers/muse.svg");

/// T3 providers with compile-time embedded marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Provider {
    Codex,
    Claude,
    Antigravity,
    Grok,
    OpenCode,
    Cursor,
    Pi,
    Fx,
    Kiro,
    Muse,
}

impl Provider {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 10] = [
        Self::Codex,
        Self::Claude,
        Self::Antigravity,
        Self::Grok,
        Self::OpenCode,
        Self::Cursor,
        Self::Pi,
        Self::Fx,
        Self::Kiro,
        Self::Muse,
    ];

    #[cfg(test)]
    pub(crate) const fn slug(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Antigravity => "antigravity",
            Self::Grok => "grok",
            Self::OpenCode => "opencode",
            Self::Cursor => "cursor",
            Self::Pi => "pi",
            Self::Fx => "fx",
            Self::Kiro => "kiro",
            Self::Muse => "muse",
        }
    }

    pub(crate) fn from_slug(slug: &str) -> Option<Self> {
        match slug {
            "codex" => Some(Self::Codex),
            "claude" => Some(Self::Claude),
            "antigravity" => Some(Self::Antigravity),
            "grok" => Some(Self::Grok),
            "opencode" => Some(Self::OpenCode),
            "cursor" => Some(Self::Cursor),
            "pi" => Some(Self::Pi),
            "fx" => Some(Self::Fx),
            "kiro" => Some(Self::Kiro),
            "muse" => Some(Self::Muse),
            _ => None,
        }
    }

    /// Whether the mark changes palette between light and dark schemes.
    pub(crate) const fn is_theme_adaptive(self) -> bool {
        matches!(
            self,
            Self::Codex | Self::Grok | Self::OpenCode | Self::Cursor | Self::Pi | Self::Fx
        )
    }
}

type CacheKey = (Provider, bool, u32);

#[derive(Default)]
struct Cache {
    entries: HashMap<CacheKey, (u64, Arc<Image>)>,
    clock: u64,
}

impl Cache {
    fn get_or_rasterize(&mut self, provider: Provider, dark: bool, px: u32) -> Option<Arc<Image>> {
        let px = px.clamp(1, MAX_RASTER_PX);
        let dark = provider.is_theme_adaptive() && dark;
        let key = (provider, dark, px);
        if let Some(entry) = self.entries.get_mut(&key) {
            self.clock = self.clock.wrapping_add(1);
            entry.0 = self.clock;
            return Some(entry.1.clone());
        }
        let image = Arc::new(rasterize(provider, dark, px)?);
        if self.entries.len() >= CACHE_CAP {
            self.evict_oldest_half();
        }
        self.clock = self.clock.wrapping_add(1);
        self.entries.insert(key, (self.clock, image.clone()));
        Some(image)
    }

    /// Evicts the least-recently-used half so mixed-DPI surfaces never thrash.
    fn evict_oldest_half(&mut self) {
        let mut stamps: Vec<u64> = self.entries.values().map(|(stamp, _)| *stamp).collect();
        if stamps.is_empty() {
            return;
        }
        let mid = stamps.len() / 2;
        stamps.select_nth_unstable(mid);
        let cutoff = stamps[mid];
        self.entries.retain(|_, (stamp, _)| *stamp > cutoff);
    }
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

/// Extracts `<slug>` from a `"provider-<slug>"` icon name; returns `None` for other icon names
/// or an empty slug.
pub fn provider_slug(name: &str) -> Option<&str> {
    name.strip_prefix("provider-").filter(|slug| !slug.is_empty())
}

/// First alphanumeric character of `slug`, uppercased for monogram fallbacks (`?` if none).
pub fn monogram_char(slug: &str) -> char {
    slug.chars()
        .find(|c| c.is_alphanumeric())
        .and_then(|c| c.to_uppercase().next())
        .unwrap_or('?')
}

/// Returns the kit [`Lead`] for a `provider-<slug>` list row at the frame's scheme and DPI:
/// a cached rasterized mark for known providers, or a kit monogram for unknown slugs.
pub fn row_lead(f: &Frame<'_>, slug: &str) -> Lead {
    // `Frame::row` draws `Lead::Image` at 24 design px square; rasterizing at that exact device
    // pixel size keeps every mark crisp without resampling across DPI scales.
    let px = f.px(24.0).round().clamp(1.0, MAX_RASTER_PX as f32) as u32;
    let dark = f.theme.scheme == Scheme::Dark;
    match Provider::from_slug(slug).and_then(|provider| rasterize_cached(provider, dark, px)) {
        Some(image) => Lead::Image(image),
        None => Lead::Monogram(monogram_char(slug)),
    }
}

/// The mark of `slug` as a picture `px` across, where there is one.
pub fn mark(slug: &str, dark: bool, px: u32) -> Option<Arc<Image>> {
    rasterize_cached(Provider::from_slug(slug)?, dark, px)
}

/// Draws a `provider-<slug>` mark centred in `rect` at `size_dip` design pixels, falling back to
/// a legible circular monogram badge for unsupported providers.
pub fn draw_icon(f: &mut Frame<'_>, rect: Rect, slug: &str, size_dip: f32) {
    let size_dip = size_dip.clamp(1.0, MAX_RASTER_PX as f32);
    let side = f.px(size_dip).max(1.0);
    let at = rect.place(side, side, Align::Center, Align::Center);
    let px = side.round().clamp(1.0, MAX_RASTER_PX as f32) as u32;
    let dark = f.theme.scheme == Scheme::Dark;
    if let Some(image) = Provider::from_slug(slug).and_then(|provider| rasterize_cached(provider, dark, px)) {
        f.push(Op::Image {
            rect: at,
            image,
            opacity: 1.0,
            source: None,
        });
        return;
    }
    draw_monogram(f, at, size_dip, monogram_char(slug));
}

fn draw_monogram(f: &mut Frame<'_>, badge: Rect, size_dip: f32, letter: char) {
    let d = badge.width().min(badge.height());
    f.fill(badge, d / 2.0, f.theme.color.fill);
    let mut buf = [0u8; 4];
    let glyph: &str = letter.encode_utf8(&mut buf);
    let style = TextStyle {
        family: f.theme.font.family.clone(),
        size: (d * 0.62).max(1.0),
        weight: 600,
        tracking: 0.0,
        optical: (size_dip * 0.62).max(6.0),
    };
    let (w, h) = f.text.measure(glyph, &style);
    let at = badge.place(w, h, Align::Center, Align::Center);
    f.push(Op::Text {
        rect: at,
        text: glyph.into(),
        style,
        color: f.theme.color.label,
    });
}

pub(crate) fn rasterize_cached(provider: Provider, dark: bool, px: u32) -> Option<Arc<Image>> {
    CACHE.with_borrow_mut(|cache| cache.get_or_rasterize(provider, dark, px))
}

/// Rasterizes `provider` into a `px × px` square premultiplied BGRA [`Image`], preserving aspect
/// ratio by centring non-square marks inside the square canvas.
fn rasterize(provider: Provider, dark: bool, px: u32) -> Option<Image> {
    match provider {
        Provider::Codex => rasterize_svg(
            CODEX_SVG,
            px,
            Some(if dark { [0xFF, 0xFF, 0xFF] } else { [0x00, 0x00, 0x00] }),
        ),
        Provider::Claude => rasterize_svg(CLAUDE_SVG, px, None),
        Provider::Antigravity => decode_png_square(ANTIGRAVITY_PNG, px),
        Provider::Grok => rasterize_svg(
            GROK_SVG,
            px,
            Some(if dark { [0xF5, 0xF5, 0xF5] } else { [0x0F, 0x0F, 0x0F] }),
        ),
        Provider::OpenCode => rasterize_svg(
            if dark { OPENCODE_DARK_SVG } else { OPENCODE_LIGHT_SVG },
            px,
            None,
        ),
        Provider::Cursor => rasterize_svg(
            CURSOR_SVG,
            px,
            Some(if dark { [0xED, 0xEC, 0xEC] } else { [0x26, 0x25, 0x1E] }),
        ),
        Provider::Pi => rasterize_svg(
            PI_SVG,
            px,
            Some(if dark { [0xF5, 0xF5, 0xF5] } else { [0x0F, 0x0F, 0x0F] }),
        ),
        Provider::Fx => rasterize_svg(
            FX_SVG,
            px,
            Some(if dark { [0xF5, 0xF5, 0xF5] } else { [0x0F, 0x0F, 0x0F] }),
        ),
        Provider::Kiro => rasterize_svg(KIRO_SVG, px, None),
        Provider::Muse => rasterize_svg(MUSE_SVG, px, None),
    }
}

/// Rasterizes static SVG bytes centred inside a `px × px` premultiplied BGRA image. When `tint`
/// is `Some([r, g, b])`, the rasterized alpha coverage is recoloured directly into that ink.
fn rasterize_svg(bytes: &[u8], px: u32, tint: Option<[u8; 3]>) -> Option<Image> {
    let tree = resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default()).ok()?;
    let size = tree.size();
    let (w, h) = (size.width(), size.height());
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let scale = px as f32 / w.max(h);
    let tx = (px as f32 - w * scale) * 0.5;
    let ty = (px as f32 - h * scale) * 0.5;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px, px)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty),
        &mut pixmap.as_mut(),
    );
    let mut pixels = pixmap.take();
    match tint {
        Some([r, g, b]) => {
            // tiny-skia writes premultiplied RGBA; convert alpha coverage directly to premultiplied BGRA.
            for p in pixels.as_chunks_mut::<4>().0 {
                let a = p[3] as u16;
                p[0] = ((b as u16 * a + 127) / 255) as u8;
                p[1] = ((g as u16 * a + 127) / 255) as u8;
                p[2] = ((r as u16 * a + 127) / 255) as u8;
            }
        }
        None => {
            // tiny-skia is premultiplied RGBA; the kit's images are premultiplied BGRA.
            for p in pixels.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
        }
    }
    Some(Image { width: px, height: px, pixels })
}

/// Decodes an audited embedded PNG via Windows Imaging Component (WIC) into a `px × px` square
/// premultiplied BGRA image. `resvg` is built with `default-features = false` (no raster PNG
/// feature), so the embedded Antigravity PNG decodes through WIC instead.
fn decode_png_square(bytes: &[u8], px: u32) -> Option<Image> {
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
        WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
        WICDecodeMetadataCacheOnLoad,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };
    let px = px.clamp(1, MAX_RASTER_PX);
    // Balance every successful initialization, including S_FALSE. WIC also works when
    // the caller already initialized an MTA and CoInitializeEx returns RPC_E_CHANGED_MODE.
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: only created on successful initialization on this thread.
            unsafe { windows::Win32::System::Com::CoUninitialize() }
        }
    }
    // SAFETY: WIC consumes the embedded image synchronously. COM objects drop before
    // the optional apartment guard, including on early return.
    unsafe {
        let _apartment = CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok().map(|_| Apartment);
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = wic
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let scaler = wic.CreateBitmapScaler().ok()?;
        scaler
            .Initialize(&frame, px, px, WICBitmapInterpolationModeFant)
            .ok()?;
        let converter = wic.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let mut pixels = vec![0u8; px as usize * px as usize * 4];
        converter.CopyPixels(std::ptr::null(), px * 4, &mut pixels).ok()?;
        Some(Image { width: px, height: px, pixels })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_ten_providers_rasterize_cleanly_across_themes_and_dpis() {
        for provider in Provider::ALL {
            for px in [16u32, 24, 36, 48] {
                let dark = rasterize_cached(provider, true, px)
                    .unwrap_or_else(|| panic!("dark raster failed: {provider:?} @ {px}"));
                let light = rasterize_cached(provider, false, px)
                    .unwrap_or_else(|| panic!("light raster failed: {provider:?} @ {px}"));
                assert_eq!((dark.width, dark.height), (px, px));
                assert_eq!((light.width, light.height), (px, px));
                assert!(
                    dark.pixels.chunks_exact(4).any(|p| p[3] > 200),
                    "{provider:?} dark @ {px} has no opaque pixels"
                );
                assert!(
                    light.pixels.chunks_exact(4).any(|p| p[3] > 200),
                    "{provider:?} light @ {px} has no opaque pixels"
                );
                // Every pixel must stay valid premultiplied BGRA (each channel <= alpha).
                for p in dark.pixels.chunks_exact(4).chain(light.pixels.chunks_exact(4)) {
                    assert!(p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3], "{provider:?} invalid pbgra {p:?}");
                }
                if provider.is_theme_adaptive() {
                    assert_ne!(
                        dark.pixels, light.pixels,
                        "{provider:?} should adapt between light and dark schemes"
                    );
                } else {
                    assert!(
                        Arc::ptr_eq(&dark, &light),
                        "fixed-color {provider:?} should share one cached bitmap across schemes"
                    );
                }
            }
        }
    }

    #[test]
    fn raster_cache_hits_and_stays_bounded() {
        let a = rasterize_cached(Provider::Claude, true, 24).unwrap();
        let b = rasterize_cached(Provider::Claude, true, 24).unwrap();
        assert!(Arc::ptr_eq(&a, &b));

        // Oversized requests clamp to MAX_RASTER_PX.
        let clamped = rasterize_cached(Provider::Codex, true, 512).unwrap();
        assert_eq!((clamped.width, clamped.height), (MAX_RASTER_PX, MAX_RASTER_PX));

        // Filling past CACHE_CAP evicts older entries and keeps the map bounded.
        for px in 10..=(10 + CACHE_CAP as u32 + 20) {
            let _ = rasterize_cached(Provider::Grok, true, px);
        }
        CACHE.with_borrow(|cache| {
            assert!(cache.entries.len() <= CACHE_CAP, "cache exceeded cap: {}", cache.entries.len());
        });
    }

    #[test]
    fn slug_parsing_and_monogram_fallback() {
        assert_eq!(provider_slug("provider-claude"), Some("claude"));
        assert_eq!(provider_slug("provider-gemini"), Some("gemini"));
        assert_eq!(provider_slug("provider-"), None);
        assert_eq!(provider_slug("terminal"), None);
        assert_eq!(provider_slug("dot"), None);
        assert_eq!(monogram_char("gemini"), 'G');
        assert_eq!(monogram_char("2fast"), '2');
        assert_eq!(monogram_char("---"), '?');
    }
}
