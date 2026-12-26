//! Shell names, namespace enumeration and image extraction. All slow shell calls run on STAs
//! owned by the browser's workers, never on the drawing thread.
use crate::{model::Entry, trash};
use anyhow::{Context, Result, ensure};
use glaze_ui::Image;
use std::{collections::HashSet, path::Path, sync::Arc};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        Storage::FileSystem::*,
        System::{Com::*, Registry::*, SystemServices::*, Time::*},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCWSTR, PWSTR},
};

pub struct Apartment;
impl Apartment {
    pub fn new() -> Result<Self> {
        // SAFETY: each browser worker owns its STA from creation through destruction.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: this guard balances the successful CoInitializeEx on its creating worker thread.
        unsafe { CoUninitialize() };
    }
}

pub fn item(path: &str) -> Result<IShellItem> {
    // Win32 filesystem calls accept '/', but shell parsing names require Windows separators.
    let path = path.replace('/', "\\");
    // SAFETY: terminated parsing name; caller has initialized COM.
    Ok(unsafe { SHCreateItemFromParsingName(&HSTRING::from(path), None) }?)
}

pub fn text(value: PWSTR) -> Result<String> {
    // SAFETY: shell getters return task-allocated terminated strings, released exactly once.
    let result = unsafe { value.to_string() };
    // SAFETY: the shell allocated this string with the task allocator; it is released exactly once.
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    Ok(result?)
}

pub fn display(item: &IShellItem, format: SIGDN) -> Result<String> {
    // SAFETY: the live shell item returns a task-allocated string, released by text().
    text(unsafe { item.GetDisplayName(format) }?)
}

#[derive(Debug, Clone)]
pub struct Location {
    pub path: String,
    pub name: String,
    pub parent: Option<String>,
    pub filesystem: bool,
}
impl Location {
    pub fn is_this_pc(&self) -> bool {
        is_this_pc(&self.path)
    }

    pub fn in_archive(&self) -> bool {
        !self.filesystem && crate::archive::virtual_path(&self.path)
    }

    // Portable devices are virtual descendants of This PC. The shell provider
    // decides whether a particular device folder can receive a copy.
    pub fn accepts_files(&self) -> bool {
        self.filesystem || self.path.starts_with(r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\")
    }

    /// Where a drop on the open folder goes. On the Recycle Bin it deletes.
    pub fn drop_path(&self) -> Option<String> {
        (self.accepts_files() || trash::is(&self.path)).then(|| self.path.clone())
    }
}

pub fn is_this_pc(path: &str) -> bool {
    path.eq_ignore_ascii_case("shell:MyComputerFolder")
        || path.eq_ignore_ascii_case("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}")
}

pub fn drive_root(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() == 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

/// May wait on media or a remote server. Call only on a dedicated background worker.
pub fn drive_space(path: &str) -> Option<crate::model::DriveSpace> {
    use windows::Win32::{
        Storage::FileSystem::GetDiskFreeSpaceExW,
        System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetThreadErrorMode},
    };
    let (mut free, mut total) = (0, 0);
    // SAFETY: this worker owns its error mode; all output locals and the terminated path
    // outlive the call. Missing media must never open a system error dialog.
    let result = unsafe {
        let _ = SetThreadErrorMode(SEM_FAILCRITICALERRORS, None);
        GetDiskFreeSpaceExW(
            &HSTRING::from(path),
            Some(&mut free),
            Some(&mut total),
            None,
        )
    };
    result
        .ok()
        .map(|()| crate::model::DriveSpace { free, total })
}

pub fn zip(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
}

pub fn resolve(path: &str, base: Option<&str>) -> Result<Location> {
    let path = path.trim().trim_matches('"');
    let path = if !path.starts_with("shell:")
        && !path.starts_with("::")
        && Path::new(path).is_relative()
    {
        base.filter(|b| Path::new(b).is_absolute())
            .map(|b| Path::new(b).join(path).to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_owned())
    } else {
        path.to_owned()
    };
    let file = Path::new(&path);
    if file.is_absolute() && crate::archive::source(file).is_some() {
        return Ok(Location {
            name: file.file_name().context("Missing archive name")?.to_string_lossy().into_owned(),
            parent: file.parent().map(|p| p.to_string_lossy().into_owned()),
            path, filesystem: false,
        });
    }
    let shell = item(&path)?;
    // SAFETY: the live shell item is queried for attributes on its initialized COM apartment.
    let attrs = unsafe { shell.GetAttributes(SFGAO_FOLDER | SFGAO_FILESYSTEM) }?;
    ensure!(
        attrs.contains(SFGAO_FOLDER),
        "This location is not a folder"
    );
    // Windows advertises compressed folders as both files and folders.
    // Bind their shell enumerator instead of asking FindFirstFile for zip\*.
    let filesystem = attrs.contains(SFGAO_FILESYSTEM) && !(zip(&path) && Path::new(&path).is_file());
    Ok(Location {
        path: display(
            &shell,
            if filesystem {
                SIGDN_FILESYSPATH
            } else {
                SIGDN_DESKTOPABSOLUTEPARSING
            },
        )?,
        name: display(&shell, SIGDN_NORMALDISPLAY)?,
        // SAFETY: the live shell item returns an owned interface; no borrowed PIDL escapes.
        parent: unsafe { shell.GetParent() }
            .ok()
            .and_then(|p| display(&p, SIGDN_DESKTOPABSOLUTEPARSING).ok()),
        filesystem,
    })
}

/// Changes Windows' "Hidden items" setting, for Explorer too.
pub fn show_hidden(on: bool) {
    // The first bit of the first field is `fShowAllObjects`.
    let mut state = SHELLSTATEA {
        _bitfield1: on as i32,
        ..Default::default()
    };
    // SAFETY: a complete local structure, of which the mask selects one setting.
    unsafe { SHGetSetSettings(Some(&mut state), SSF_SHOWALLOBJECTS, true) };
}

/// Explorer's hidden/protected-file preferences. Query once per enumeration, never per row.
pub fn hidden_settings() -> (bool, bool) {
    let read = |name: PCWSTR| {
        let mut value = 0u32;
        let mut size = 4;
        // SAFETY: read-only DWORD query into a correctly sized local.
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                windows::core::w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced"),
                name,
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut value).cast()),
                Some(&mut size),
            )
        }
        .is_ok()
        .then_some(value)
    };
    (
        read(windows::core::w!("Hidden")) == Some(1),
        read(windows::core::w!("ShowSuperHidden")) == Some(1),
    )
}

fn from_find(parent: &str, data: &WIN32_FIND_DATAW) -> Entry {
    let end = data
        .cFileName
        .iter()
        .position(|c| *c == 0)
        .unwrap_or(data.cFileName.len());
    let name = String::from_utf16_lossy(&data.cFileName[..end]);
    let directory = data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
    let kind = if directory {
        "Folder".into()
    } else {
        Path::new(&name)
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| format!("{} file", s.to_uppercase()))
            .unwrap_or_else(|| "File".into())
    };
    Entry {
        path: Path::new(parent).join(&name).to_string_lossy().into_owned(),
        name,
        directory,
        size: (!directory).then_some(crate::model::Size::Exact(
            (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow),
        )),
        modified: (u64::from(data.ftLastWriteTime.dwHighDateTime) << 32)
            | u64::from(data.ftLastWriteTime.dwLowDateTime),
        kind,
        hidden: data.dwFileAttributes & FILE_ATTRIBUTE_HIDDEN.0 != 0,
        from: None,
    }
}

struct Find(HANDLE);
impl Drop for Find {
    fn drop(&mut self) {
        // SAFETY: this guard owns a successful find handle and closes it once.
        let _ = unsafe { FindClose(self.0) };
    }
}

/// First page is delivered immediately; the rest is collected without opening each child.
pub fn enumerate(
    location: &Location,
    cancelled: impl Fn() -> bool,
    first: impl Fn(&[Entry]),
) -> Result<Vec<Entry>> {
    if trash::is(&location.path) {
        return trash::entries(cancelled, first);
    }
    if !location.filesystem && let Some(source) = crate::archive::source(Path::new(&location.path)) {
        return crate::archive::browse(source, Path::new(&location.path));
    }
    let (hidden, protected) = hidden_settings();
    let mut entries = Vec::new();
    // Publish small slow listings promptly, then grow the page geometrically so
    // sorting and copying a large directory remains bounded.
    let mut next = 128;
    let mut last = std::time::Instant::now();
    let mut publish = |entries: &[Entry]| {
        if entries.len() >= next || (entries.len() < 4096 && last.elapsed().as_millis() >= 120) {
            first(entries);
            next = (entries.len() * 2).max(128);
            last = std::time::Instant::now();
        }
    };
    if location.filesystem {
        let pattern = Path::new(&location.path).join("*");
        let mut data = WIN32_FIND_DATAW::default();
        // SAFETY: valid search pattern and writable find-data, handle closed by Find.
        let found = unsafe {
            FindFirstFileExW(
                &HSTRING::from(pattern.as_os_str()),
                FindExInfoBasic,
                (&raw mut data).cast(),
                FindExSearchNameMatch,
                None,
                FIND_FIRST_EX_LARGE_FETCH,
            )
        };
        let found = match found {
            Ok(found) => Find(found),
            Err(error) if error.code() == ERROR_FILE_NOT_FOUND.to_hresult() => return Ok(entries),
            Err(error) => return Err(error.into()),
        };
        loop {
            if cancelled() {
                return Ok(Vec::new());
            }
            let attr = data.dwFileAttributes;
            if (hidden || attr & FILE_ATTRIBUTE_HIDDEN.0 == 0)
                && (protected || attr & FILE_ATTRIBUTE_SYSTEM.0 == 0)
            {
                let entry = from_find(&location.path, &data);
                if entry.name != "." && entry.name != ".." {
                    entries.push(entry);
                    publish(&entries);
                }
            }
            // SAFETY: the find guard is live and data is a correctly sized writable WIN32_FIND_DATAW.
            if let Err(error) = unsafe { FindNextFileW(found.0, &mut data) } {
                if error.code() != ERROR_NO_MORE_FILES.to_hresult() {
                    return Err(error.into());
                }
                break;
            }
        }
    } else {
        let folder = item(&location.path)?;
        // SAFETY: the live namespace item is bound on the enumerating worker STA.
        let enumerator: IEnumShellItems = unsafe { folder.BindToHandler(None, &BHID_EnumItems) }?;
        loop {
            if cancelled() {
                return Ok(Vec::new());
            }
            let mut chunk = [None];
            let mut fetched = 0;
            // SAFETY: the one-element output array and fetched-count local stay writable through the call.
            unsafe { enumerator.Next(&mut chunk, Some(&mut fetched)) }?;
            if fetched == 0 {
                break;
            }
            let shell = chunk[0].take().context("empty shell item")?;
            // SAFETY: this live enumerated item is queried on the same worker STA.
            let attrs = unsafe { shell.GetAttributes(SFGAO_FOLDER | SFGAO_HIDDEN | SFGAO_SYSTEM) }
                .unwrap_or_default();
            if (!hidden && attrs.contains(SFGAO_HIDDEN))
                || (!protected && attrs.contains(SFGAO_SYSTEM))
            {
                continue;
            }
            let (Ok(path), Ok(name)) = (display(&shell, SIGDN_DESKTOPABSOLUTEPARSING),
                display(&shell, SIGDN_NORMALDISPLAY)) else {
                // A device can disconnect during enumeration.
                continue;
            };
            entries.push(Entry {
                path,
                name,
                directory: attrs.contains(SFGAO_FOLDER),
                size: None,
                modified: 0,
                kind: if attrs.contains(SFGAO_FOLDER) {
                    "Folder"
                } else {
                    "Shell item"
                }
                .into(),
                hidden: attrs.contains(SFGAO_HIDDEN),
                from: None,
            });
            publish(&entries);
        }
    }
    Ok(entries)
}

#[derive(Debug, Clone)]
pub struct Decoration {
    pub name: String,
    pub kind: String,
    pub image: Option<Arc<Image>>,
}

pub fn decorate(path: &str, size: i32, thumbnail: bool) -> Result<Decoration> {
    if path == crate::app::picker::PICTURE {
        return Ok(Decoration {
            name: "Copied picture".into(),
            kind: "PNG".into(),
            image: Some(crate::app::picker::thumbnail(size as u32)?),
        });
    }
    let shell = item(path)?;
    let name = display(&shell, SIGDN_NORMALDISPLAY)?;
    let mut info = SHFILEINFOW::default();
    // SAFETY: only name/type fields are requested, no HICON to leak.
    unsafe {
        SHGetFileInfoW(
            &HSTRING::from(path),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_TYPENAME,
        );
    }
    let end = info
        .szTypeName
        .iter()
        .position(|c| *c == 0)
        .unwrap_or(info.szTypeName.len());
    let kind = String::from_utf16_lossy(&info.szTypeName[..end]);
    let image = (|| -> Result<Image> {
        let factory: IShellItemImageFactory = windows::core::Interface::cast(&shell)?;
        // SAFETY: the live image factory returns an owned HBITMAP for the requested bounded size.
        let bitmap = unsafe {
            factory.GetImage(
                SIZE { cx: size, cy: size },
                if thumbnail {
                    SIIGBF_RESIZETOFIT
                } else {
                    SIIGBF_ICONONLY
                },
            )
        }?;
        let result = bitmap_image(bitmap);
        // SAFETY: the bitmap returned by GetImage is owned here and deleted after its pixels are copied.
        unsafe {
            let _ = DeleteObject(bitmap.into());
        }
        result
    })()
    .ok()
    .map(Arc::new);
    Ok(Decoration { name, kind, image })
}

fn bitmap_image(bitmap: HBITMAP) -> Result<Image> {
    let mut object = BITMAP::default();
    // SAFETY: bitmap from the shell and correctly sized BITMAP output.
    unsafe {
        GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut object).cast()),
        );
    }
    let (width, height) = (
        object.bmWidth.unsigned_abs(),
        object.bmHeight.unsigned_abs(),
    );
    ensure!(
        width > 0 && height > 0 && width <= 1024 && height <= 1024,
        "invalid thumbnail size"
    );
    let mut pixels = vec![0; width as usize * height as usize * 4];
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: the valid shell bitmap, matching BGRA buffer and BITMAPINFO outlive the GetDIBits call.
    unsafe {
        let dc = GetDC(None);
        let lines = GetDIBits(
            dc,
            bitmap,
            0,
            height,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        ensure!(lines != 0, "reading shell thumbnail");
    }
    // Opaque thumbnails sometimes carry no alpha at all; shell icons already use premultiplied BGRA.
    if pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
        for p in pixels.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
    }
    Ok(Image {
        width,
        height,
        pixels,
    })
}

/// Where today starts and how far local time is from UTC, for grouping by date.
pub fn days() -> crate::rows::Days {
    const DAY: i64 = 864_000_000_000;
    let mut local = FILETIME::default();
    // SAFETY: returns the time by value, and converts it into a writable local.
    let now = unsafe {
        let now = windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime();
        let _ = FileTimeToLocalFileTime(&now, &mut local);
        now
    };
    let ticks = |t: FILETIME| (i64::from(t.dwHighDateTime) << 32) | i64::from(t.dwLowDateTime);
    let (now, local) = (ticks(now), ticks(local));
    crate::rows::Days {
        midnight: now - local.rem_euclid(DAY),
        offset: local - now,
    }
}

pub fn modified_label(ticks: u64) -> String {
    if ticks == 0 {
        return String::new();
    }
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut local = FILETIME::default();
    let mut time = SYSTEMTIME::default();
    // SAFETY: both FILETIME and SYSTEMTIME outputs are correctly sized writable locals.
    unsafe {
        if FileTimeToLocalFileTime(&file, &mut local).is_err()
            || FileTimeToSystemTime(&local, &mut time).is_err()
        {
            return String::new();
        }
    }
    format!(
        "{:04}-{:02}-{:02}  {:02}:{:02}",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute
    )
}

/// Without asking the drive it may have been moved to whether it is there.
pub fn known_folder(id: &windows::core::GUID) -> Option<String> {
    // SAFETY: the known-folder API returns a task-allocated string released by text().
    text(unsafe { SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None) }.ok()?).ok()
}

/// What Windows calls an item, such as "Windows (C:)".
pub fn name(path: &str) -> Result<String> {
    display(&item(path)?, SIGDN_NORMALDISPLAY)
}

pub fn drives() -> Vec<String> {
    // SAFETY: GetLogicalDrives is a read-only query with no pointer parameters.
    let mask = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|n| mask & (1 << n) != 0)
        .map(|n| format!("{}:\\", char::from(b'A' + n)))
        .collect()
}

/// Opens a file as a double click does, in Glaze's own app where that is in Windows' place. This
/// and the next three may wait for a drive, for the program or for an extension: only on a thread
/// that can (`Backend::ask_shell`).
pub fn open_virtual(path: &str) -> Result<()> {
    let shell = item(path)?;
    // SAFETY: the absolute PIDL is owned until ShellExecuteExW returns and
    // task-freed once, also on a failed association.
    unsafe {
        let id = SHGetIDListFromObject(&shell)?;
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_IDLIST | SEE_MASK_NOASYNC,
            lpIDList: id.cast(),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let result = ShellExecuteExW(&mut info);
        CoTaskMemFree(Some(id.cast()));
        result?;
    }
    Ok(())
}

pub fn open(path: &str) -> Result<()> {
    if glaze_bars::system::open_file(path) {
        return Ok(());
    }
    let folder = glaze_bars::system::folder_of(path);
    // SAFETY: all terminated strings outlive the synchronous ShellExecuteW call.
    let result = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            &HSTRING::from(path),
            PCWSTR::null(),
            folder.as_ref().map_or(PCWSTR::null(), |f| PCWSTR(f.as_ptr())),
            SW_SHOWNORMAL,
        )
    };
    ensure!(
        result.0 as isize > 32,
        "Windows could not open this item ({})",
        result.0 as isize
    );
    Ok(())
}

/// Use Explorer itself for the current folder, bypassing any configured Folder\open
/// handler. A selected item is shown in the folder it is in.
pub fn explorer(path: &str, select: bool) -> Result<()> {
    use std::os::windows::process::CommandExt;
    use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
    let mut buffer = [0u16; 260];
    // SAFETY: this writable buffer is held for the duration of the query.
    let len = unsafe { GetWindowsDirectoryW(Some(&mut buffer)) } as usize;
    ensure!(
        len > 0 && len < buffer.len(),
        "Windows directory unavailable"
    );
    let windows = String::from_utf16(&buffer[..len])?;
    let mut explorer = std::process::Command::new(Path::new(&windows).join("explorer.exe"));
    if select {
        // It wants its own quotes, around the path only.
        explorer.raw_arg(format!("/select,\"{path}\""));
    } else {
        explorer.arg(path);
    }
    explorer.spawn()?;
    Ok(())
}

pub fn properties(owner: HWND, paths: &[String]) -> Result<()> {
    if paths.iter().any(|path| trash::holds(path)) {
        let items: Vec<_> = trash::items(paths)?.into_iter().map(|(item, _)| item).collect();
        return crate::native::run_verb(owner, &items, windows::core::s!("properties"), false);
    }
    if let [path] = paths
        && Path::new(path).is_absolute()
    {
        // SAFETY: the property sheet receives a live owner and a terminated path.
        let shown = unsafe {
            SHObjectProperties(
                Some(owner),
                SHOP_FILEPATH,
                &HSTRING::from(path),
                PCWSTR::null(),
            )
        };
        ensure!(
            shown.as_bool(),
            "Windows could not show properties for this item"
        );
    } else {
        let items: Vec<_> = paths.iter().map(|path| crate::native::Picked::read(path)).collect();
        let data = crate::transfer::data_object(&items)?;
        // SAFETY: our STA keeps the shell data object alive for the entire call.
        unsafe { SHMultiFileProperties(&data, 0) }?;
    }
    Ok(())
}

pub fn terminal(path: &str) -> Result<()> {
    use std::os::windows::process::CommandExt;
    // GUI launchers do not always inherit WindowsApps in PATH. Resolve its installed alias.
    let executable = std::env::var_os("LOCALAPPDATA")
        .map(|root| std::path::PathBuf::from(root).join("Microsoft/WindowsApps/wt.exe"))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| "wt.exe".into());
    // Pass the directory as a distinct argument; no shell command is constructed from a path.
    std::process::Command::new(executable)
        .args(["-d", path])
        .creation_flags(0x08000000)
        .spawn()?;
    Ok(())
}

#[derive(Debug, Clone)]
pub enum Operation {
    Archive {
        paths: Vec<String>,
        extract: bool,
    },
    Copy {
        paths: Vec<String>,
        destination: String,
        moving: bool,
    },
    Delete {
        paths: Vec<String>,
        permanent: bool,
    },
    Rename {
        path: String,
        name: String,
    },
    BatchRename(Vec<(String, String)>),
    MoveGroups(Vec<(String, Vec<String>)>),
    /// An empty folder or file.
    New {
        destination: String,
        name: String,
        folder: bool,
    },
    /// Out of the Recycle Bin, back to where things were.
    Restore(trash::Which),
    /// Taking back a move or a new name: where each item is now, and where it was.
    Return(Vec<(String, String)>),
    Redo(Vec<trash::Original>),
    EmptyBin,
}
impl Operation {
    /// What the status bar says once it is done.
    pub fn done(&self) -> &'static str {
        match self {
            Self::Delete { paths, permanent } if !permanent && !in_bin(paths) => {
                "Moved to the Recycle Bin. Ctrl+Z puts it back"
            }
            Self::Delete { .. } => "Deleted permanently",
            Self::Restore(_) => "Put back where it was",
            Self::Redo(_) => "Moved to the Recycle Bin. Ctrl+Z puts it back",
            Self::EmptyBin => "The Recycle Bin is empty",
            Self::Archive { .. } => "Operation complete",
            _ => "Done. Ctrl+Z takes it back",
        }
    }
}

fn in_bin(paths: &[String]) -> bool {
    paths.iter().any(|path| trash::holds(path))
}

/// The items to work on. Those out of the Recycle Bin also need the name they get, as the one
/// they have there is made up.
fn sources(paths: &[String]) -> Result<Vec<(IShellItem, Option<HSTRING>)>> {
    if in_bin(paths) {
        let items = trash::items(paths)?;
        return Ok(items.into_iter().map(|(item, name)| (item, Some(name))).collect());
    }
    paths.iter().map(|path| Ok((item(path)?, None))).collect()
}

fn normalized_path(path: &str) -> String {
    let normalized = path.replace('/', "\\");
    if drive_root(&normalized) {
        normalized.to_ascii_lowercase()
    } else {
        normalized.trim_end_matches('\\').to_ascii_lowercase()
    }
}

/// True when `destination` is `source` itself or lies inside `source`.
pub fn is_same_or_descendant(source: &str, destination: &str) -> bool {
    let src = normalized_path(source);
    let dst = normalized_path(destination);
    if src.is_empty() || dst.is_empty() {
        return false;
    }
    if dst == src {
        return true;
    }
    if src.ends_with('\\') {
        dst.starts_with(&src)
    } else {
        dst.strip_prefix(&src)
            .is_some_and(|rest| rest.starts_with('\\'))
    }
}

/// True when `path`'s immediate parent directory matches `destination`.
pub fn same_parent(path: &str, destination: &str) -> bool {
    let path = path.replace('/', "\\");
    let Some(parent) = Path::new(&path).parent().and_then(|p| p.to_str()) else {
        return false;
    };
    !parent.is_empty() && normalized_path(parent) == normalized_path(destination)
}

/// [`operate_with_dialog`] with Windows' own progress window.
#[cfg(test)]
pub fn operate(operation: Operation, owner: HWND) -> Result<()> {
    operate_with_dialog(operation, owner, None)
}

/// Has Windows do `operation`: it owns the work itself, conflicts, elevation, recycling and the
/// undo record. With `dialog`, progress is shown inside Files.
pub fn operate_with_dialog(
    operation: Operation,
    owner: HWND,
    dialog: Option<IOperationsProgressDialog>,
) -> Result<()> {
    let operation = match operation {
        Operation::Archive { paths, extract } => {
            return crate::archive::run(&paths, extract).map(|_| ());
        }
        Operation::Restore(which) => return trash::restore(&which, owner),
        Operation::Redo(items) => {
            return crate::recycle::run(owner, crate::recycle::Work::Redo(items), Arc::default());
        }
        Operation::EmptyBin => return trash::empty(owner),
        Operation::Copy {
            paths,
            destination,
            moving,
        } => {
            for path in &paths {
                ensure!(
                    !is_same_or_descendant(path, &destination),
                    "Cannot copy or move a folder into itself"
                );
            }
            // Nothing is copied out of the Recycle Bin: it leaves it.
            let moving = moving || in_bin(&paths);
            let paths: Vec<String> = if moving {
                paths
                    .into_iter()
                    .filter(|path| !same_parent(path, &destination))
                    .collect()
            } else {
                paths
            };
            if paths.is_empty() {
                return Ok(());
            }
            Operation::Copy {
                paths,
                destination,
                moving,
            }
        }
        Operation::Delete { paths, permanent } => {
            for path in &paths {
                ensure!(!drive_root(path), "Cannot delete a drive");
            }
            let permanent = permanent || in_bin(&paths);
            Operation::Delete { paths, permanent }
        }
        Operation::Rename { path, name } => {
            ensure!(!drive_root(&path), "Cannot rename a drive");
            validate_name(&name)?;
            Operation::Rename { path, name }
        }
        Operation::BatchRename(items) => {
            ensure!(!items.is_empty(), "Nothing to rename");
            for (path, name) in &items {
                ensure!(!drive_root(path), "Cannot rename a drive");
                validate_name(name)?;
            }
            Operation::BatchRename(items)
        }
        Operation::Return(items) => {
            let now: HashSet<_> = items.iter().map(|(now, _)| now.to_lowercase()).collect();
            for (_, was) in &items {
                let free = now.contains(&was.to_lowercase()) || Path::new(was).symlink_metadata().is_err();
                let name = Path::new(was).file_name().unwrap_or_default().to_string_lossy();
                ensure!(free, "There is another “{name}” where it was. Nothing was taken back");
            }
            Operation::Return(items)
        }
        Operation::MoveGroups(groups) => {
            ensure!(!groups.is_empty(), "Nothing to move");
            for (dest, paths) in &groups {
                ensure!(!drive_root(dest), "Choose a subfolder");
                for path in paths {
                    ensure!(!drive_root(path), "Cannot move a drive");
                    ensure!(
                        !is_same_or_descendant(path, dest),
                        "Cannot move a folder into itself"
                    );
                }
            }
            Operation::MoveGroups(groups)
        }
        Operation::New {
            destination,
            name,
            folder,
        } => {
            validate_name(&name)?;
            Operation::New {
                destination,
                name,
                folder,
            }
        }
    };
    let rename_on_collision = matches!(
        &operation,
        Operation::Copy {
            paths,
            destination,
            moving: false,
        } if paths.iter().any(|path| same_parent(path, destination))
    ) || matches!(&operation, Operation::New { .. });
    // SAFETY: this STA owns each COM interface; shell items and terminated names remain live until operations finish.
    unsafe {
        let file: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        file.SetOwnerWindow(owner)
            .context("setting operation owner")?;
        let permanent = matches!(
            &operation,
            Operation::Delete {
                permanent: true,
                ..
            }
        );
        let mut flags = if permanent {
            FILEOPERATION_FLAGS(0)
        } else {
            FOF_ALLOWUNDO | FOFX_ADDUNDORECORD | FOFX_RECYCLEONDELETE
        };
        if rename_on_collision {
            flags |= FOF_RENAMEONCOLLISION;
        }
        file.SetOperationFlags(flags)
            .context("setting operation flags")?;
        if let Some(dialog) = &dialog {
            // If Windows declines a custom progress dialog on this operation, keep its native one.
            let _ = file.SetProgressDialog(dialog);
        }
        match operation {
            Operation::Copy {
                paths,
                destination,
                moving,
            } => {
                let to = item(&destination)?;
                for (from, name) in sources(&paths)? {
                    if moving {
                        let name = name.as_ref().map_or(PCWSTR::null(), |name| PCWSTR(name.as_ptr()));
                        file.MoveItem(&from, &to, name, None)?;
                    } else {
                        file.CopyItem(&from, &to, PCWSTR::null(), None)
                            .context("queuing copy")?;
                    }
                }
            }
            Operation::Delete { paths, .. } => {
                for (item, _) in sources(&paths)? {
                    file.DeleteItem(&item, None)?;
                }
            }
            Operation::Rename { path, name } => {
                file.RenameItem(&item(&path)?, &HSTRING::from(name), None)?;
            }
            Operation::BatchRename(items) => {
                for (path, name) in items {
                    file.RenameItem(&item(&path)?, &HSTRING::from(name), None)?;
                }
            }
            Operation::MoveGroups(groups) => {
                for (dest, paths) in groups {
                    std::fs::create_dir_all(&dest)?;
                    let to = item(&dest)?;
                    for path in paths {
                        file.MoveItem(&item(&path)?, &to, PCWSTR::null(), None)?;
                    }
                }
            }
            Operation::Return(items) => {
                for (now, was) in items {
                    let was = Path::new(&was);
                    let (folder, name) = was.parent().zip(was.file_name()).context("Original folder missing")?;
                    let folder = folder.to_str().context("Original folder missing")?;
                    let name = HSTRING::from(name);
                    if same_parent(&now, folder) {
                        file.RenameItem(&item(&now)?, &name, None)?;
                    } else {
                        std::fs::create_dir_all(folder)?;
                        file.MoveItem(&item(&now)?, &item(folder)?, &name, None)?;
                    }
                }
            }
            Operation::Archive { .. } | Operation::Restore(_) | Operation::Redo(_) | Operation::EmptyBin => unreachable!(),
            Operation::New {
                destination,
                name,
                folder,
            } => {
                file.NewItem(
                    &item(&destination)?,
                    if folder {
                        FILE_ATTRIBUTE_DIRECTORY.0
                    } else {
                        FILE_ATTRIBUTE_NORMAL.0
                    },
                    &HSTRING::from(name),
                    PCWSTR::null(),
                    None,
                )?;
            }
        }
        file.PerformOperations()
            .context("performing file operation")?;
        // A copy stopped from our own card does not count as aborted to Windows.
        let stopped = dialog
            .and_then(|dialog| dialog.GetOperationStatus().ok())
            .is_some_and(|status| status == PropertiesSystem::PDOPS_CANCELLED);
        ensure!(
            !stopped && !file.GetAnyOperationsAborted()?.as_bool(),
            "Operation canceled"
        );
    }
    Ok(())
}

pub fn validate_name(name: &str) -> Result<()> {
    let stem = name.split('.').next().unwrap_or("").trim_end_matches(' ');
    let reserved = matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
            | "COM\u{b9}" | "COM\u{b2}" | "COM\u{b3}" | "LPT\u{b9}" | "LPT\u{b2}" | "LPT\u{b3}"
            | "CONIN$" | "CONOUT$"
    );
    ensure!(!name.is_empty(), "A name is needed");
    ensure!(!name.chars().any(|c| c < ' ' || "<>:\"/\\|?*".contains(c)), "A name can’t contain < > : \" / \\ | ? *");
    ensure!(!reserved, "Windows keeps this name for itself");
    ensure!(!name.ends_with(['.', ' ']), "A name can’t end in a dot or a space");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_locations_resolve_and_enumerate_without_filesystem_paths() {
        let _apartment = Apartment::new().unwrap();
        let location = resolve("shell:MyComputerFolder", None).unwrap();
        assert!(!location.filesystem);
        let entries = enumerate(&location, || false, |_| {}).unwrap();
        assert!(
            entries.iter().any(|entry| entry.path.starts_with("C:")),
            "{entries:?}"
        );
    }

    #[test]
    fn zip_folders_are_browsable_without_extracting() -> Result<()> {
        let _apartment = Apartment::new()?;
        let root = std::env::temp_dir().join(format!("glaze-browse-{}", std::process::id()));
        let nested = root.join("Photos");
        std::fs::create_dir_all(&nested)?;
        std::fs::write(nested.join("notes.txt"), "inside")?;
        let zip = crate::archive::run(&[nested.display().to_string()], false)?;
        let location = resolve(&zip.to_string_lossy(), None)?;
        assert!(!location.filesystem);
        let entries = enumerate(&location, || false, |_| {})?;
        let folder = resolve(&entries[0].path, None)?;
        let files = enumerate(&folder, || false, |_| {})?;
        assert_eq!(files.len(), 1);
        assert!(files[0].path.ends_with("notes.txt"));
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn enumeration_names_and_shell_operations_round_trip_in_a_private_scratch_folder() {
        let _apartment = Apartment::new().unwrap();
        let root = Path::new(r"C:\glaze-targets\files\scratch")
            .join(format!("operations-{}", std::process::id()));
        assert!(root.starts_with(r"C:\glaze-targets\files\scratch"));
        std::fs::create_dir_all(&root).unwrap();
        let path = |name: &str| root.join(name).to_string_lossy().into_owned();
        std::fs::write(path("source.txt"), b"file operation fixture").unwrap();
        std::fs::create_dir_all(path("destination")).unwrap();
        let location = resolve(&root.to_string_lossy(), None).unwrap();
        let entries = enumerate(&location, || false, |_| {}).unwrap();
        assert_eq!(entries.len(), 2);
        let image = decorate(&path("source.txt"), 20, false).unwrap();
        assert!(!image.name.is_empty() && image.image.is_some());
        operate(
            Operation::Copy {
                paths: vec![path("source.txt")],
                destination: path("destination"),
                moving: false,
            },
            HWND::default(),
        )
        .unwrap();
        assert_eq!(
            std::fs::read(root.join("destination/source.txt")).unwrap(),
            b"file operation fixture"
        );
        operate(
            Operation::Rename {
                path: path("destination/source.txt"),
                name: "renamed.txt".into(),
            },
            HWND::default(),
        )
        .unwrap();
        assert!(root.join("destination/renamed.txt").exists());
        for (name, folder) in [("Nested", true), ("Empty.txt", false)] {
            operate(
                Operation::New {
                    destination: path("destination"),
                    name: name.into(),
                    folder,
                },
                HWND::default(),
            )
            .unwrap();
        }
        assert!(root.join("destination/Nested").is_dir());
        assert_eq!(
            std::fs::read(root.join("destination/Empty.txt")).unwrap(),
            b""
        );
        operate(
            Operation::Copy {
                paths: vec![path("destination/renamed.txt")],
                destination: path("destination/Nested"),
                moving: true,
            },
            HWND::default(),
        )
        .unwrap();
        assert!(!root.join("destination/renamed.txt").exists());
        assert!(root.join("destination/Nested/renamed.txt").exists());
        let since = trash::now();
        let paths = vec![path("destination/Nested/renamed.txt")];
        operate(
            Operation::Delete {
                paths: paths.clone(),
                permanent: false,
            },
            HWND::default(),
        )
        .unwrap();
        assert!(!root.join("destination/Nested/renamed.txt").exists());
        // Back out again: this is the real Recycle Bin, and a test leaves nothing in it.
        trash::restore(&trash::Which::Undo { paths, since }, HWND::default()).unwrap();
        std::fs::remove_file(root.join("destination/Nested/renamed.txt")).unwrap();
        // No recursive cleanup of a computed user path: this test owns this exact fixture tree.
        std::fs::remove_file(root.join("destination/Empty.txt")).unwrap();
        std::fs::remove_dir(root.join("destination/Nested")).unwrap();
        std::fs::remove_dir(root.join("destination")).unwrap();
        std::fs::remove_file(root.join("source.txt")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn invalid_names_cannot_turn_a_rename_into_a_path_operation() {
        for name in [
            "",
            ".",
            "..",
            "../escape",
            "a\\b",
            "a:b",
            "a\0b",
            "trailing.",
            "CON",
            "nul.txt",
            "Com1",
            "lpt9.md",
        ] {
            assert!(validate_name(name).is_err(), "{name:?}");
        }
        assert!(validate_name("資料 — notes.txt").is_ok());
        assert!(validate_name("console.txt").is_ok());
        assert!(validate_name(".gitignore").is_ok());
    }

    #[test]
    fn path_containment_and_same_parent_guards_respect_boundaries_and_casing() {
        assert!(is_same_or_descendant(r"C:\Work\Dir", r"c:\work\dir"));
        assert!(is_same_or_descendant(r"C:\Work\Dir", r"C:\Work\Dir\Sub"));
        assert!(!is_same_or_descendant(r"C:\Work\Dir", r"C:\Work\Dir2"));
        assert!(is_same_or_descendant(r"C:\", r"C:\Sub"));
        assert!(same_parent(r"C:\Work\a.txt", r"c:\work"));
        assert!(same_parent(r"C:\Work\a.txt", r"C:\Work\"));
        assert!(same_parent(r"C:\a.txt", r"C:\"));
        assert!(!same_parent(r"C:\Work\a.txt", r"C:\Work\Sub"));
    }

    #[test]
    fn operate_rejects_self_copy_and_drive_mutation_before_touching_shell() {
        assert!(
            operate(
                Operation::Copy {
                    paths: vec![r"C:\Work\Dir".into()],
                    destination: r"C:\Work\Dir\Nested".into(),
                    moving: false,
                },
                HWND::default(),
            )
            .is_err()
        );
        assert!(
            operate(
                Operation::Delete {
                    paths: vec![r"C:\".into()],
                    permanent: false,
                },
                HWND::default(),
            )
            .is_err()
        );
        assert!(
            operate(
                Operation::Rename {
                    path: r"C:\".into(),
                    name: "Other".into(),
                },
                HWND::default(),
            )
            .is_err()
        );
        // Moving an item into its own parent is a clean no-op.
        operate(
            Operation::Copy {
                paths: vec![r"C:\Work\a.txt".into()],
                destination: r"C:\Work".into(),
                moving: true,
            },
            HWND::default(),
        )
        .unwrap();
    }
}
