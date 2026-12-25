//! What apps do with files besides reading them: known folders, the Recycle Bin, showing one in
//! its folder, and a free name beside another.
use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        Foundation::{E_NOTIMPL, FILETIME},
        Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, WIN32_FIND_DATAW},
        System::Com::{CoTaskMemFree, CreateBindCtx, IBindCtx},
        UI::Shell::*,
    },
    core::{GUID, HSTRING, implement},
};

/// A folder Windows knows by what it is for, wherever the person moved it, if it is there.
pub fn known(folder: &GUID) -> Option<PathBuf> {
    meant(folder).filter(|path| path.is_dir())
}

/// Like [`known`], without asking the drive whether the folder exists.
pub fn meant(folder: &GUID) -> Option<PathBuf> {
    // SAFETY: the shell's string is copied and freed once.
    unsafe {
        let name = SHGetKnownFolderPath(folder, KF_FLAG_DONT_VERIFY, None).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0.cast()));
        path.map(PathBuf::from)
    }
}

/// Tells the shell what a file is while it reads the file's name, so that it doesn't ask the
/// drive: a sleeping one would hold up whoever starts a drag. `modified` is in Windows' file times.
pub fn known_file(directory: bool, size: u64, modified: u64) -> windows::core::Result<IBindCtx> {
    let modified = FILETIME { dwLowDateTime: modified as u32, dwHighDateTime: (modified >> 32) as u32 };
    let known: IFileSystemBindData = Known(WIN32_FIND_DATAW {
        dwFileAttributes: if directory { FILE_ATTRIBUTE_DIRECTORY.0 } else { FILE_ATTRIBUTE_NORMAL.0 },
        ftCreationTime: modified,
        ftLastAccessTime: modified,
        ftLastWriteTime: modified,
        nFileSizeHigh: (size >> 32) as u32,
        nFileSizeLow: size as u32,
        ..Default::default()
    })
    .into();
    // SAFETY: the context keeps its own reference to the object it is given.
    unsafe {
        let context = CreateBindCtx(0)?;
        context.RegisterObjectParam(windows::core::w!("File System Bind Data"), &known)?;
        Ok(context)
    }
}

#[implement(IFileSystemBindData)]
struct Known(WIN32_FIND_DATAW);
impl IFileSystemBindData_Impl for Known_Impl {
    fn SetFindData(&self, _: *const WIN32_FIND_DATAW) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetFindData(&self, into: *mut WIN32_FIND_DATAW) -> windows::core::Result<()> {
        // SAFETY: the shell passes a writable structure for the length of the call.
        unsafe { into.write(self.0) };
        Ok(())
    }
}

/// Moves files to the Recycle Bin. That may take a while: call it on a thread of its own
/// ([`aside`](crate::aside)).
pub use glaze_desktop::file_work::recycle;

/// Opens the file's folder with the file selected. Waits for Explorer: see [`aside`](crate::aside).
pub fn reveal(path: &Path) -> Result<()> {
    let mut id = std::ptr::null_mut();
    // SAFETY: the item list lives through the call and is freed once, whatever it returned.
    unsafe {
        SHParseDisplayName(&HSTRING::from(path), None, &mut id, 0, None)?;
        let shown = SHOpenFolderAndSelectItems(id, None, 0);
        CoTaskMemFree(Some(id.cast()));
        shown?;
    }
    Ok(())
}

/// A name nothing has yet: `folder/stem.ending`, then `stem 2`, `stem 3`…
pub fn free_name(folder: &Path, stem: &str, ending: &str) -> Result<PathBuf> {
    let first = folder.join(format!("{stem}.{ending}"));
    if !first.exists() {
        return Ok(first);
    }
    let free = (2..10_000)
        .map(|n| folder.join(format!("{stem} {n}.{ending}")))
        .find(|path| !path.exists());
    ensure!(free.is_some(), "{} has too many copies", folder.display());
    Ok(free.unwrap_or(first))
}

/// A size as people say it: 912 KB, 3.4 MB.
pub fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = "bytes";
    for next in ["KB", "MB", "GB", "TB"] {
        if value < 1000.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    if unit == "bytes" || value >= 100.0 {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.1} {unit}")
    }
}

#[test]
fn a_copy_never_takes_a_name_in_use() -> Result<()> {
    let folder = std::env::temp_dir().join(format!("glaze-names-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    assert_eq!(free_name(&folder, "a", "png")?, folder.join("a.png"));
    std::fs::write(folder.join("a.png"), b"")?;
    std::fs::write(folder.join("a 2.png"), b"")?;
    assert_eq!(free_name(&folder, "a", "png")?, folder.join("a 3.png"));
    std::fs::remove_dir_all(folder)?;
    assert_eq!((size(912), size(1536), size(250 << 20)), ("912 bytes".into(), "1.5 KB".into(), "250 MB".into()));
    Ok(())
}
