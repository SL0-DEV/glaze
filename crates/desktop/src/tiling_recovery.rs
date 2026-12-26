//! Where windows were before Glaze arranged them (docs/tiling.md). It is written down before the
//! first of them is moved: the shell puts them back when it stops, and core does after a crash.

use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HWND, RECT};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{Rect, bars_before, monitors};

/// A window, which another one never is by chance: handles are used again, but not in the same
/// process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub window: isize,
    pub pid: u32,
    started: u64,
}

impl Identity {
    pub fn of(window: HWND) -> Option<Self> {
        let mut pid = 0;
        let mut times = [FILETIME::default(); 4];
        // SAFETY: read-only queries into locals; the process handle is closed here.
        unsafe {
            GetWindowThreadProcessId(window, Some(&mut pid));
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let [created, exit, kernel, user] = &mut times;
            let read = GetProcessTimes(process, created, exit, kernel, user);
            let _ = CloseHandle(process);
            read.ok()?;
        }
        let started = (u64::from(times[0].dwHighDateTime) << 32) | u64::from(times[0].dwLowDateTime);
        Some(Self { window: window.0 as isize, pid, started })
    }

    fn hwnd(self) -> HWND {
        HWND(self.window as _)
    }

    fn is_there(self) -> bool {
        Self::of(self.hwnd()) == Some(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Entry {
    identity: Identity,
    /// Left, top, right and bottom on the screen, or the normal ones of one that was maximized.
    place: [i32; 4],
    zoomed: bool,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Data {
    windows: Vec<Entry>,
    /// Windows' own snapping is off for as long.
    snap: bool,
}

pub struct Journal {
    path: PathBuf,
    data: Data,
}

fn path() -> Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is missing")?;
    Ok(PathBuf::from(local).join("glaze").join("tiling-recovery.json"))
}

impl Journal {
    /// What an earlier run left is put back first.
    pub fn begin() -> Result<Self> {
        restore_pending();
        Ok(Self { path: path()?, data: Data::default() })
    }

    fn save(&self) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let new = self.path.with_extension("json.new");
        std::fs::write(&new, serde_json::to_vec(&self.data)?)?;
        std::fs::rename(new, &self.path)?;
        Ok(())
    }

    /// Before a window is moved for the first time.
    pub fn remember(&mut self, identity: Identity) -> Result<()> {
        if self.data.windows.iter().any(|e| e.identity == identity) {
            return Ok(());
        }
        let entry = Entry::of(identity).context("the window is gone")?;
        self.data.windows.push(entry);
        self.save().inspect_err(|_| _ = self.data.windows.pop())
    }

    /// The window was closed.
    pub fn forget(&mut self, identity: Identity) {
        let before = self.data.windows.len();
        self.data.windows.retain(|e| e.identity != identity);
        if self.data.windows.len() != before
            && let Err(e) = self.save()
        {
            log::warn!("windows' places: {e:#}");
        }
    }

    /// Puts one window back.
    pub fn give_back(&mut self, identity: Identity) {
        if let Some(entry) = self.data.windows.iter().find(|e| e.identity == identity) {
            entry.put_back(&monitors());
            self.forget(identity);
        }
    }

    /// Windows would put a dragged window into halves and corners of the screen. For this session
    /// only: nothing is written to the person's settings.
    pub fn stop_snap(&mut self) -> Result<()> {
        let mut on = windows::core::BOOL::default();
        // SAFETY: writes one BOOL to a local.
        unsafe { SystemParametersInfoW(SPI_GETWINARRANGING, 0, Some((&raw mut on).cast()), Default::default())? };
        if on.as_bool() {
            self.data.snap = true;
            self.save()?;
            set_snap(false)?;
        }
        Ok(())
    }

    /// Puts everything back.
    pub fn restore(&mut self) {
        let data = std::mem::take(&mut self.data);
        if data.snap
            && let Err(e) = set_snap(true)
        {
            log::warn!("Windows' snapping stays off: {e}");
        }
        let monitors = monitors();
        for entry in &data.windows {
            entry.put_back(&monitors);
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

fn set_snap(on: bool) -> windows::core::Result<()> {
    // SAFETY: this action takes its value in `uiParam`; no flag writes it to the profile.
    unsafe { SystemParametersInfoW(SPI_SETWINARRANGING, on.into(), None, Default::default()) }
}

impl Entry {
    fn of(identity: Identity) -> Option<Self> {
        let (window, mut rect) = (identity.hwnd(), RECT::default());
        let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        // SAFETY: read-only queries of another window into locals.
        let zoomed = unsafe {
            GetWindowRect(window, &mut rect).ok()?;
            GetWindowPlacement(window, &mut placement).ok()?;
            IsZoomed(window).as_bool()
        };
        if zoomed {
            let normal = placement.rcNormalPosition;
            let (x, y) = bars_before(normal.into());
            rect = RECT { left: normal.left + x, top: normal.top + y, right: normal.right + x, bottom: normal.bottom + y };
        }
        Some(Self { identity, place: [rect.left, rect.top, rect.right, rect.bottom], zoomed })
    }

    /// The window does it when it gets to it, so one that hangs holds up nothing.
    fn put_back(&self, monitors: &[Rect]) {
        let window = self.identity.hwnd();
        if !self.identity.is_there() || leave_alone(window, monitors) {
            return;
        }
        let place = on_screen(self.place, monitors);
        let (x, y) = bars_before(Rect { x: place[0], y: place[1], width: place[2] - place[0], height: place[3] - place[1] });
        // SAFETY: read-only queries; a stale handle is none of it.
        let (hidden, minimized, zoomed) =
            unsafe { (!IsWindowVisible(window).as_bool(), IsIconic(window).as_bool(), IsZoomed(window).as_bool()) };
        let show = if hidden {
            SW_HIDE
        } else if minimized {
            SW_SHOWMINNOACTIVE
        } else if self.zoomed {
            SW_SHOWMAXIMIZED
        } else if zoomed {
            SW_SHOWNA
        } else {
            SW_SHOWNOACTIVATE
        };
        let again = if minimized && self.zoomed { WPF_RESTORETOMAXIMIZED } else { Default::default() };
        let placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            flags: WPF_ASYNCWINDOWPLACEMENT | again,
            showCmd: show.0 as u32,
            rcNormalPosition: RECT { left: place[0] - x, top: place[1] - y, right: place[2] - x, bottom: place[3] - y },
            ..Default::default()
        };
        // Twice: on a display of another scale the first makes it resize itself.
        for _ in 0..2 {
            // SAFETY: `placement` has its length set and outlives the call; a stale handle just fails.
            if let Err(e) = unsafe { SetWindowPlacement(window, &placement) } {
                log::info!("a window could not be put back: {e}");
                return;
            }
        }
    }
}

/// A film, a game or something pinned over all others, which went where it is by itself.
fn leave_alone(window: HWND, monitors: &[Rect]) -> bool {
    let mut at = RECT::default();
    // SAFETY: read-only queries into a local; a stale handle fails them.
    let (style, ex) = unsafe {
        if GetWindowRect(window, &mut at).is_err() {
            return true;
        }
        (GetWindowLongPtrW(window, GWL_STYLE) as u32, GetWindowLongPtrW(window, GWL_EXSTYLE) as u32)
    };
    let seen = |m: &Rect| at.right > m.x && at.bottom > m.y && at.left < m.x + m.width && at.top < m.y + m.height;
    let filled = |m: &Rect| {
        at.left <= m.x && at.top <= m.y && at.right >= m.x + m.width && at.bottom >= m.y + m.height
    };
    let fills = style & WS_CAPTION.0 != WS_CAPTION.0 && monitors.iter().any(filled);
    (fills || ex & WS_EX_TOPMOST.0 != 0) && monitors.iter().any(seen)
}

/// `place`, or the middle of the first display if its own is no longer there.
fn on_screen(place: [i32; 4], monitors: &[Rect]) -> [i32; 4] {
    let [left, top, right, bottom] = place;
    let middle = ((left + right) / 2, (top + bottom) / 2);
    match monitors.first() {
        Some(m) if !monitors.iter().any(|m| m.contains_point(middle.0, middle.1)) => {
            let (width, height) = ((right - left).min(m.width), (bottom - top).min(m.height));
            let (x, y) = (m.x + (m.width - width) / 2, m.y + (m.height - height) / 2);
            [x, y, x + width, y + height]
        }
        _ => place,
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        self.restore();
    }
}

/// Puts back what a shell that is gone had arranged. Nothing without its file.
pub fn restore_pending() {
    let Ok(path) = path() else { return };
    let Ok(bytes) = std::fs::read(&path) else { return };
    match serde_json::from_slice(&bytes) {
        Ok(data) => {
            log::info!("putting back the windows that were arranged");
            Journal { path, data }.restore();
        }
        Err(e) => {
            log::warn!("windows' places can't be read: {e}");
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: Rect = Rect { x: -1920, y: 0, width: 1920, height: 1080 };
    const MAIN: Rect = Rect { x: 0, y: 0, width: 1920, height: 1080 };

    #[test]
    fn a_window_whose_display_is_gone_goes_to_the_first_one() {
        let place = [-1000, 100, -200, 700];
        assert_eq!(on_screen(place, &[MAIN, LEFT]), place);
        assert_eq!(on_screen(place, &[MAIN]), [560, 240, 1360, 840]);
        assert_eq!(on_screen([4000, 0, 9000, 5000], &[MAIN]), [0, 0, 1920, 1080]);
        assert_eq!(on_screen(place, &[]), place);
    }

    /// A real window, which nobody sees.
    #[test]
    fn windows_go_back_to_where_they_were() {
        use windows::Win32::Foundation::COLORREF;
        use windows::core::w;
        // SAFETY: windows of this test's own, on its own thread, destroyed at its end.
        let (owner, window) = unsafe {
            let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE;
            let owner = CreateWindowExW(Default::default(), w!("STATIC"), None, WS_POPUP, 0, 0, 0, 0, None, None, None, None).unwrap();
            let window =
                CreateWindowExW(ex, w!("STATIC"), None, WS_OVERLAPPEDWINDOW, 220, 180, 500, 400, Some(owner), None, None, None).unwrap();
            SetLayeredWindowAttributes(window, COLORREF(0), 0, LWA_ALPHA).unwrap();
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            (owner, window)
        };
        let path = std::env::temp_dir().join(format!("glaze-tiling-{}.json", std::process::id()));
        let mut journal = Journal { path: path.clone(), data: Data::default() };
        let identity = Identity::of(window).unwrap();
        journal.remember(identity).unwrap();
        let entry = journal.data.windows[0];
        let written: Data = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written, journal.data);
        // SAFETY: as above.
        unsafe { SetWindowPos(window, None, 5000, 0, 300, 300, SWP_NOACTIVATE | SWP_NOZORDER).unwrap() };
        assert_ne!(Entry::of(identity), Some(entry));
        // Its first place counts, not the one it has now.
        journal.remember(identity).unwrap();
        journal.restore();
        assert_eq!(Entry::of(identity), Some(entry));
        assert!(!path.exists());
        // One that is gone is left out.
        let gone = Identity { started: 1, ..identity };
        assert!(!gone.is_there());
        // SAFETY: as above.
        unsafe {
            DestroyWindow(window).unwrap();
            DestroyWindow(owner).unwrap();
        }
    }
}
