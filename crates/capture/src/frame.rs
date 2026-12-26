//! The thin line round the part of the screen being recorded.
use crate::record::Target;
use anyhow::{Result, ensure};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::*,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

/// Lies just outside the part, so it is never in the recording itself, and lets every click
/// through. Dropping it takes it away.
pub struct Frame(HWND);

impl Frame {
    /// None for a window, which Windows itself outlines and follows, and for a whole display.
    pub fn round(target: &Target, scale: f32) -> Result<Option<Self>> {
        if target.window.is_some() {
            return Ok(None);
        }
        let line = (2.0 * scale).round().max(2.0) as i32;
        let left = target.at.0 + target.area.left as i32;
        let top = target.at.1 + target.area.top as i32;
        let (w, h) = (target.area.width() as i32, target.area.height() as i32);
        // SAFETY: a window of this thread's own; the region belongs to it once it is set.
        unsafe {
            let monitor = MonitorFromPoint(POINT { x: target.at.0, y: target.at.1 }, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let known = GetMonitorInfoW(monitor, &mut info).as_bool();
            let screen = info.rcMonitor;
            if known && w >= screen.right - screen.left && h >= screen.bottom - screen.top {
                return Ok(None);
            }
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                lpszClassName: w!("GlazeRecordingFrame"),
                hbrBackground: CreateSolidBrush(COLORREF(0x0030_3bff)),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                // Known from the last recording: its brush stays in use.
                let _ = DeleteObject(class.hbrBackground.into());
            }
            let window = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class.lpszClassName,
                None,
                WS_POPUP,
                left - line,
                top - line,
                w + 2 * line,
                h + 2 * line,
                None,
                None,
                None,
                None,
            )?;
            let frame = Self(window);
            SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA)?;
            let outside = CreateRectRgn(0, 0, w + 2 * line, h + 2 * line);
            let inside = CreateRectRgn(line, line, line + w, line + h);
            CombineRgn(Some(outside), Some(outside), Some(inside), RGN_DIFF);
            let _ = DeleteObject(inside.into());
            ensure!(SetWindowRgn(window, Some(outside), false) != 0, "The frame's shape");
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            Ok(Some(frame))
        }
    }

    /// Fainter while the recording is paused.
    pub fn dim(&self, on: bool) {
        // SAFETY: made on this thread, which also changes it.
        let _ = unsafe { SetLayeredWindowAttributes(self.0, COLORREF(0), if on { 90 } else { 255 }, LWA_ALPHA) };
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: made on this thread, which also drops it.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: passed on as it came.
    unsafe { DefWindowProcW(window, message, w, l) }
}
