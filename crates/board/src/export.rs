//! Screen + board PNG export and clipboard copy for Transparency Board.
//!
//! Captures the active monitor via CPU-only GDI (`BitBlt` with `SRCCOPY | CAPTUREBLT` after
//! hiding Transparency Board's own windows and flushing DWM), composites the clean rendered
//! board layer (free of toolbar, selection handles, or eraser cursor) over the captured screen
//! pixels, and writes a lossless PNG via Windows' native `IFileSaveDialog` (or copies `CF_DIB`
//! to the clipboard).

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::ptr;

use anyhow::{Context, Result, bail};
use glaze_desktop::Monitor;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP, HDC, HGDIOBJ, ROP_CODE, ReleaseDC,
    SRCCOPY, SelectObject,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOLDERID_Pictures, FOLDERID_Screenshots, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT,
    FileSaveDialog, IFileSaveDialog, IShellItem, KF_FLAG_DEFAULT, SHCreateItemFromParsingName,
    SHGetKnownFolderPath, SIGDN_FILESYSPATH,
};
use windows::core::{HSTRING, PCWSTR};

/// `CF_DIB` standard clipboard format constant.
const CF_DIB: u32 = 8;

/// Final opaque 8-bit RGB image combining the captured screen and the rendered board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbImage {
    pub width: u32,
    pub height: u32,
    /// Tightly packed row-major `[r, g, b]` pixels (length = `width * height * 3`).
    pub rgb: Vec<u8>,
}

/// Waits two DWM composition frames so hidden overlay/glass windows are completely gone from the
/// compositor front buffer before capturing the screen.
pub fn flush_dwm() {
    // SAFETY: DwmFlush is a thread-safe synchronization call with no pointer arguments.
    unsafe {
        let _ = DwmFlush();
        let _ = DwmFlush();
    }
}

/// Captures the active monitor's desktop pixels as top-down 32-bit BGRA (`width * height * 4`).
///
/// Uses `SRCCOPY | CAPTUREBLT` so desktop wallpaper, windowed apps, borderless fullscreen apps,
/// and layered shell surfaces (such as Glaze bars and widgets) are all captured accurately.
pub fn capture_monitor_bgra(monitor: &Monitor) -> Result<(u32, u32, Vec<u8>)> {
    let w = monitor.rect.width.max(1);
    let h = monitor.rect.height.max(1);

    struct ScreenDc(HDC);
    impl Drop for ScreenDc {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: releases the desktop DC acquired via GetDC(None).
                unsafe {
                    let _ = ReleaseDC(None, self.0);
                }
            }
        }
    }

    struct MemDc(HDC);
    impl Drop for MemDc {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: deletes the memory DC created by CreateCompatibleDC.
                unsafe {
                    let _ = DeleteDC(self.0);
                }
            }
        }
    }

    struct DibHandle(HBITMAP);
    impl Drop for DibHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: deletes the DIB section HBITMAP created by CreateDIBSection.
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(self.0.0));
                }
            }
        }
    }

    // SAFETY: acquires desktop DC, creates a top-down 32-bit BGRA DIB section of exact monitor
    // dimensions, blits from virtual screen coordinates `(x, y)`, copies bytes out, and releases
    // every GDI handle deterministically via drop guards.
    unsafe {
        let screen_dc = ScreenDc(GetDC(None));
        if screen_dc.0.is_invalid() {
            bail!("GetDC(None) failed");
        }
        let mem_dc = MemDc(CreateCompatibleDC(Some(screen_dc.0)));
        if mem_dc.0.is_invalid() {
            bail!("CreateCompatibleDC failed");
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                // Negative height selects a top-down DIB matching stillkit's row order.
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut core::ffi::c_void = ptr::null_mut();
        let dib = DibHandle(
            CreateDIBSection(
                Some(mem_dc.0),
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                None,
                0,
            )
            .context("CreateDIBSection")?,
        );
        if bits.is_null() {
            bail!("CreateDIBSection returned a null pixel pointer");
        }

        let prev = SelectObject(mem_dc.0, HGDIOBJ(dib.0.0));
        let blit_res = BitBlt(
            mem_dc.0,
            0,
            0,
            w,
            h,
            Some(screen_dc.0),
            monitor.rect.x,
            monitor.rect.y,
            ROP_CODE(SRCCOPY.0 | CAPTUREBLT.0),
        );
        let _ = SelectObject(mem_dc.0, prev);
        blit_res.context("BitBlt screen capture")?;

        let byte_len = (w as usize) * (h as usize) * 4;
        let slice = std::slice::from_raw_parts(bits.cast::<u8>(), byte_len);
        Ok((w as u32, h as u32, slice.to_vec()))
    }
}

/// Alpha-composites premultiplied BGRA `board_bgra` (from `glaze_ui::render`) over opaque BGRA
/// `screen_bgra` (from GDI capture), producing tightly packed 8-bit RGB output.
///
/// GDI `BitBlt` may leave the alpha byte of `screen_bgra` as `0`, so the screen layer is always
/// treated as fully opaque (`alpha = 255`).
pub fn composite_premul_bgra_over_screen(
    width: u32,
    height: u32,
    screen_bgra: &[u8],
    board_bgra: &[u8],
) -> Result<RgbImage> {
    let px_count = (width as usize)
        .checked_mul(height as usize)
        .context("image dimensions overflow")?;
    let expected_bgra = px_count.checked_mul(4).context("buffer size overflow")?;
    if screen_bgra.len() != expected_bgra || board_bgra.len() != expected_bgra {
        bail!(
            "buffer length mismatch: expected {expected_bgra}, got screen={} board={}",
            screen_bgra.len(),
            board_bgra.len()
        );
    }

    let mut rgb = vec![0u8; px_count * 3];
    for ((sc, bd), out) in screen_bgra
        .as_chunks::<4>()
        .0
        .iter()
        .zip(board_bgra.as_chunks::<4>().0.iter())
        .zip(rgb.as_chunks_mut::<3>().0.iter_mut())
    {
        let ba = bd[3];
        if ba == 0 {
            *out = [sc[2], sc[1], sc[0]];
        } else if ba == 255 {
            *out = [bd[2], bd[1], bd[0]];
        } else {
            let inv = 255 - u32::from(ba);
            *out = [
                (u32::from(bd[2]) + (u32::from(sc[2]) * inv + 127) / 255).min(255) as u8,
                (u32::from(bd[1]) + (u32::from(sc[1]) * inv + 127) / 255).min(255) as u8,
                (u32::from(bd[0]) + (u32::from(sc[0]) * inv + 127) / 255).min(255) as u8,
            ];
        }
    }

    Ok(RgbImage { width, height, rgb })
}

/// Encodes `image` as a lossless RGB PNG at `path`.
pub fn write_png(image: &RgbImage, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let file = File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), image.width, image.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().context("writing PNG header")?;
    writer
        .write_image_data(&image.rgb)
        .context("writing PNG image data")?;
    writer.finish().context("finishing PNG stream")?;
    Ok(())
}

/// Copies `image` to the Windows clipboard as a standard 24-bit bottom-up `CF_DIB`.
pub fn copy_to_clipboard(image: &RgbImage) -> Result<()> {
    let w = image.width as usize;
    let h = image.height as usize;
    let stride = (w * 3).div_ceil(4) * 4;
    let img_bytes = stride * h;
    let header_size = size_of::<BITMAPINFOHEADER>();
    let total = header_size + img_bytes;

    let header = BITMAPINFOHEADER {
        biSize: header_size as u32,
        biWidth: image.width as i32,
        // Positive height = standard bottom-up DIB for maximum Windows app compatibility.
        biHeight: image.height as i32,
        biPlanes: 1,
        biBitCount: 24,
        biCompression: BI_RGB.0,
        biSizeImage: img_bytes as u32,
        ..Default::default()
    };

    // SAFETY: allocates a movable global block, writes the DIB header + bottom-up BGR rows,
    // transfers ownership to the clipboard on SetClipboardData success, or frees on failure.
    unsafe {
        let mem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, total).context("GlobalAlloc")?;
        let ptr = GlobalLock(mem);
        if ptr.is_null() {
            let _ = GlobalFree(Some(mem));
            bail!("GlobalLock returned null");
        }

        ptr::copy_nonoverlapping(
            (&header as *const BITMAPINFOHEADER).cast::<u8>(),
            ptr.cast::<u8>(),
            header_size,
        );
        let dst_pixels = std::slice::from_raw_parts_mut(ptr.cast::<u8>().add(header_size), img_bytes);
        dst_pixels.fill(0);
        for y in 0..h {
            let src_row = &image.rgb[(h - 1 - y) * w * 3..(h - y) * w * 3];
            let dst_row = &mut dst_pixels[y * stride..y * stride + w * 3];
            for (src_px, dst_px) in src_row
                .as_chunks::<3>()
                .0
                .iter()
                .zip(dst_row.as_chunks_mut::<3>().0.iter_mut())
            {
                *dst_px = [src_px[2], src_px[1], src_px[0]];
            }
        }
        let _ = GlobalUnlock(mem);

        if OpenClipboard(None).is_err() {
            let _ = GlobalFree(Some(mem));
            bail!("OpenClipboard failed");
        }
        let _ = EmptyClipboard();
        let set_res = SetClipboardData(CF_DIB, Some(HANDLE(mem.0)));
        let _ = CloseClipboard();
        if set_res.is_err() {
            let _ = GlobalFree(Some(mem));
            bail!("SetClipboardData(CF_DIB) failed");
        }
    }
    Ok(())
}

/// Opens Windows' native Save As dialog configured for PNG export (matching `glaze-studio`).
/// Returns `None` if the user cancels.
pub fn pick_save_png_path(board_name: &str) -> Option<PathBuf> {
    let default_name = default_filename(board_name);
    let default_dir = default_export_dir();

    // SAFETY: COM STA is initialized by stillkit's `Ui::new()` on this thread; creates, shows
    // modally, and releases `IFileSaveDialog`, keeping filter strings alive through `Show`.
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let options = dialog.GetOptions().ok()? | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT;
        dialog.SetOptions(options).ok()?;
        let _ = dialog.SetTitle(&HSTRING::from("Export Transparency Board"));
        let _ = dialog.SetFileName(&HSTRING::from(&default_name));
        let _ = dialog.SetDefaultExtension(&HSTRING::from("png"));

        if let Some(dir) = default_dir
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(dir.as_os_str()), None)
        {
            let _ = dialog.SetDefaultFolder(&item);
        }

        let name = HSTRING::from("PNG image");
        let spec = HSTRING::from("*.png");
        let filters = [COMDLG_FILTERSPEC {
            pszName: PCWSTR(name.as_ptr()),
            pszSpec: PCWSTR(spec.as_ptr()),
        }];
        let _ = dialog.SetFileTypes(&filters);

        dialog.Show(None).ok()?;
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let chosen = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        chosen.map(|s| ensure_png_extension(PathBuf::from(s)))
    }
}

fn ensure_png_extension(mut path: PathBuf) -> PathBuf {
    let has_png = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("png"));
    if !has_png && path.extension().is_none() {
        path.set_extension("png");
    }
    path
}

fn default_export_dir() -> Option<PathBuf> {
    for folder in [&FOLDERID_Screenshots, &FOLDERID_Pictures] {
        if let Some(path) = known_folder_path(folder)
            && path.is_dir()
        {
            return Some(path);
        }
    }
    None
}

fn known_folder_path(id: &windows::core::GUID) -> Option<PathBuf> {
    // SAFETY: SHGetKnownFolderPath allocates a COM task string freed via CoTaskMemFree.
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let text = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        text.map(PathBuf::from)
    }
}

/// Builds a clean, Windows-safe default PNG filename stamped with the current local time.
pub fn default_filename(board_name: &str) -> String {
    // SAFETY: GetLocalTime writes into a stack-allocated SYSTEMTIME struct.
    let st = unsafe { GetLocalTime() };
    format_filename(
        board_name,
        st.wYear,
        st.wMonth,
        st.wDay,
        st.wHour,
        st.wMinute,
        st.wSecond,
    )
}

fn format_filename(
    board_name: &str,
    year: u16,
    month: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
) -> String {
    let clean: String = board_name
        .chars()
        .map(|ch| match ch {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let trimmed = clean.trim().trim_matches('.');
    let stem = if trimmed.is_empty() { "Board" } else { trimmed };
    format!("{stem} - {year:04}-{month:02}-{day:02} {hour:02}-{minute:02}-{second:02}.png")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Board, Item, ItemKind, PALETTE};
    use crate::render::{CanvasOverlay, CanvasParams, RenderCache, build_canvas};

    #[test]
    fn composites_premultiplied_board_over_screen_with_zero_screen_alpha() {
        // 3x1 pixels: screen has alpha=0 (typical GDI BitBlt quirk) and must stay opaque.
        let screen = vec![
            10, 20, 30, 0, // px 0: RGB(30, 20, 10)
            100, 100, 100, 0, // px 1: RGB(100, 100, 100)
            200, 100, 50, 0, // px 2: RGB(50, 100, 200)
        ];
        // Board (premultiplied BGRA):
        // px 0: fully transparent -> keeps screen RGB(30, 20, 10)
        // px 1: opaque red [0, 0, 255, 255] -> becomes RGB(255, 0, 0)
        // px 2: ~50% alpha yellow premul [0, 128, 128, 128] -> blends over RGB(50, 100, 200)
        let board = vec![
            0, 0, 0, 0, //
            0, 0, 255, 255, //
            0, 128, 128, 128,
        ];
        let out = composite_premul_bgra_over_screen(3, 1, &screen, &board).unwrap();
        assert_eq!(&out.rgb[0..3], &[30, 20, 10]);
        assert_eq!(&out.rgb[3..6], &[255, 0, 0]);
        // inv = 127: r = 128 + (50*127+127)/255 = 153, g = 128 + (100*127+127)/255 = 178, b = (200*127+127)/255 = 100
        assert_eq!(&out.rgb[6..9], &[153, 178, 100]);
    }

    #[test]
    fn exports_composited_screen_and_board_to_valid_png() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let theme = glaze_ui::Theme::new(
            glaze_ui::Style::OneUi,
            glaze_ui::Scheme::Dark,
            glaze_ui::theme::SYSTEM_BLUE,
        );
        let (w, h) = (320u32, 200u32);

        // Synthetic desktop screen (teal gradient BGRA with GDI alpha=0).
        let mut screen_bgra = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                screen_bgra[off] = 64; // B
                screen_bgra[off + 1] = 48; // G
                screen_bgra[off + 2] = 28; // R
                screen_bgra[off + 3] = 0; // GDI often leaves alpha 0
            }
        }

        // Draw a red box on the board over the screen.
        let mut board = Board::new(1, "Board 1");
        board.items.push(Item {
            id: 1,
            color: PALETTE[0].rgb, // red [255, 69, 58]
            width: 6.0,
            filled: true,
            kind: ItemKind::Rect {
                from: [80.0, 50.0],
                to: [240.0, 150.0],
            },
        });
        let mut cache = RenderCache::default();
        let list = build_canvas(
            &mut cache,
            &mut ui.text,
            CanvasParams {
                theme: &theme,
                board: &board,
                size: (w, h),
                scale: 1.0,
                pinned: true, // transparent backdrop omits Rgba::HIT veil
                selected: None,
                active_handle: None,
                overlay: CanvasOverlay::None,
            },
        );
        let rendered = glaze_ui::render(&mut ui, &list, w, h).unwrap();
        let composite =
            composite_premul_bgra_over_screen(w, h, &screen_bgra, &rendered.pixels).unwrap();

        let dir = std::env::temp_dir().join(format!("glaze-board-export-{}", std::process::id()));
        let png_path = dir.join("composite.png");
        write_png(&composite, &png_path).unwrap();

        // Decode back and verify both screen pixels (outside box) and board pixels (border/fill).
        let decoder = png::Decoder::new(std::io::BufReader::new(File::open(&png_path).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        let mut decoded = vec![0u8; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut decoded).unwrap();
        assert_eq!((info.width, info.height), (w, h));
        assert_eq!(info.color_type, png::ColorType::Rgb);

        // Corner (10, 10) must be untouched screen RGB(28, 48, 64).
        let corner = ((10 * w + 10) * 3) as usize;
        assert_eq!(&decoded[corner..corner + 3], &[28, 48, 64]);

        // Center (160, 100) inside filled red box must be blended warmer (higher R than screen).
        let center = ((100 * w + 160) * 3) as usize;
        assert!(decoded[center] > 55, "expected blended red fill, got {:?}", &decoded[center..center + 3]);

        // Stroke pixel on top edge (160, 50) must be bright red.
        let edge = ((50 * w + 160) * 3) as usize;
        assert!(decoded[edge] > 220, "expected red stroke, got {:?}", &decoded[edge..edge + 3]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitizes_filename_and_preserves_png_extension() {
        assert_eq!(
            format_filename("Arch: Core/API?", 2026, 12, 22, 4, 5, 9),
            "Arch- Core-API- - 2026-12-22 04-05-09.png"
        );
        assert_eq!(
            format_filename("   ...  ", 2026, 12, 22, 4, 5, 9),
            "Board - 2026-12-22 04-05-09.png"
        );
        assert_eq!(
            ensure_png_extension(PathBuf::from("C:\\tmp\\diagram")),
            PathBuf::from("C:\\tmp\\diagram.png")
        );
        assert_eq!(
            ensure_png_extension(PathBuf::from("C:\\tmp\\diagram.PNG")),
            PathBuf::from("C:\\tmp\\diagram.PNG")
        );
    }

    #[test]
    #[ignore = "live desktop capture check; opt-in via -- --ignored"]
    fn live_monitor_capture_composites_board_to_valid_png() {
        glaze_desktop::enable_dpi_awareness();
        let monitors = glaze_desktop::monitor_infos();
        let mon = monitors
            .iter()
            .find(|m| m.primary)
            .or_else(|| monitors.first())
            .expect("at least one monitor");
        let (w, h, screen_bgra) = capture_monitor_bgra(mon).expect("capture_monitor_bgra");
        assert_eq!(w, mon.rect.width as u32);
        assert_eq!(h, mon.rect.height as u32);
        assert!(screen_bgra.iter().any(|&b| b != 0), "captured screen was completely blank");

        let mut ui = glaze_ui::Ui::new().unwrap();
        let theme = glaze_ui::Theme::new(
            glaze_ui::Style::OneUi,
            glaze_ui::Scheme::Dark,
            glaze_ui::theme::SYSTEM_BLUE,
        );
        let mut board = Board::new(1, "Board 1");
        board.items.push(Item {
            id: 1,
            color: PALETTE[0].rgb,
            width: 8.0,
            filled: false,
            kind: ItemKind::Rect {
                from: [40.0, 40.0],
                to: [240.0, 140.0],
            },
        });
        let scale = (mon.dpi.max(96) as f32) / 96.0;
        let mut cache = RenderCache::default();
        let list = build_canvas(
            &mut cache,
            &mut ui.text,
            CanvasParams {
                theme: &theme,
                board: &board,
                size: (w, h),
                scale,
                pinned: true,
                selected: None,
                active_handle: None,
                overlay: CanvasOverlay::None,
            },
        );
        let rendered = glaze_ui::render(&mut ui, &list, w, h).unwrap();
        let composite = composite_premul_bgra_over_screen(w, h, &screen_bgra, &rendered.pixels).unwrap();

        let out_path = std::env::temp_dir().join(format!("glaze-board-live-cap-{}.png", std::process::id()));
        write_png(&composite, &out_path).unwrap();
        let decoder = png::Decoder::new(std::io::BufReader::new(File::open(&out_path).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        let mut decoded = vec![0u8; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut decoded).unwrap();
        assert_eq!((info.width, info.height), (w, h));
        // Top stroke of the red rectangle at logical (140, 40) must appear bright red in the PNG.
        let sx = (140.0 * scale).round() as u32;
        let sy = (40.0 * scale).round() as u32;
        let px = ((sy * w + sx) * 3) as usize;
        assert!(decoded[px] > 220, "expected red board stroke at ({sx},{sy}), got {:?}", &decoded[px..px + 3]);
        let _ = std::fs::remove_file(&out_path);
    }
}
