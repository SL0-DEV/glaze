//! Store apps (Settings, Calculator, ...) start only where Windows' "immersive shell" runs, which
//! Explorer hosts. This hosts it instead, on a thread of its own in the process that owns the
//! desktop. Undocumented; how to start it is learned from PawShell (MIT, see
//! THIRD-PARTY-NOTICES.md).

#![allow(non_snake_case)]

use std::cell::RefCell;
use std::ffi::c_void;

use anyhow::{Context, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    IServiceProvider,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Ole::IOleCommandTarget;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, interface, s, w};

use crate::{bands, desktop};

const BUILDER: GUID = GUID::from_u128(0xc71c41f1_ddad_42dc_a8fc_f5bfc61df957);
const SHELL: GUID = GUID::from_u128(0xc2f03a33_21f5_47fa_b4bb_156362a2f239);
const HOOK_SERVICE: GUID = GUID::from_u128(0x4624bd39_5fc3_44a8_a809_163a836e9031);
/// Explorer's own small tray items (sound, power, Bluetooth, eject).
const SYSTEM_ITEMS: GUID = GUID::from_u128(0x35CEC8A3_2BE6_11D2_8773_92E220524153);
const SYSTEM_ITEMS_GROUP: GUID = GUID::from_u128(0x000214D2_0000_0000_C000_000000000046);

#[interface("1c56b3e4-e6ea-4ced-8a74-73b72c6bd435")]
unsafe trait IBuilder: IUnknown {
    fn Create(&self, controller: *mut *mut c_void) -> HRESULT;
}

/// Only its first function is known here; it is never asked for by this made-up id.
#[interface("d0c5f7b2-0b0e-4f0a-9a53-3a6c1f3a7e11")]
unsafe trait IController: IUnknown {
    fn Start(&self) -> HRESULT;
}

#[interface("914d9b3a-5e53-4e14-bbba-46062acb35a4")]
unsafe trait IHookService: IUnknown {
    fn Register(&self, a: *const c_void, b: *const c_void) -> HRESULT;
    fn Unregister(&self, a: u32) -> HRESULT;
    fn Post(&self, event: WPARAM, window: LPARAM) -> HRESULT;
}

thread_local! {
    static HOOK: RefCell<Option<IHookService>> = const { RefCell::new(None) };
}

/// Starts the support and runs it until the process ends.
pub fn run() -> Result<()> {
    // SAFETY: COM and windows of this thread; the objects live until the process ends.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        listen()?;
        log::info!("{} calls for special windows led here", bands::redirect());
        let builder: IBuilder = CoCreateInstance(&BUILDER, None, CLSCTX_INPROC_SERVER).context("the Store apps' support")?;
        let mut controller = std::ptr::null_mut();
        builder.Create(&mut controller).ok().context("its controller")?;
        let controller = std::mem::ManuallyDrop::new(IController::from_raw(controller));
        controller.Start().ok().context("starting it")?;
        log::info!("Store apps can start");
        std::mem::forget(builder);
    }
    desktop::pump();
    Ok(())
}

/// The window Windows tells about opened, closed and activated windows, passed on to the support.
unsafe fn listen() -> Result<()> {
    // SAFETY: our own window; `SetTaskmanWindow` is user32's, undocumented, with this signature.
    unsafe {
        let user32 = GetModuleHandleW(w!("user32.dll"))?;
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window),
            hInstance: instance,
            lpszClassName: w!("TaskmanWndClass"),
            ..Default::default()
        });
        let hwnd = CreateWindowExW(
            Default::default(),
            w!("TaskmanWndClass"),
            None,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )?;
        let set = GetProcAddress(user32, s!("SetTaskmanWindow")).context("SetTaskmanWindow")?;
        let set: unsafe extern "system" fn(HWND) -> i32 = std::mem::transmute(set);
        if set(hwnd) == 0 {
            log::warn!("SetTaskmanWindow: {}", windows::core::Error::from_thread());
        }
        if !RegisterShellHookWindow(hwnd).as_bool() {
            log::warn!("RegisterShellHookWindow: {}", windows::core::Error::from_thread());
        }
        Ok(())
    }
}

unsafe extern "system" fn window(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: registers a name.
    thread_local!(static SHELLHOOK: u32 = unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) });
    if msg != SHELLHOOK.with(|m| *m) || msg == 0 {
        // SAFETY: the default for our own window.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // The service exists once the support has started.
    let hook = HOOK.with_borrow(Clone::clone).or_else(|| {
        // SAFETY: COM on its own thread.
        let service = unsafe {
            CoCreateInstance::<_, IServiceProvider>(&SHELL, None, CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER)
                .and_then(|p| p.QueryService::<IHookService>(&HOOK_SERVICE))
        };
        HOOK.replace(service.ok());
        HOOK.with_borrow(Clone::clone)
    });
    if let Some(hook) = hook {
        // SAFETY: the service's own function. 0x32 isn't for it.
        unsafe {
            if wparam.0 != 0x32 {
                let _ = hook.Post(wparam, lparam);
            }
        }
    }
    LRESULT(0)
}

/// Sizes the maximized windows of Store apps to what is free of their screens now. Windows does
/// that itself for all others and leaves these to Explorer.
pub fn fit_maximized() {
    // SAFETY: queries into locals; a window that has gone fails them. The move is only posted, so a
    // program that hangs holds nobody up.
    unsafe {
        let mut last = None;
        while let Ok(hwnd) = FindWindowExW(None, last, w!("ApplicationFrameWindow"), None) {
            last = Some(hwnd);
            if !IsWindowVisible(hwnd).as_bool() || !IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                continue;
            }
            let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let mut now = RECT::default();
            let read = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut screen).as_bool();
            if !read || GetWindowRect(hwnd, &mut now).is_err() {
                continue;
            }
            // A maximized window's border lies outside of the free part.
            let dpi = GetDpiForWindow(hwnd);
            let border = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
            let free = screen.rcWork;
            let (left, top) = (free.left - border, free.top - border);
            let (width, height) = (free.right + border - left, free.bottom + border - top);
            if (now.left, now.top, now.right - now.left, now.bottom - now.top) != (left, top, width, height) {
                let how = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
                let _ = SetWindowPos(hwnd, None, left, top, width, height, how);
            }
        }
    }
}

/// Shows Windows' own tray items and runs them until the process ends.
pub fn system_items() -> Result<()> {
    // SAFETY: COM on this thread; the object lives until the process ends.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let items: IOleCommandTarget = CoCreateInstance(&SYSTEM_ITEMS, None, CLSCTX_INPROC_SERVER)?;
        items.Exec(&SYSTEM_ITEMS_GROUP, 2, 0, std::ptr::null(), std::ptr::null_mut())?;
        std::mem::forget(items);
    }
    desktop::pump();
    Ok(())
}
