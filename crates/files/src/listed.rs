//! This window in Windows' list of shell windows, as Explorer enters its own. "Show in folder" of
//! browsers and other programs (`SHOpenFolderAndSelectItems`) looks the folder up there, opens
//! it when no window has it, waits for one that does, and asks that one to select the file.
//!
//! The list is served by Explorer, or by `glaze-logon` without it. A thread of its own talks to
//! it, so that a busy Explorer never holds up the window.

#![allow(non_snake_case)]

use std::ffi::c_void;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result, ensure};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::IOleWindow_Impl;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::{InitVariantFromBuffer, VARIANT};
use windows::Win32::UI::Controls::LPFNSVADDPROPSHEETPAGE;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, BSTR, GUID, HRESULT, HSTRING, IUnknown, IUnknownImpl, Interface, PCWSTR, Ref, implement};

use crate::shell::text;

/// There is something new in the channel.
const NEWS: u32 = WM_APP + 1;

/// An item another program wants shown, and whether what is selected already stays selected.
pub type Asked = (String, bool);

/// The entry of one window. Gone from the list when this is dropped.
pub struct Listed {
    folders: Sender<String>,
    thread: u32,
    /// The folder the list was last told about.
    last: String,
}

impl Listed {
    /// `show` runs on the entry's thread, for each item another program asks this window to select.
    pub fn new(window: HWND, show: impl Fn(Asked) + 'static + Send) -> Result<Self> {
        let (folders, inbox) = channel();
        let (ready, thread) = channel();
        let window = window.0 as usize;
        glaze_app::aside("files-listed", move || {
            let mut message = MSG::default();
            // SAFETY: makes this thread's message queue before anyone posts to it.
            unsafe {
                let _ = PeekMessageW(&mut message, None, WM_USER, WM_USER, PM_NOREMOVE);
                let _ = ready.send(GetCurrentThreadId());
            }
            if let Err(error) = serve(HWND(window as _), &inbox, Box::new(show)) {
                log::warn!("the list of shell windows: {error:#}");
            }
        });
        Ok(Self { folders, thread: thread.recv()?, last: String::new() })
    }

    /// The window shows `folder` now.
    pub fn follow(&mut self, folder: &str) {
        if self.last != folder {
            self.last = folder.to_owned();
            let _ = self.folders.send(self.last.clone());
            self.wake(NEWS);
        }
    }

    fn wake(&self, message: u32) {
        // SAFETY: a plain message; a thread that has ended refuses it.
        let _ = unsafe { PostThreadMessageW(self.thread, message, WPARAM(0), LPARAM(0)) };
    }
}

impl Drop for Listed {
    fn drop(&mut self) {
        self.wake(WM_QUIT);
    }
}

/// An absolute item list, freed with this.
struct Id(*mut ITEMIDLIST);

impl Id {
    fn of(path: &str) -> Result<Self> {
        let mut id = std::ptr::null_mut();
        // SAFETY: a terminated name; the list it gives is owned by `Id`.
        unsafe { SHParseDisplayName(&HSTRING::from(path), None, &mut id, 0, None)? };
        ensure!(!id.is_null(), "no such place");
        Ok(Self(id))
    }

    /// As the list of shell windows wants it: the bytes in a `VARIANT`.
    fn variant(&self) -> Result<VARIANT> {
        // SAFETY: a live, terminated item list; its bytes are copied.
        Ok(unsafe { InitVariantFromBuffer(self.0.cast(), ILGetSize(Some(self.0)))? })
    }

    /// The full path of an item in this folder.
    fn item(&self, child: *const ITEMIDLIST) -> Result<String> {
        // SAFETY: both lists live through the calls; the name is freed by `text`.
        unsafe {
            let item: IShellItem = SHCreateItemWithParent(Some(self.0), None, child)?;
            text(item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)?)
        }
    }
}

impl Drop for Id {
    fn drop(&mut self) {
        // SAFETY: allocated by the shell, freed once.
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

// SAFETY: plain memory without ties to a thread.
unsafe impl Send for Id {}

type Place = Arc<Mutex<Option<Id>>>;

fn serve(window: HWND, inbox: &Receiver<String>, show: Box<dyn Fn(Asked)>) -> Result<()> {
    // SAFETY: activation in the apartment `aside` made.
    let list: IShellWindows = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_ALL) }.context("finding it")?;
    let place = Place::default();
    let entry: IWebBrowserApp = Entry { window, place: place.clone(), show }.into();
    let mut cookie = None;
    let mut message = MSG::default();
    // SAFETY: this thread's own queue. Calls from other programs arrive through it as well.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            if !message.hwnd.is_invalid() || message.message != NEWS {
                DispatchMessageW(&message);
                continue;
            }
            // Only the newest matters.
            let Some(folder) = inbox.try_iter().last() else { continue };
            // What only Files knows, such as the inside of an archive, isn't a place for others.
            let id = Id::of(&folder).ok();
            let at = id.as_ref().map(Id::variant).transpose()?;
            *place.lock().unwrap_or_else(PoisonError::into_inner) = id;
            let done = match (at, cookie) {
                (Some(at), Some(cookie)) => list.OnNavigate(cookie, &at),
                (Some(at), None) => enter(&list, &entry, window, &at).map(|new| cookie = Some(new)),
                (None, Some(old)) => {
                    cookie = None;
                    list.Revoke(old)
                }
                (None, None) => Ok(()),
            };
            if let Err(error) = done {
                log::warn!("the list of shell windows: {error}");
            }
        }
        if let Some(cookie) = cookie {
            let _ = list.Revoke(cookie);
        }
        let _ = CoDisconnectObject(&entry, None);
    }
    Ok(())
}

/// Enters the window with its folder already known: whoever waits for the folder looks once, at
/// the moment the window appears in the list.
fn enter(list: &IShellWindows, entry: &IWebBrowserApp, window: HWND, at: &VARIANT) -> windows::core::Result<i32> {
    // SAFETY: values that outlive the calls.
    unsafe {
        // The list knows a window that is still to come by the thread it will be on.
        let thread = GetWindowThreadProcessId(window, None);
        list.RegisterPending(thread as i32, at, &VARIANT::default(), SWC_BROWSER)?;
        let cookie = list.Register(entry, window.0 as i32, SWC_BROWSER)?;
        list.OnNavigate(cookie, at)?;
        Ok(cookie)
    }
}

/// The window as others see it: a folder window with a view that selects.
#[implement(IWebBrowserApp, IServiceProvider, IShellView)]
struct Entry {
    window: HWND,
    place: Place,
    show: Box<dyn Fn(Asked)>,
}

impl IServiceProvider_Impl for Entry_Impl {
    fn QueryService(&self, service: *const GUID, iid: *const GUID, out: *mut *mut c_void) -> windows::core::Result<()> {
        // SAFETY: the caller's GUIDs; what it asks for is checked by `query`.
        unsafe {
            if [IFolderView::IID, IShellView::IID, SID_STopLevelBrowser].contains(&*service) {
                let own: IUnknown = self.to_interface::<IShellView>().cast()?;
                return own.query(iid, out).ok();
            }
        }
        Err(E_NOINTERFACE.into())
    }
}

impl IShellView_Impl for Entry_Impl {
    fn SelectItem(&self, item: *const ITEMIDLIST, flags: u32) -> windows::core::Result<()> {
        if flags & SVSI_SELECT.0 as u32 == 0 || item.is_null() {
            return Ok(());
        }
        let path = match &*self.place.lock().unwrap_or_else(PoisonError::into_inner) {
            Some(folder) => folder.item(item).map_err(|_| E_FAIL)?,
            None => return Err(E_FAIL.into()),
        };
        (self.show)((path, flags & SVSI_DESELECTOTHERS.0 as u32 == 0));
        Ok(())
    }
    fn Refresh(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn TranslateAccelerator(&self, _: *const MSG) -> HRESULT {
        S_FALSE
    }
    fn EnableModeless(&self, _: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
    fn UIActivate(&self, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn CreateViewWindow(&self, _: Ref<IShellView>, _: *const FOLDERSETTINGS, _: Ref<IShellBrowser>, _: *const RECT) -> windows::core::Result<HWND> {
        no()
    }
    fn DestroyViewWindow(&self) -> windows::core::Result<()> {
        no()
    }
    fn GetCurrentInfo(&self) -> windows::core::Result<FOLDERSETTINGS> {
        no()
    }
    fn AddPropertySheetPages(&self, _: u32, _: LPFNSVADDPROPSHEETPAGE, _: LPARAM) -> windows::core::Result<()> {
        no()
    }
    fn SaveViewState(&self) -> windows::core::Result<()> {
        Ok(())
    }
    fn GetItemObject(&self, _: &_SVGIO, _: *const GUID, _: *mut *mut c_void) -> windows::core::Result<()> {
        no()
    }
}

impl IOleWindow_Impl for Entry_Impl {
    fn GetWindow(&self) -> windows::core::Result<HWND> {
        Ok(self.window)
    }
    fn ContextSensitiveHelp(&self, _: BOOL) -> windows::core::Result<()> {
        no()
    }
}

fn no<T>() -> windows::core::Result<T> {
    Err(E_NOTIMPL.into())
}

/// Scripts that go through the list by name find nothing here.
impl IDispatch_Impl for Entry_Impl {
    fn GetTypeInfoCount(&self) -> windows::core::Result<u32> {
        Ok(0)
    }
    fn GetTypeInfo(&self, _: u32, _: u32) -> windows::core::Result<ITypeInfo> {
        no()
    }
    fn GetIDsOfNames(&self, _: *const GUID, _: *const PCWSTR, _: u32, _: u32, _: *mut i32) -> windows::core::Result<()> {
        Err(DISP_E_UNKNOWNNAME.into())
    }
    fn Invoke(&self, _: i32, _: *const GUID, _: u32, _: DISPATCH_FLAGS, _: *const DISPPARAMS, _: *mut VARIANT, _: *mut EXCEPINFO, _: *mut u32) -> windows::core::Result<()> {
        Err(DISP_E_MEMBERNOTFOUND.into())
    }
}

/// Answers "not here" for the parts of a browser window nobody asks a folder window for.
macro_rules! not_here {
    ($($name:ident($($arg:ty),*) $(-> $out:ty)?;)*) => {
        $(fn $name(&self $(, _: $arg)*) -> windows::core::Result<not_here!(@ $($out)?)> { no() })*
    };
    (@) => { () };
    (@ $out:ty) => { $out };
}

impl IWebBrowser_Impl for Entry_Impl {
    fn Document(&self) -> windows::core::Result<IDispatch> {
        self.to_interface::<IWebBrowserApp>().cast()
    }
    fn LocationName(&self) -> windows::core::Result<BSTR> {
        Ok(BSTR::new())
    }
    fn LocationURL(&self) -> windows::core::Result<BSTR> {
        Ok(BSTR::new())
    }
    fn Busy(&self) -> windows::core::Result<VARIANT_BOOL> {
        Ok(VARIANT_FALSE)
    }
    not_here! {
        GoBack(); GoForward(); GoHome(); GoSearch(); Refresh(); Refresh2(*const VARIANT); Stop();
        Navigate(&BSTR, *const VARIANT, *const VARIANT, *const VARIANT, *const VARIANT);
        Application() -> IDispatch; Parent() -> IDispatch; Container() -> IDispatch;
        TopLevelContainer() -> VARIANT_BOOL; Type() -> BSTR;
        Left() -> i32; SetLeft(i32); Top() -> i32; SetTop(i32);
        Width() -> i32; SetWidth(i32); Height() -> i32; SetHeight(i32);
    }
}

impl IWebBrowserApp_Impl for Entry_Impl {
    fn HWND(&self) -> windows::core::Result<SHANDLE_PTR> {
        Ok(SHANDLE_PTR(self.window.0 as isize))
    }
    fn Name(&self) -> windows::core::Result<BSTR> {
        Ok("Glaze Files".into())
    }
    fn Visible(&self) -> windows::core::Result<VARIANT_BOOL> {
        Ok(VARIANT_TRUE)
    }
    not_here! {
        Quit(); ClientToWindow(*mut i32, *mut i32); PutProperty(&BSTR, &VARIANT); GetProperty(&BSTR) -> VARIANT;
        FullName() -> BSTR; Path() -> BSTR; SetVisible(VARIANT_BOOL);
        StatusBar() -> VARIANT_BOOL; SetStatusBar(VARIANT_BOOL); StatusText() -> BSTR; SetStatusText(&BSTR);
        ToolBar() -> i32; SetToolBar(i32); MenuBar() -> VARIANT_BOOL; SetMenuBar(VARIANT_BOOL);
        FullScreen() -> VARIANT_BOOL; SetFullScreen(VARIANT_BOOL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `SHOpenFolderAndSelectItems` asks of a window it found, without the list.
    #[test]
    fn another_program_gets_from_the_window_to_its_view_and_selects_there() {
        let _apartment = crate::shell::Apartment::new().unwrap();
        let folder = std::env::temp_dir();
        let file = folder.join(format!("glaze-listed-{}.txt", std::process::id()));
        std::fs::write(&file, "x").unwrap();
        let place: Place = Arc::new(Mutex::new(Some(Id::of(&folder.to_string_lossy()).unwrap())));
        let (send, asked) = channel();
        let show = Box::new(move |item| send.send(item).unwrap());
        let window: IWebBrowserApp = Entry { window: HWND(7 as _), place, show }.into();
        let id = Id::of(&file.to_string_lossy()).unwrap();
        // SAFETY: the calls Windows makes, in this apartment; `child` points into `id`.
        unsafe {
            assert_eq!(window.HWND().unwrap().0, 7);
            let services: IServiceProvider = window.Document().unwrap().cast().unwrap();
            let view: IShellView = services.QueryService(&IFolderView::IID).unwrap();
            let child = ILFindLastID(id.0);
            view.SelectItem(child, 0x1D).unwrap();
            view.SelectItem(child, SVSI_SELECT.0 as u32).unwrap();
        }
        std::fs::remove_file(&file).unwrap();
        let asked: Vec<Asked> = asked.try_iter().collect();
        assert_eq!(asked.iter().map(|a| a.1).collect::<Vec<_>>(), [false, true]);
        assert!(asked.iter().all(|a| a.0.ends_with(&*file.file_name().unwrap().to_string_lossy())));
    }
}
