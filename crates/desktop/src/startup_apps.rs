//! Store apps that start with Windows. Windows keeps them apart from the `Run` keys and lets an app
//! see only its own; this is how Explorer starts them and Task Manager lists them. None of it is
//! documented. A version of Windows that has other interfaces doesn't know these ids: then there is
//! an error, and nothing happens.

#![allow(non_snake_case)]

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Storage::Packaging::Appx::GetPackagePathByFullName;
use windows::Win32::System::WinRT::{RoActivateInstance, RoGetActivationFactory};
use windows::core::{HRESULT, HSTRING, IInspectable, IUnknown, IUnknown_Vtbl, Interface, PWSTR, h, interface};
use windows_collections::IVectorView;
use windows_future::{AsyncStatus, IAsyncOperation};

// The first three of each are those of every WinRT object, and never called here.

#[interface("9a3392ce-bb67-4d5d-a130-59b6ca9ee5a3")]
unsafe trait IEntries: IUnknown {
    fn GetIids(&self) -> HRESULT;
    fn GetRuntimeClassName(&self) -> HRESULT;
    fn GetTrustLevel(&self) -> HRESULT;
    fn All(&self, found: *mut *mut c_void) -> HRESULT;
}

#[interface("22aa83c0-1615-4f47-aaee-a63a926da3af")]
unsafe trait IEntry: IUnknown {
    fn GetIids(&self) -> HRESULT;
    fn GetRuntimeClassName(&self) -> HRESULT;
    fn GetTrustLevel(&self) -> HRESULT;
    fn SetState(&self, state: i32, operation: *mut *mut c_void) -> HRESULT;
    fn LastDisabled(&self, at: *mut i64) -> HRESULT;
    fn DisplayName(&self, text: *mut HSTRING) -> HRESULT;
    fn Publisher(&self, text: *mut HSTRING) -> HRESULT;
    fn IdInPackage(&self, text: *mut HSTRING) -> HRESULT;
    fn AppId(&self, text: *mut HSTRING) -> HRESULT;
    fn Program(&self, text: *mut HSTRING) -> HRESULT;
    fn PackageFamily(&self, text: *mut HSTRING) -> HRESULT;
    fn Package(&self, text: *mut HSTRING) -> HRESULT;
    fn Logo(&self, text: *mut HSTRING) -> HRESULT;
    fn State(&self, state: *mut i32) -> HRESULT;
}

#[interface("104ba70f-4eed-4a8e-a5b5-cf4a5b86c218")]
unsafe trait IStarter: IUnknown {
    fn GetIids(&self) -> HRESULT;
    fn GetRuntimeClassName(&self) -> HRESULT;
    fn GetTrustLevel(&self) -> HRESULT;
    fn Start(&self, entry: *mut c_void, process: *mut u32) -> HRESULT;
}

/// `Windows.ApplicationModel.StartupTaskState`. 0 is off as the app came, 3 and 4 an organization's.
const OFF: i32 = 1;
const ON: i32 = 2;
const ALWAYS: i32 = 4;

/// One entry of an app. An app can have several.
pub struct App {
    pub name: String,
    pub publisher: String,
    /// Its AppUserModelID.
    pub id: String,
    pub program: Option<PathBuf>,
    state: i32,
    entry: IEntry,
}

impl App {
    /// `None` when an organization decides.
    pub fn enabled(&self) -> Option<bool> {
        match self.state {
            ON => Some(true),
            0 | OFF => Some(false),
            _ => None,
        }
    }
    pub fn starts(&self) -> bool {
        matches!(self.state, ON | ALWAYS)
    }
    pub fn enable(&self, on: bool) -> Result<()> {
        let wanted = if on { ON } else { OFF };
        let mut operation = std::ptr::null_mut();
        let mut now = 0;
        // SAFETY: Windows' own object; the operation is owned from here on, and only its progress,
        // which is the same for every kind of answer, is asked for.
        unsafe {
            self.entry.SetState(wanted, &mut operation).ok()?;
            finish(&IAsyncOperation::<IInspectable>::from_raw(operation))?;
            self.entry.State(&mut now).ok()?;
        }
        ensure!(now == wanted, "Windows did not save the change");
        Ok(())
    }
    /// Starts it as at sign-in: the app knows that nobody clicked it.
    pub fn start(&self) -> Result<()> {
        let mut process = 0;
        // SAFETY: objects of Windows' own, alive through the call.
        unsafe {
            let starter = RoActivateInstance(h!("Windows.ApplicationModel.Internal.StartupTaskActivator"))?;
            starter.cast::<IStarter>()?.Start(self.entry.as_raw(), &mut process).ok()?;
        }
        Ok(())
    }
}

/// All of them, also those that are off. The thread has COM.
pub fn list() -> Result<Vec<App>> {
    let mut operation = std::ptr::null_mut();
    // SAFETY: the operation is owned from here on. Its answer is a list of objects; what they are
    // more than that is asked of each.
    let found = unsafe {
        let entries: IEntries = RoGetActivationFactory(h!("Windows.ApplicationModel.Internal.StartupTaskInternal"))
            .context("Windows' list of Store apps that start with it")?;
        entries.All(&mut operation).ok()?;
        let operation = IAsyncOperation::<IVectorView<IInspectable>>::from_raw(operation);
        finish(&operation)?;
        operation.GetResults()?
    };
    (0..found.Size()?).map(|i| read(found.GetAt(i)?.cast()?)).collect()
}

fn read(entry: IEntry) -> Result<App> {
    let mut state = 0;
    // SAFETY: Windows writes a string or a number it hands over.
    unsafe {
        entry.State(&mut state).ok()?;
        let text = |read: unsafe fn(&IEntry, *mut HSTRING) -> HRESULT| -> Result<String> {
            let mut text = HSTRING::new();
            read(&entry, &mut text).ok()?;
            Ok(text.to_string())
        };
        let program = text(IEntry::Program)?;
        Ok(App {
            name: text(IEntry::DisplayName)?,
            publisher: text(IEntry::Publisher)?,
            id: text(IEntry::AppId)?,
            program: folder(&text(IEntry::Package)?).map(|folder| folder.join(program)),
            state,
            entry,
        })
    }
}

/// Where a package is installed.
fn folder(package: &str) -> Option<PathBuf> {
    let mut text = [0u16; 1024];
    let mut len = text.len() as u32;
    // SAFETY: a buffer of the length given.
    let code = unsafe { GetPackagePathByFullName(&HSTRING::from(package), &mut len, Some(PWSTR(text.as_mut_ptr()))) };
    (code == ERROR_SUCCESS).then(|| Path::new(&String::from_utf16_lossy(&text[..len.saturating_sub(1) as usize])).to_owned())
}

/// Waits without the operation's own event, whose id would depend on the type of the answer.
fn finish<T: windows::core::RuntimeType + 'static>(operation: &IAsyncOperation<T>) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(10);
    while operation.Status()? == AsyncStatus::Started {
        ensure!(Instant::now() < until, "Windows takes too long");
        std::thread::sleep(Duration::from_millis(5));
    }
    operation.ErrorCode()?.ok()?;
    Ok(())
}

#[test]
fn every_entry_has_a_name_an_id_and_a_program() -> Result<()> {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    // SAFETY: COM of the test's thread.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    for app in list()? {
        assert!(!app.name.is_empty() && app.id.contains('!'), "{} {}", app.name, app.id);
        assert!(app.program.is_some_and(|program| program.is_file()), "{}", app.id);
        assert!((0..=4).contains(&app.state));
    }
    Ok(())
}
