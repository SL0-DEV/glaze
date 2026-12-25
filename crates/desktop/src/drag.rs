//! Files dragged out of one of Glaze's windows into another program.

use std::path::PathBuf;

use anyhow::{Result, ensure};
use windows::Win32::Foundation::{COLORREF, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IBindCtx, IDataObject};
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_NONE, DoDragDrop, IDropSource, IDropSource_Impl, OleFlushClipboard, OleSetClipboard};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::{
    BHID_DataObject, CFSTR_LOGICALPERFORMEDDROPEFFECT, CLSID_DragDropHelper, IDragSourceHelper, SHCreateShellItemArrayFromIDLists, SHDRAGIMAGE, SHParseDisplayName,
};
use windows::core::{BOOL, HRESULT, HSTRING, implement};

use crate::data_object;

/// What is under the pointer: BGRA with its color multiplied by alpha, and where the pointer is
/// in it.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub grab: (i32, i32),
}

#[implement(IDropSource)]
struct Source;

impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if keys.contains(MK_LBUTTON) {
            HRESULT(0)
        } else {
            DRAGDROP_S_DROP
        }
    }
    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Drags `files` until they are dropped, on a thread that joined OLE. Whether some program took
/// them; ending the drag is not an error. `known` is what they are looked up with, for a caller
/// that knows they exist.
pub fn files(files: &[PathBuf], picture: Option<Picture>, allowed: DROPEFFECT, known: Option<&IBindCtx>) -> Result<bool> {
    let data = carrying(files, known)?;
    if let Some(picture) = picture {
        // Without its picture a drag still works.
        let _ = show(&data, picture);
    }
    let mut effect = DROPEFFECT_NONE;
    let source: IDropSource = Source.into();
    // SAFETY: both COM objects and the effect outlive the drag, which this waits for.
    let status = unsafe { DoDragDrop(&data, &source, allowed, &mut effect) };
    status.ok()?;
    // Explorer says "nothing" when it moved the files itself, and what it did in the data.
    let moved = || data_object::number(&data, data_object::named(CFSTR_LOGICALPERFORMEDDROPEFFECT)) == Some(DROPEFFECT_MOVE.0);
    Ok(status == DRAGDROP_S_DROP && (effect != DROPEFFECT_NONE || moved()))
}

/// Copies `files` for any program to paste, on a thread that joined OLE.
pub fn copy(files: &[PathBuf]) -> Result<()> {
    let data = carrying(files, None)?;
    // SAFETY: a plain call each; the flush leaves the clipboard without a tie to this thread.
    unsafe {
        OleSetClipboard(&data)?;
        OleFlushClipboard()?;
    }
    Ok(())
}

/// The files as Explorer hands them over, in every format it has.
pub fn carrying(files: &[PathBuf], known: Option<&IBindCtx>) -> Result<IDataObject> {
    ensure!(!files.is_empty(), "There is nothing to drag");
    let mut ids = Vec::with_capacity(files.len());
    // SAFETY: every id lives until the array was made, also when one of them fails.
    unsafe {
        let parsed = files.iter().try_for_each(|path| {
            let mut id = std::ptr::null_mut();
            SHParseDisplayName(&HSTRING::from(path.as_path()), known, &mut id, 0, None)?;
            ids.push(id.cast_const());
            windows::core::Result::Ok(())
        });
        let items = parsed.and_then(|()| SHCreateShellItemArrayFromIDLists(&ids));
        for id in ids {
            CoTaskMemFree(Some(id.cast()));
        }
        Ok(items?.BindToHandler(None, &BHID_DataObject)?)
    }
}

/// A copy is what a drag out of a gallery is.
pub const COPY: DROPEFFECT = DROPEFFECT_COPY;

fn show(data: &IDataObject, picture: Picture) -> Result<()> {
    let (width, height) = (picture.width as i32, picture.height as i32);
    ensure!(picture.pixels.len() == (width * height * 4) as usize, "Not a picture");
    // SAFETY: the pixels are `width * height` BGRA. When it succeeds the helper owns the bitmap.
    unsafe {
        let helper: IDragSourceHelper = CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER)?;
        let bitmap = CreateBitmap(width, height, 1, 32, Some(picture.pixels.as_ptr().cast()));
        ensure!(!bitmap.is_invalid(), "Could not prepare a drag picture");
        let drag = SHDRAGIMAGE {
            sizeDragImage: SIZE { cx: width, cy: height },
            ptOffset: POINT { x: picture.grab.0, y: picture.grab.1 },
            hbmpDragImage: bitmap,
            crColorKey: COLORREF(u32::MAX),
        };
        if let Err(e) = helper.InitializeFromBitmap(&drag, data) {
            let _ = DeleteObject(bitmap.into());
            return Err(e.into());
        }
    }
    Ok(())
}
