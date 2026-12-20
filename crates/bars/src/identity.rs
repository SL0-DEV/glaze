//! Ask the Windows shell for the same application identity on both sides of a dock pin.
//! IApplicationResolver2 is private to Windows. Use only its versioned interface and
//! keep the property-store and package fallbacks when it isn't available.

#![allow(non_snake_case)]

use std::{ffi::c_void, ptr::null_mut};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::IShellItem;
use windows::core::{BOOL, GUID, HRESULT, HSTRING, Interface, PCWSTR, PWSTR};

// Vtable prefix through GetBestShortcutAndAppIDForAppPath, including skipped slots.
// https://github.com/winsiderss/systeminformer/blob/master/phlib/include/appresolverp.h#L461-L528
const APP_RESOLVER: GUID = GUID::from_u128(0x660b90c8_73a9_4b58_8cae_355b7f55341b);

#[windows::core::interface("de25675a-72de-44b4-9373-05170450c140")]
unsafe trait IApplicationResolver2: windows::core::IUnknown {
    unsafe fn GetAppIDForShortcut(&self, item: *mut c_void, id: *mut PWSTR) -> HRESULT;
    unsafe fn GetAppIDForShortcutObject(
        &self,
        link: *mut c_void,
        item: *mut c_void,
        id: *mut PWSTR,
    ) -> HRESULT;
    unsafe fn GetAppIDForWindow(
        &self,
        hwnd: HWND,
        id: *mut PWSTR,
        prevent_pin: *mut BOOL,
        explicit: *mut BOOL,
        embedded: *mut BOOL,
    ) -> HRESULT;
    unsafe fn GetAppIDForProcess(
        &self,
        pid: u32,
        id: *mut PWSTR,
        prevent_pin: *mut BOOL,
        explicit: *mut BOOL,
        embedded: *mut BOOL,
    ) -> HRESULT;
    unsafe fn GetShortcutForProcess(&self, pid: u32, item: *mut *mut c_void) -> HRESULT;
    unsafe fn GetBestShortcutForAppID(&self, id: PCWSTR, item: *mut *mut c_void) -> HRESULT;
    unsafe fn GetBestShortcutAndAppIDForAppPath(
        &self,
        path: PCWSTR,
        item: *mut *mut c_void,
        id: *mut PWSTR,
    ) -> HRESULT;
}

/// One instance per COM apartment, kept on the thread that created it.
pub(crate) struct Resolver(Option<IApplicationResolver2>);

impl Default for Resolver {
    fn default() -> Self {
        // SAFETY: QueryInterface selects the exact vtable above or fails.
        Self(unsafe { CoCreateInstance(&APP_RESOLVER, None, CLSCTX_INPROC_SERVER) }.ok())
    }
}

impl Resolver {
    pub fn window(&self, hwnd: HWND) -> Option<String> {
        let resolver = self.0.as_ref()?;
        // SAFETY: a read-only HWND query. The three flags are optional outputs.
        read_id(|id| unsafe {
            resolver.GetAppIDForWindow(hwnd, id, null_mut(), null_mut(), null_mut())
        })
    }

    pub fn process(&self, pid: u32) -> Option<String> {
        let resolver = self.0.as_ref()?;
        // SAFETY: the optional flags are unused, as for the window query.
        read_id(|id| unsafe {
            resolver.GetAppIDForProcess(pid, id, null_mut(), null_mut(), null_mut())
        })
    }

    pub fn shortcut(&self, item: &IShellItem) -> Option<String> {
        let resolver = self.0.as_ref()?;
        // SAFETY: the borrowed shell item stays alive for this call.
        read_id(|id| unsafe { resolver.GetAppIDForShortcut(item.as_raw(), id) })
    }

    pub fn executable(&self, path: &str) -> Option<String> {
        let resolver = self.0.as_ref()?;
        let path = HSTRING::from(path);
        // SAFETY: path is NUL-terminated and the shortcut output is optional.
        read_id(|id| unsafe {
            resolver.GetBestShortcutAndAppIDForAppPath(PCWSTR(path.as_ptr()), null_mut(), id)
        })
    }
}

fn read_id(query: impl FnOnce(&mut PWSTR) -> HRESULT) -> Option<String> {
    let mut id = PWSTR::null();
    let result = query(&mut id);
    if id.is_null() {
        return None;
    }
    // SAFETY: resolver outputs are task-allocated. Free even on conversion failure.
    unsafe {
        let value = if result.is_ok() {
            id.to_string().ok()
        } else {
            None
        };
        CoTaskMemFree(Some(id.0.cast()));
        // Without an app registration the shell can return the executable path
        // itself. Leave that to path matching, never use it as an AppsFolder ID.
        value.filter(|id| !id.is_empty() && !std::path::Path::new(id).is_absolute())
    }
}
