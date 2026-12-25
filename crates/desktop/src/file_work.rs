//! Files moved, copied and recycled as Explorer does it: with Windows' own questions, progress
//! and undo. All of it may take a while, so it has a thread of its own.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::UI::Shell::{
    FOF_ALLOWUNDO, FOF_NOCONFIRMMKDIR, FOF_SILENT, FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IShellItem,
    SHCreateItemFromParsingName,
};
use windows::core::HSTRING;

fn item(path: &Path) -> Result<IShellItem> {
    // SAFETY: a terminated path that outlives the call.
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path), None) }.with_context(|| path.display().to_string())
}

/// Moves files to the Recycle Bin. `false` when the person said no.
pub fn recycle(owner: HWND, paths: &[PathBuf]) -> Result<bool> {
    // SAFETY: the thread joined COM; the items live through the operation.
    unsafe {
        let work: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        work.SetOwnerWindow(owner)?;
        // Windows' progress would come to the front and close the panel that asked.
        let quiet = if owner.is_invalid() { FOF_SILENT } else { Default::default() };
        work.SetOperationFlags(FOF_ALLOWUNDO | FOFX_ADDUNDORECORD | FOFX_RECYCLEONDELETE | quiet)?;
        for path in paths {
            work.DeleteItem(&item(path)?, None)?;
        }
        work.PerformOperations()?;
        Ok(!work.GetAnyOperationsAborted()?.as_bool())
    }
}

/// Whether [`put`] moves a file into `folder`: it does within a drive, as Explorer.
pub fn moves(path: &Path, folder: &Path) -> bool {
    let drive = |path: &Path| path.components().next().map(|c| c.as_os_str().to_ascii_lowercase());
    drive(path) == drive(folder)
}

/// Puts files into `folder`, as a drop on it does: moved within a drive, copied from another.
pub fn put(paths: &[PathBuf], folder: &Path) -> Result<()> {
    // SAFETY: as in `recycle`.
    unsafe {
        let work: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        work.SetOperationFlags(FOF_ALLOWUNDO | FOFX_ADDUNDORECORD | FOF_NOCONFIRMMKDIR)?;
        let into = item(folder)?;
        for path in paths.iter().filter(|path| path.parent() != Some(folder)) {
            if moves(path, folder) {
                work.MoveItem(&item(path)?, &into, None, None)?;
            } else {
                work.CopyItem(&item(path)?, &into, None, None)?;
            }
        }
        work.PerformOperations()?;
    }
    Ok(())
}
