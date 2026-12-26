//! StartupApproved values refer to registration names, including the extension of shortcuts.
use anyhow::{Context, Result, ensure};
use glaze_desktop::{startup_apps, startup_programs};
use std::path::Path;
use windows::{
    Win32::{
        Storage::FileSystem::*,
        System::{Com::*, Registry::*, SystemInformation::GetSystemTimeAsFileTime},
        UI::Shell::*,
    },
    core::{HSTRING, Interface, w},
};

/// What [`Startup::source`] is for Store apps. Their location is their AppUserModelID.
pub const STORE: &str = "Store app";

#[derive(Clone)]
pub struct Startup {
    pub name: String,
    pub publisher: String,
    pub added: String,
    pub image: Option<String>,
    pub location: String,
    pub common: bool,
    pub source: &'static str,
    pub enabled: Option<bool>,
}
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: only owned handles, never a predefined root.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}
impl Startup {
    fn state(&self) -> Option<bool> {
        startup_programs::enabled(self.common, self.source, &self.name)
    }
    pub fn toggle(&self) -> Result<()> {
        let enabled = self.enabled.context("Windows manages this item")?;
        if self.source == STORE {
            let app = startup_apps::list()?
                .into_iter()
                .find(|app| app.id == self.location && app.name == self.name)
                .filter(|app| app.enabled() == self.enabled)
                .context("Startup state changed. Refresh and try again.")?;
            return app.enable(!enabled);
        }
        if self.source == "Scheduled task" {
            // SAFETY: local scheduler, recheck state and trigger before changing the registration.
            unsafe {
                let job = scheduler()?.GetTask(&self.location.as_str().into())?;
                let current = scheduled(job.clone())?;
                ensure!(
                    current.enabled == self.enabled
                        && current.image == self.image
                        && current.added == self.added,
                    "Registration changed. Refresh first."
                );
                job.SetEnabled((!enabled).into())?;
            }
            return Ok(());
        }
        ensure!(
            self.state() == self.enabled,
            "Startup state changed. Refresh and try again."
        );
        let mut key = HKEY::default();
        // SAFETY: only StartupApproved for this registration. Never edit the command itself.
        unsafe {
            RegCreateKeyExW(
                startup_programs::hive(self.common),
                &startup_programs::states(self.source),
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
            .ok()
            .context("Run Task Manager as administrator to change startup for all users.")?;
            let key = Key(key);
            let mut data = [0; 12];
            data[0] = if enabled { 3 } else { 2 };
            if enabled {
                data[4..].copy_from_slice(
                    &crate::sample::ticks(GetSystemTimeAsFileTime()).to_le_bytes(),
                );
            }
            RegSetValueExW(
                key.0,
                &HSTRING::from(&self.name),
                None,
                REG_BINARY,
                Some(&data),
            )
            .ok()?;
        }
        ensure!(
            self.state() == Some(!enabled),
            "Windows did not save the change"
        );
        Ok(())
    }
}

fn target(location: &str) -> Option<String> {
    let s = location.trim();
    if s.to_lowercase().ends_with(".lnk") {
        // SAFETY: resolve the stored local path without invoking the shortcut.
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let file: IPersistFile = link.cast().ok()?;
            file.Load(&HSTRING::from(s), STGM_READ).ok()?;
            let mut path = [0u16; 2048];
            link.GetPath(&mut path, std::ptr::null_mut(), 0).ok()?;
            return Some(String::from_utf16_lossy(
                &path[..path.iter().position(|c| *c == 0)?],
            ));
        }
    }
    if let Some(s) = s.strip_prefix('"') {
        return Some(s.split_once('"')?.0.into());
    }
    Some(s[..s.to_ascii_lowercase().find(".exe")? + 4].into())
}
pub fn publisher(location: &str) -> Option<String> {
    version_text(&target(location)?, "CompanyName")
}
/// What a program calls itself ("Microsoft Edge" for `msedge.exe`).
pub fn program_name(path: &str) -> Option<String> {
    version_text(path, "FileDescription").map(|name| name.trim().to_owned()).filter(|name| !name.is_empty())
}
/// One of the texts in a program's version information.
fn version_text(path: &str, what: &str) -> Option<String> {
    if path.as_bytes().get(1) != Some(&b':') || !Path::new(path).is_absolute() {
        return None;
    }
    let file = HSTRING::from(path);
    // SAFETY: version resource and translation pointers remain in this owned buffer.
    unsafe {
        let len = GetFileVersionInfoSizeW(&file, None);
        if len == 0 || len > 4 << 20 {
            return None;
        }
        let mut bytes = vec![0u8; len as usize];
        GetFileVersionInfoW(&file, None, len, bytes.as_mut_ptr().cast()).ok()?;
        let mut ptr = std::ptr::null_mut();
        let mut n = 0;
        if !VerQueryValueW(
            bytes.as_ptr().cast(),
            w!(r"\VarFileInfo\Translation"),
            &mut ptr,
            &mut n,
        )
        .as_bool()
            || n < 4
        {
            return None;
        }
        let [lang, page] = ptr.cast::<[u16; 2]>().read_unaligned();
        let key = HSTRING::from(format!(r"\StringFileInfo\{lang:04x}{page:04x}\{what}"));
        if VerQueryValueW(bytes.as_ptr().cast(), &key, &mut ptr, &mut n).as_bool() && n > 1 {
            return Some(String::from_utf16_lossy(std::slice::from_raw_parts(
                ptr.cast::<u16>(),
                n as usize - 1,
            )));
        }
    }
    None
}

pub fn list() -> Result<Vec<Startup>> {
    let mut rows = Vec::new();
    // SAFETY: called on a dedicated inventory worker.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
    }
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: balances successful initialization on this thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
    let _com = Com;
    for program in startup_programs::list()? {
        let location = program.command.clone();
        rows.push(Startup {
            added: if program.source == "StartupFolder" {
                std::fs::metadata(&location)
                    .and_then(|m| m.created())
                    .map(|at| glaze_app::when::date(&glaze_app::when::local(at)))
                    .unwrap_or_default()
            } else {
                String::new()
            },
            image: target(&location),
            publisher: publisher(&location).unwrap_or_else(|| "—".into()),
            enabled: program.enabled(),
            location,
            name: program.name,
            common: program.common,
            source: program.source,
        });
    }
    match startup_apps::list() {
        Ok(apps) => rows.extend(apps.into_iter().map(|app| Startup {
            added: String::new(),
            image: app.program.as_ref().map(|program| program.display().to_string()),
            enabled: app.enabled(),
            location: app.id,
            name: app.name,
            publisher: app.publisher,
            common: false,
            source: STORE,
        })),
        Err(error) => log::warn!("Store apps that start with Windows: {error:#}"),
    }
    if let Ok(root) = scheduler() {
        let mut folders = vec![root];
        // SAFETY: on the inventory worker's COM apartment, one-based local collections.
        unsafe {
            while let Some(folder) = folders.pop() {
                if let Ok(sub) = folder.GetFolders(0) {
                    for i in 1..=sub.Count().unwrap_or(0) {
                        if let Ok(child) = sub.get_Item(&i.into()) {
                            folders.push(child);
                        }
                    }
                }
                // Outside Windows' own folders hidden ones count too: Glaze's is one of them, and
                // anything else that starts without showing itself is worth knowing about.
                let own = folder.Path().is_ok_and(|path| path.to_string().starts_with(r"\Microsoft"));
                if let Ok(jobs) = folder.GetTasks(if own { 0 } else { TASK_ENUM_HIDDEN.0 }) {
                    for i in 1..=jobs.Count().unwrap_or(0) {
                        if let Ok(job) = jobs.get_Item(&i.into())
                            && let Ok(item) = scheduled(job)
                        {
                            rows.push(item)
                        }
                    }
                }
            }
        }
    }
    Ok(rows)
}

#[test]
fn live_registrations_are_read_only() -> Result<()> {
    let rows = list()?;
    println!(
        "{} registrations, {} known publishers",
        rows.len(),
        rows.iter().filter(|r| r.publisher != "—").count()
    );
    Ok(())
}

use windows::Win32::System::TaskScheduler::*;
fn scheduler() -> Result<ITaskFolder> {
    // SAFETY: default variants select only the local machine and calling user.
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let empty = Default::default();
        service.Connect(&empty, &empty, &empty, &empty)?;
        Ok(service.GetFolder(&r"\".into())?)
    }
}
fn scheduled(job: IRegisteredTask) -> Result<Startup> {
    // SAFETY: each returned interface and BSTR is owned by this worker.
    unsafe {
        let def = job.Definition()?;
        let triggers = def.Triggers()?;
        let mut count = 0;
        triggers.Count(&mut count)?;
        ensure!(
            (1..=count).any(|i| {
                let mut kind = TASK_TRIGGER_TYPE2::default();
                triggers.get_Item(i).and_then(|t| t.Type(&mut kind)).is_ok()
                    && matches!(kind, TASK_TRIGGER_LOGON | TASK_TRIGGER_BOOT)
            }),
            "No startup trigger"
        );
        let registration = def.RegistrationInfo()?;
        let mut date = Default::default();
        let _ = registration.Date(&mut date);
        let image = def
            .Actions()?
            .get_Item(1)?
            .cast::<IExecAction>()
            .ok()
            .and_then(|exec| {
                let mut path = Default::default();
                exec.Path(&mut path).ok()?;
                Some(path.to_string())
            });
        let mut author = Default::default();
        let _ = registration.Author(&mut author);
        Ok(Startup {
            name: job.Name()?.to_string(),
            publisher: image
                .as_deref()
                .and_then(publisher)
                .unwrap_or_else(|| author.to_string()),
            added: date.to_string().chars().take(10).collect(),
            image,
            location: job.Path()?.to_string(),
            source: "Scheduled task",
            common: true,
            enabled: Some(job.Enabled()?.as_bool()),
        })
    }
}
