//! The live picture of another window, or of a piece of it. Windows' compositor draws it straight
//! from that window, as in a taskbar preview: nothing is captured, copied or put into the program,
//! and it moves on while the window lies under others.
use anyhow::{Result, ensure};
use std::sync::Once;
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::{Dwm::*, Gdi::{BLACK_BRUSH, GetStockObject, HBRUSH}},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::{PCWSTR, w},
};

/// What of a window is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Piece {
    pub window: isize,
    /// Counted from the corner of the window's visible frame; `None`: all of it.
    pub area: Option<RECT>,
}

/// A window's visible frame on the desktop, and the corner its live picture is counted from: that
/// has the invisible borders one drags a window by, too.
fn frame(window: HWND) -> Option<(RECT, (i32, i32))> {
    let (mut seen, mut all) = (RECT::default(), RECT::default());
    // SAFETY: queries into locals of the sizes they are given; a window that is gone fails them.
    unsafe {
        GetWindowRect(window, &mut all).ok()?;
        let at = (&raw mut seen).cast();
        if DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, at, size_of::<RECT>() as u32).is_err() {
            seen = all;
        }
    }
    Some((seen, (all.left, all.top)))
}

impl Piece {
    /// The part of `window` under `area` of the desktop; all of the window where that is what it
    /// covers. `None`: they don't meet.
    pub fn of(window: isize, area: RECT) -> Option<Self> {
        let (seen, _) = frame(HWND(window as _))?;
        let cut = RECT {
            left: area.left.max(seen.left) - seen.left,
            top: area.top.max(seen.top) - seen.top,
            right: area.right.min(seen.right) - seen.left,
            bottom: area.bottom.min(seen.bottom) - seen.top,
        };
        let whole = cut == RECT { left: 0, top: 0, right: seen.right - seen.left, bottom: seen.bottom - seen.top };
        (cut.right - cut.left > 7 && cut.bottom - cut.top > 7)
            .then_some(Self { window, area: (!whole).then_some(cut) })
    }

    /// The middle of the window on the desktop.
    pub fn at(&self) -> Option<(i32, i32)> {
        let (seen, _) = frame(HWND(self.window as _))?;
        Some(((seen.left + seen.right) / 2, (seen.top + seen.bottom) / 2))
    }

    /// A minimized window has no picture: it comes back first, without the keyboard.
    fn unfold(&self) {
        let window = HWND(self.window as _);
        // SAFETY: queries and a request to a window that may be gone; then they fail.
        unsafe {
            if !IsIconic(window).as_bool() {
                return;
            }
            let _ = ShowWindowAsync(window, SW_SHOWNOACTIVATE);
            for _ in 0..25 {
                std::thread::sleep(std::time::Duration::from_millis(20));
                if !IsIconic(window).as_bool() {
                    break;
                }
            }
        }
    }

    /// The part to show in the live picture's own pixels, as the window is now.
    fn source(&self) -> Option<RECT> {
        let (seen, (x, y)) = frame(HWND(self.window as _))?;
        let (dx, dy) = (seen.left - x, seen.top - y);
        let part = self.area.unwrap_or(RECT { left: 0, top: 0, right: seen.right - seen.left, bottom: seen.bottom - seen.top });
        Some(RECT { left: part.left + dx, top: part.top + dy, right: part.right + dx, bottom: part.bottom + dy })
    }
}

/// How large `area` is.
fn size(area: RECT) -> (u32, u32) {
    ((area.right - area.left).max(1) as u32, (area.bottom - area.top).max(1) as u32)
}

/// Windows' own procedure.
unsafe extern "system" fn plain(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: the arguments as Windows gave them.
    unsafe { DefWindowProcW(window, message, w, l) }
}

/// The window the picture is drawn in. It takes no input: the view over it does.
pub struct Screen {
    piece: Piece,
    window: HWND,
    picture: isize,
    source: RECT,
    /// What it was last told, so that nothing is composed again for nothing.
    placed: Option<Placed>,
}

type Placed = ((i32, i32), (i32, i32), u8, RECT);

impl Screen {
    pub fn new(piece: Piece) -> Result<Self> {
        const CLASS: PCWSTR = w!("glaze.capture.live");
        static ONCE: Once = Once::new();
        piece.unfold();
        let source = piece.source();
        ensure!(source.is_some(), "That window is gone.");
        // SAFETY: a class with Windows' own procedure, registered once, and a window of it that this
        // value owns. The thumbnail goes with it.
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            ONCE.call_once(|| {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(plain),
                    hInstance: instance,
                    lpszClassName: CLASS,
                    hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                    ..Default::default()
                });
            });
            let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT;
            let window =
                CreateWindowExW(style, CLASS, w!("Live window"), WS_POPUP, 0, 0, 1, 1, None, None, Some(instance), None)?;
            let round = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                window,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const round).cast(),
                size_of_val(&round) as u32,
            );
            let mut screen = Self { piece, window, picture: 0, source: source.unwrap_or_default(), placed: None };
            screen.picture = DwmRegisterThumbnail(window, HWND(piece.window as _))?;
            Ok(screen)
        }
    }

    pub fn size(&self) -> (u32, u32) {
        size(self.source)
    }

    /// Follows the window. Whether it is still there.
    pub fn follow(&mut self) -> bool {
        let window = HWND(self.piece.window as _);
        // SAFETY: two queries that only fail for a window that is gone.
        let (there, minimized) = unsafe { (IsWindow(Some(window)).as_bool(), IsIconic(window).as_bool()) };
        // A minimized window has no frame: its last picture stays.
        if there && !minimized && let Some(source) = self.piece.source() {
            self.source = source;
        }
        there
    }

    /// Something may have come between it and its view: the next [`place`](Self::place) says all
    /// of it again.
    pub fn stir(&mut self) {
        self.placed = None;
    }

    /// Puts the picture at `(x, y)`, just under the window `below`.
    pub fn place(&mut self, (x, y): (i32, i32), (w, h): (i32, i32), opacity: f32, below: HWND) {
        let opacity = (opacity * 255.).round() as u8;
        let all = ((x, y), (w, h), opacity, self.source);
        if self.placed.replace(all) == Some(all) {
            return;
        }
        let to = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: RECT { left: 0, top: 0, right: w, bottom: h },
            rcSource: self.source,
            fVisible: true.into(),
            ..Default::default()
        };
        // SAFETY: this value's own window and thumbnail.
        unsafe {
            let _ = SetLayeredWindowAttributes(self.window, COLORREF(0), opacity, LWA_ALPHA);
            let _ = DwmUpdateThumbnailProperties(self.picture, &to);
            let _ = SetWindowPos(self.window, Some(below), x, y, w, h, SWP_NOACTIVATE | SWP_NOOWNERZORDER);
        }
    }

    pub fn show(&self, on: bool) {
        // SAFETY: this value's own window.
        let _ = unsafe { ShowWindow(self.window, if on { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
    }

    /// Brings the window itself to the front.
    pub fn go(&self) {
        let window = HWND(self.piece.window as _);
        // SAFETY: a message without pointers and a request; a window that is gone fails both.
        unsafe {
            if IsIconic(window).as_bool() {
                let _ = PostMessageW(Some(window), WM_SYSCOMMAND, WPARAM(SC_RESTORE as usize), LPARAM(0));
            }
            let _ = SetForegroundWindow(window);
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: both are this value's own, and go once.
        unsafe {
            if self.picture != 0 {
                let _ = DwmUnregisterThumbnail(self.picture);
            }
            let _ = DestroyWindow(self.window);
        }
    }
}
