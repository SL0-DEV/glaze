//! Windows' own desktop, hosted here as Explorer hosts it: the icons, the wallpaper window Glaze
//! draws in, and the shell window the rest of Windows looks for.

#![allow(non_snake_case)]

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::mpsc::Sender;

use anyhow::{Context, Result, ensure};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Controls::{LV_MAX_WORKAREAS, LVA_SNAPTOGRID, LVM_ARRANGE, LVM_SETWORKAREAS};
use windows::Win32::UI::Shell::{IShellBrowser, IShellWindows, SID_STopLevelBrowser, SWC_DESKTOP, ShellWindows};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCSTR, PCWSTR, implement, interface, w};

use glaze_desktop::desktop_view::{CSIDL_DESKTOP, variant_i4};

use crate::appbars::Rect;
use crate::tray;

/// What the desktop asks its taskbar. Undocumented; the order is the one Windows 10 and 11 call.
#[interface("213E2DF9-9A14-4328-99B1-6961F9143CE9")]
unsafe trait IDeskTray: IUnknown {
    fn GetState(&self) -> u32;
    fn GetTrayWindow(&self, hwnd: *mut HWND) -> HRESULT;
    fn SetDesktopWindow(&self, hwnd: HWND) -> HRESULT;
    fn SetVar(&self, name: i32, value: u32) -> HRESULT;
    fn Unknown7(&self, a: *const c_void, b: *const c_void, c: *const c_void) -> HRESULT;
    fn Unknown8(&self, a: *const c_void, b: *const c_void, c: *const c_void) -> HRESULT;
    fn Unknown9(&self, a: *const c_void, b: *const c_void, c: *const c_void) -> HRESULT;
}

#[implement(IDeskTray)]
struct DeskTray(HWND);

impl IDeskTray_Impl for DeskTray_Impl {
    unsafe fn GetState(&self) -> u32 {
        2 // ABS_ALWAYSONTOP: not hiding
    }
    unsafe fn GetTrayWindow(&self, hwnd: *mut HWND) -> HRESULT {
        if hwnd.is_null() {
            return E_POINTER;
        }
        // SAFETY: the desktop's own out value.
        unsafe { hwnd.write(self.0) };
        S_OK
    }
    unsafe fn SetDesktopWindow(&self, _: HWND) -> HRESULT {
        S_OK
    }
    unsafe fn SetVar(&self, _: i32, _: u32) -> HRESULT {
        S_OK
    }
    unsafe fn Unknown7(&self, _: *const c_void, _: *const c_void, _: *const c_void) -> HRESULT {
        S_OK
    }
    unsafe fn Unknown8(&self, _: *const c_void, _: *const c_void, _: *const c_void) -> HRESULT {
        S_OK
    }
    unsafe fn Unknown9(&self, _: *const c_void, _: *const c_void, _: *const c_void) -> HRESULT {
        S_OK
    }
}

/// The desktop's entry in Windows' list of shell windows: whoever finds it there asks it for the
/// desktop's browser, and that one for the icons.
#[implement(IDispatch, IServiceProvider)]
struct Listed(IShellBrowser);

impl IServiceProvider_Impl for Listed_Impl {
    fn QueryService(&self, service: *const GUID, iid: *const GUID, out: *mut *mut c_void) -> windows::core::Result<()> {
        // SAFETY: the caller's GUIDs and out value, checked by the interfaces they are passed to.
        unsafe {
            if *service == SID_STopLevelBrowser {
                return self.0.query(iid, out).ok();
            }
            let services: IServiceProvider = self.0.cast()?;
            (Interface::vtable(&services).QueryService)(services.as_raw(), service, iid, out).ok()
        }
    }
}

/// Only its presence matters: the list takes nothing but an `IDispatch`.
impl IDispatch_Impl for Listed_Impl {
    fn GetTypeInfoCount(&self) -> windows::core::Result<u32> {
        Ok(0)
    }
    fn GetTypeInfo(&self, _: u32, _: u32) -> windows::core::Result<ITypeInfo> {
        Err(E_NOTIMPL.into())
    }
    fn GetIDsOfNames(&self, _: *const GUID, _: *const PCWSTR, _: u32, _: u32, _: *mut i32) -> windows::core::Result<()> {
        Err(DISP_E_UNKNOWNNAME.into())
    }
    fn Invoke(&self, _: i32, _: *const GUID, _: u32, _: DISPATCH_FLAGS, _: *const DISPPARAMS, _: *mut VARIANT, _: *mut EXCEPINFO, _: *mut u32) -> windows::core::Result<()> {
        Err(DISP_E_MEMBERNOTFOUND.into())
    }
}

thread_local! {
    /// What `SHCreateDesktop` gave this thread. It passes for a handle, but is Windows' desktop
    /// object itself: each of its tables starts with `QueryInterface` (public symbols of Windows
    /// 11 builds 26100 and 26300).
    static DESKTOP: Cell<*mut c_void> = const { Cell::new(std::ptr::null_mut()) };
}

/// Enters the desktop in Windows' list of shell windows, as Explorer does. Glaze's desktop menu
/// finds the icons through it, and installers start programs without their own admin rights.
/// On the desktop's thread, once it runs: this process then serves the list itself.
pub fn enter_in_list() {
    let enter = || -> Result<()> {
        // SAFETY: the object above, alive as long as its thread; borrowed, so not released here.
        unsafe {
            let desktop = DESKTOP.get();
            let desktop = IUnknown::from_raw_borrowed(&desktop).context("no desktop on this thread")?;
            let browser: IShellBrowser = desktop.cast().context("the desktop's browser")?;
            let list: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
            let entry: IDispatch = Listed(browser).into();
            let cookie = list.Register(&entry, GetShellWindow().0 as i32, SWC_DESKTOP)?;
            // Without its place nobody finds it.
            list.OnNavigate(cookie, &variant_i4(CSIDL_DESKTOP))?;
        }
        Ok(())
    };
    if let Err(error) = enter() {
        log::warn!("entering the desktop in the list of shell windows: {error:#}");
    }
}

/// Makes the taskbar's window and the desktop on this thread, says so through `made` with that
/// window, and runs both until the desktop ends.
pub fn run(made: &Sender<Result<isize>>) {
    type Create = unsafe extern "system" fn(*mut c_void) -> *mut c_void;
    type Loop = unsafe extern "system" fn(*mut c_void) -> i32;
    let create = || -> Result<_> {
        // SAFETY: `SHCreateDesktop` (200) and `SHDesktopMessageLoop` (201) with the arguments
        // Explorer gives them; the tray object is never released.
        unsafe {
            OleInitialize(None)?;
            let taskbar = tray::create()?;
            let shell32 = LoadLibraryW(w!("shell32.dll"))?;
            let export = |ordinal: usize| GetProcAddress(shell32, PCSTR(ordinal as *const u8)).with_context(|| format!("shell32 has no function {ordinal}"));
            let create: Create = std::mem::transmute(export(200)?);
            let run: Loop = std::mem::transmute(export(201)?);
            let desk: IDeskTray = DeskTray(taskbar).into();
            let desktop = create(desk.into_raw());
            ensure!(!desktop.is_null(), "Windows made no desktop");
            DESKTOP.set(desktop);
            ensure!(!GetShellWindow().is_invalid(), "Windows made a desktop without a shell window");
            Ok((run, desktop, taskbar.0 as isize))
        }
    };
    match create() {
        Ok((run, desktop, taskbar)) => {
            let _ = made.send(Ok(taskbar));
            // SAFETY: the desktop made above, on its own thread.
            unsafe { run(desktop) };
            log::error!("the desktop ended by itself");
        }
        Err(error) => drop(made.send(Err(error))),
    }
}

/// Minimized windows leave no small title bar behind, as with Explorer.
pub fn hide_minimized() {
    let mut metrics = MINIMIZEDMETRICS {
        cbSize: size_of::<MINIMIZEDMETRICS>() as u32,
        iArrange: MINIMIZEDMETRICS_ARRANGE(ARW_HIDE),
        ..Default::default()
    };
    // SAFETY: a local alive through the call.
    let set = unsafe {
        SystemParametersInfoW(SPI_SETMINIMIZEDMETRICS, metrics.cbSize, Some((&raw mut metrics).cast()), Default::default())
    };
    if let Err(error) = set {
        log::warn!("hiding minimized windows: {error}");
    }
}

/// Tells Windows the desktop is there: it takes the "Welcome" picture away.
pub fn announce() {
    for name in [w!("ShellDesktopSwitchEvent"), w!("Local\\ShellDesktopSwitchEvent")] {
        // SAFETY: opened, set and closed here.
        unsafe {
            if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, name) {
                let _ = SetEvent(event);
                let _ = CloseHandle(event);
            }
        }
    }
}

/// Shows the desktop: made by hand it starts hidden, without its wallpaper window and icons.
pub fn show() {
    // SAFETY: messages to the desktop's own windows, which answer on their own thread.
    unsafe {
        let desktop = GetShellWindow();
        let _ = ShowWindow(desktop, SW_SHOWNOACTIVATE);
        // What Explorer's taskbar tells it at sign-in: show the wallpaper (1) and the icons (2).
        // Only then does it take what is dropped on it. The number is the same in Windows 11
        // builds 26100 and 26300; elsewhere nothing happens.
        SendMessageTimeoutW(desktop, WM_USER + 0x5C, WPARAM(3), LPARAM(0), SMTO_ABORTIFHUNG, 3000, None);
        // The message Explorer's wallpaper fade uses: it puts the wallpaper in a window of its own.
        SendMessageTimeoutW(desktop, 0x052C, WPARAM(0xD), LPARAM(1), SMTO_ABORTIFHUNG, 3000, None);
        match FindWindowExW(Some(desktop), None, w!("SHELLDLL_DefView"), PCWSTR::null()) {
            // F5, without which the icons never load.
            Ok(view) => {
                SendMessageTimeoutW(view, WM_COMMAND, WPARAM(0x7103), LPARAM(0), SMTO_ABORTIFHUNG, 5000, None);
            }
            Err(error) => log::warn!("the desktop has no icon view: {error}"),
        }
    }
}

/// Moves the icons out from under the bars. The desktop does it by itself only for Explorer's
/// taskbar.
pub fn keep_icons_in(areas: &[Rect]) {
    // SAFETY: windows of this process, so the list can read the rectangles; they outlive the call.
    unsafe {
        let child = |parent, class| FindWindowExW(Some(parent), None, class, PCWSTR::null());
        let Ok(list) = child(GetShellWindow(), w!("SHELLDLL_DefView")).and_then(|view| child(view, w!("SysListView32"))) else { return };
        let mut own = RECT::default();
        if GetWindowRect(list, &mut own).is_err() {
            return;
        }
        let areas = areas.iter().map(|[l, t, r, b]| RECT { left: l - own.left, top: t - own.top, right: r - own.left, bottom: b - own.top });
        let areas: Vec<RECT> = areas.take(LV_MAX_WORKAREAS as usize).collect();
        SendMessageW(list, LVM_SETWORKAREAS, Some(WPARAM(areas.len())), Some(LPARAM(areas.as_ptr() as isize)));
        SendMessageW(list, LVM_ARRANGE, Some(WPARAM(LVA_SNAPTOGRID as usize)), Some(LPARAM(0)));
    }
}

/// Has this process hear about changed files and pass them on, as Explorer does for the PC.
pub fn watch_files() {
    // SAFETY: `SCNInitializeDesktop` (1002), which takes nothing.
    unsafe {
        let Ok(storage) = LoadLibraryW(w!("windows.storage.dll")) else { return };
        if let Some(start) = GetProcAddress(storage, PCSTR(1002 as *const u8)) {
            start();
        }
    }
}

/// Runs this thread's windows until it is told to end.
pub fn pump() {
    let mut message = MSG::default();
    // SAFETY: the plain message loop.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}
