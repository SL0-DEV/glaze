//! What is on the displays right now, as pixels, and the windows that can be captured whole.
use anyhow::{Context, Result, ensure};
use glaze_app::glaze_ui::{Image, Rect};
use std::sync::Arc;
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT, TRUE},
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::*,
    },
    UI::WindowsAndMessaging::*,
};

/// A display, frozen at the moment of the capture. Places are its own device pixels.
pub struct Display {
    /// Its corner on the desktop.
    pub at: (i32, i32),
    pub scale: f32,
    pub image: Arc<Image>,
    /// Windows on it, the front one first, cut to the display.
    pub windows: Vec<(Rect, isize)>,
}
impl Display {
    pub fn size(&self) -> (f32, f32) {
        (self.image.width as f32, self.image.height as f32)
    }
    pub fn whole(&self) -> Rect {
        Rect::new(0.0, 0.0, self.size().0, self.size().1)
    }
    pub fn holds(&self, (x, y): (i32, i32)) -> bool {
        let (w, h) = self.size();
        (self.at.0..self.at.0 + w as i32).contains(&x) && (self.at.1..self.at.1 + h as i32).contains(&y)
    }
}

/// Where the pointer is on the desktop.
pub fn pointer() -> (i32, i32) {
    let mut at = POINT::default();
    // SAFETY: a query into a local.
    let _ = unsafe { GetCursorPos(&mut at) };
    (at.x, at.y)
}

/// Captures one monitor's current desktop pixels (without the pointer), for live board export.
pub fn capture_monitor(monitor: &glaze_desktop::Monitor) -> Result<Image> {
    pixels(
        (
            monitor.rect.x,
            monitor.rect.y,
            monitor.rect.width,
            monitor.rect.height,
        ),
        false,
    )
}

/// Takes every display at once, with the pointer drawn in when asked.
pub fn freeze(with_pointer: bool) -> Result<Vec<Display>> {
    let windows = windows();
    let displays: Vec<Display> = glaze_desktop::monitor_infos()
        .into_iter()
        .filter_map(|monitor| {
            let (x, y, w, h) = (monitor.rect.x, monitor.rect.y, monitor.rect.width, monitor.rect.height);
            let image = pixels((x, y, w, h), with_pointer)
                .inspect_err(|error| log::warn!("capturing the display at {x},{y}: {error:#}"))
                .ok()?;
            let whole = Rect::new(0.0, 0.0, w as f32, h as f32);
            let windows = windows
                .iter()
                .map(|(r, handle)| {
                    (
                        Rect::new(
                            (r.left - x) as f32,
                            (r.top - y) as f32,
                            (r.right - r.left) as f32,
                            (r.bottom - r.top) as f32,
                        )
                        .intersect(whole),
                        *handle,
                    )
                })
                .filter(|(r, _)| r.width() >= 24.0 && r.height() >= 24.0)
                .collect();
            Some(Display {
                at: (x, y),
                scale: monitor.dpi as f32 / 96.0,
                image: Arc::new(image),
                windows,
            })
        })
        .collect();
    ensure!(!displays.is_empty(), "Windows wouldn't give a picture of the screen");
    Ok(displays)
}

/// All displays as one picture, as they stand on the desk. Where there is none stays clear.
pub fn together<'a>(displays: impl Iterator<Item = &'a Display> + Clone) -> Image {
    let left = displays.clone().map(|d| d.at.0).min().unwrap_or(0);
    let top = displays.clone().map(|d| d.at.1).min().unwrap_or(0);
    let right = displays
        .clone()
        .map(|d| d.at.0 + d.image.width as i32)
        .max()
        .unwrap_or(1);
    let bottom = displays
        .clone()
        .map(|d| d.at.1 + d.image.height as i32)
        .max()
        .unwrap_or(1);
    let (width, height) = ((right - left) as usize, (bottom - top) as usize);
    let mut pixels = vec![0; width * height * 4];
    for display in displays {
        let (x, y) = ((display.at.0 - left) as usize, (display.at.1 - top) as usize);
        let row = display.image.width as usize * 4;
        for (line, from) in display.image.pixels.chunks_exact(row).enumerate() {
            let to = ((y + line) * width + x) * 4;
            pixels[to..to + row].copy_from_slice(from);
        }
    }
    Image {
        width: width as u32,
        height: height as u32,
        pixels,
    }
}

fn pixels((x, y, w, h): (i32, i32, i32, i32), with_pointer: bool) -> Result<Image> {
    // SAFETY: every GDI object made here is freed here; the DIB's bits are read before it is.
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0);
        let taken = (|| -> Result<Vec<u8>> {
            let bitmap = bitmap.as_ref().map_err(|e| anyhow::anyhow!("{e}"))?;
            let old = SelectObject(dc, (*bitmap).into());
            let copied = BitBlt(dc, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT);
            if with_pointer && copied.is_ok() {
                draw_pointer(dc, x, y);
            }
            let _ = GdiFlush();
            SelectObject(dc, old);
            copied.context("copying the screen")?;
            let mut pixels = std::slice::from_raw_parts(bits.cast::<u8>(), w as usize * h as usize * 4).to_vec();
            // GDI leaves the alpha at whatever it was; a screen is opaque.
            pixels.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
            Ok(pixels)
        })();
        if let Ok(bitmap) = bitmap {
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        Ok(Image {
            width: w as u32,
            height: h as u32,
            pixels: taken?,
        })
    }
}

unsafe fn draw_pointer(dc: HDC, x: i32, y: i32) {
    // SAFETY: the icon's bitmaps are copies this function owns and frees.
    unsafe {
        let mut cursor = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        if GetCursorInfo(&mut cursor).is_err() || cursor.flags != CURSOR_SHOWING {
            return;
        }
        let mut icon = ICONINFO::default();
        if GetIconInfo(cursor.hCursor.into(), &mut icon).is_err() {
            return;
        }
        let at = (
            cursor.ptScreenPos.x - icon.xHotspot as i32 - x,
            cursor.ptScreenPos.y - icon.yHotspot as i32 - y,
        );
        let _ = DrawIconEx(dc, at.0, at.1, cursor.hCursor.into(), 0, 0, 0, None, DI_NORMAL);
        let _ = DeleteObject(icon.hbmMask.into());
        let _ = DeleteObject(icon.hbmColor.into());
    }
}

/// Windows a person would point at, the front one first: shown, not cloaked by another virtual
/// desktop, not click-through, and not a sheet of glass under somebody else's window.
fn windows() -> Vec<(RECT, isize)> {
    unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> windows::core::BOOL {
        // SAFETY: `found` is the vector below, alive for the whole enumeration.
        let found = unsafe { &mut *(found.0 as *mut Vec<(RECT, isize)>) };
        // SAFETY: queries of a window the system just named; the buffers fit their attributes.
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return TRUE;
            }
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if style & WS_EX_TRANSPARENT.0 != 0 {
                return TRUE;
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
            if cloaked != 0 {
                return TRUE;
            }
            let mut name = [0u16; 64];
            let length = GetClassNameW(hwnd, &mut name) as usize;
            let class = String::from_utf16_lossy(&name[..length]);
            // The desktop is what is left when nothing else is under the pointer.
            if ["Progman", "WorkerW", "glaze.wallpaper.glass"].contains(&class.as_str()) {
                return TRUE;
            }
            let mut rect = RECT::default();
            let framed = DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut rect).cast(),
                size_of::<RECT>() as u32,
            );
            if framed.is_ok() || GetWindowRect(hwnd, &mut rect).is_ok() {
                found.push((rect, hwnd.0 as isize));
            }
        }
        TRUE
    }
    let mut found: Vec<(RECT, isize)> = Vec::new();
    // SAFETY: the callback only runs inside this call, with the vector it is given.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut found as isize)) };
    found
}

#[test]
fn displays_side_by_side_make_one_picture_with_the_gaps_clear() {
    let display = |at, w: u32, h: u32, value: u8| Display {
        at,
        scale: 1.0,
        image: Arc::new(Image {
            width: w,
            height: h,
            pixels: vec![value; (w * h * 4) as usize],
        }),
        windows: Vec::new(),
    };
    // The second stands to the left and a little lower, as on many desks.
    let all = together([display((0, 0), 4, 2, 10), display((-3, 1), 3, 2, 20)].iter());
    assert_eq!((all.width, all.height), (7, 3));
    assert_eq!(
        (all.pixel(3, 0)[0], all.pixel(0, 1)[0], all.pixel(0, 0)[3]),
        (10, 20, 0)
    );
    assert_eq!(all.pixel(6, 2)[3], 0);
}
