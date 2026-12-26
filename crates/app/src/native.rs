//! What an app window needs from Win32 that stillkit's surface doesn't offer: a call while Windows
//! runs its own move and resize loop, a shape kept through it, and the icon embedded in the
//! executable.
use std::cell::{Cell, RefCell};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::ClientToScreen,
    System::{
        LibraryLoader::GetModuleHandleW,
        Memory::{HeapOptimizeResources, HeapSetInformation},
    },
    UI::{
        Shell::{DefSubclassProc, SetWindowSubclass},
        WindowsAndMessaging::{
            GCLP_HICON, GCLP_HICONSM, GetClientRect, GetWindowRect, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED,
            LoadImageW, SendMessageW, SetClassLongPtrW, WM_SETICON, WM_SHOWWINDOW, WM_SIZING, WM_WINDOWPOSCHANGED,
            WMSZ_BOTTOM, WMSZ_TOP, WMSZ_TOPLEFT, WMSZ_TOPRIGHT,
        },
    },
};

/// Gives memory that was freed back to Windows, instead of keeping it for later.
pub fn trim() {
    // HEAP_OPTIMIZE_RESOURCES_INFORMATION: version 1, no flags.
    let how = [1u32, 0];
    // SAFETY: a documented request for all heaps of the process, with its own small struct.
    let asked = unsafe { HeapSetInformation(None, HeapOptimizeResources, Some((&raw const how).cast()), size_of_val(&how)) };
    if let Err(error) = asked {
        log::debug!("trimming heaps: {error}");
    }
}

type Hook = Box<dyn FnMut()>;
thread_local! {
    static MOVED: RefCell<Option<Hook>> = const { RefCell::new(None) };
    static SHAPE: Cell<Option<f32>> = const { Cell::new(None) };
}

/// The width over the height that the client area keeps while the window is dragged to another
/// size.
pub fn keep_shape(shape: Option<f32>) {
    SHAPE.set(shape);
}

/// `rect`, dragged at `edge`, in the shape: the sides that aren't dragged give way. `frame` is
/// what the window has around its client area.
fn shaped(rect: &mut RECT, edge: u32, shape: f32, frame: (i32, i32)) {
    let (w, h) = (rect.right - rect.left - frame.0, rect.bottom - rect.top - frame.1);
    if matches!(edge, WMSZ_TOP | WMSZ_BOTTOM) {
        rect.right = rect.left + (h as f32 * shape).round() as i32 + frame.0;
        return;
    }
    let height = (w as f32 / shape).round() as i32 + frame.1;
    if matches!(edge, WMSZ_TOPLEFT | WMSZ_TOPRIGHT) {
        rect.top = rect.bottom - height;
    } else {
        rect.bottom = rect.top + height;
    }
}

/// Where the client area starts on screen, in device pixels.
pub fn origin(hwnd: HWND) -> (i32, i32) {
    let mut point = POINT::default();
    // SAFETY: a query of a window into a local.
    let _ = unsafe { ClientToScreen(hwnd, &mut point) };
    (point.x, point.y)
}

/// Runs `hook` after each move, resize, show and hide of the window, inside Windows' own modal
/// loops too. `None` removes it.
pub fn on_moved(hwnd: HWND, hook: Option<Hook>) {
    if hook.is_some() {
        // SAFETY: a static procedure without callback state on this thread's own window.
        let _ = unsafe { SetWindowSubclass(hwnd, Some(subclass), 0x6170, 0) };
    }
    MOVED.with_borrow_mut(|slot| *slot = hook);
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if msg == WM_SIZING
        && let Some(shape) = SHAPE.get()
    {
        let (mut window, mut client) = (RECT::default(), RECT::default());
        // SAFETY: queries into locals; WM_SIZING's lParam is the rectangle to change.
        unsafe {
            if GetWindowRect(hwnd, &mut window).is_ok() && GetClientRect(hwnd, &mut client).is_ok() {
                let frame = (window.right - window.left - client.right, window.bottom - window.top - client.bottom);
                shaped(&mut *(l.0 as *mut RECT), w.0 as u32, shape, frame);
            }
        }
        return LRESULT(1);
    }
    // SAFETY: the message goes on unchanged.
    let result = unsafe { DefSubclassProc(hwnd, msg, w, l) };
    if matches!(msg, WM_WINDOWPOSCHANGED | WM_SHOWWINDOW) {
        // Taken out while it runs, so a move it causes itself cannot run it again.
        if let Some(mut hook) = MOVED.with_borrow_mut(Option::take) {
            hook();
            MOVED.with_borrow_mut(|slot| {
                slot.get_or_insert(hook);
            });
        }
    }
    result
}

/// The executable's own icon (resource 101) for the taskbar, Alt+Tab and the window class.
pub fn set_icon(hwnd: HWND, scale: f32) {
    // SAFETY: resource 101 is embedded by `resource.rs`; LR_SHARED leaves ownership with Windows.
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return;
        };
        for (kind, class, size) in [
            (ICON_BIG, GCLP_HICON, 32.0),
            (ICON_SMALL, GCLP_HICONSM, 16.0),
        ] {
            let size = (size * scale).round() as i32;
            let name = windows::core::PCWSTR(101usize as *const u16);
            let Ok(icon) = LoadImageW(Some(module.into()), name, IMAGE_ICON, size, size, LR_SHARED)
            else {
                continue; // an example or test binary has no icon
            };
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(kind as usize)),
                Some(LPARAM(icon.0 as isize)),
            );
            SetClassLongPtrW(hwnd, class, icon.0 as isize);
        }
    }
}

#[test]
fn a_kept_shape_moves_the_sides_that_are_not_dragged() {
    use windows::Win32::UI::WindowsAndMessaging::{WMSZ_BOTTOMRIGHT, WMSZ_LEFT};
    let start = RECT { left: 100, top: 100, right: 1700, bottom: 700 };
    for (edge, expected) in [
        (WMSZ_LEFT, (100, 100, 1700, 1000)),
        (WMSZ_BOTTOMRIGHT, (100, 100, 1700, 1000)),
        (WMSZ_TOPRIGHT, (100, -200, 1700, 700)),
        (WMSZ_BOTTOM, (100, 100, 1167, 700)),
    ] {
        let mut rect = start;
        shaped(&mut rect, edge, 16.0 / 9.0, (0, 0));
        assert_eq!((rect.left, rect.top, rect.right, rect.bottom), expected);
    }
    let mut rect = start;
    shaped(&mut rect, WMSZ_BOTTOM, 2.0, (10, 40));
    assert_eq!((rect.right - rect.left - 10, rect.bottom - rect.top - 40), (1120, 560));
}
