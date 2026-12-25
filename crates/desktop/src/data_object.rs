//! What a drag or the clipboard carries: Windows' data objects.

use anyhow::{Result, bail, ensure};
use windows::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows::Win32::System::Com::{
    CoTaskMemFree, DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, STREAM_SEEK_SET, TYMED_HGLOBAL,
    TYMED_ISTREAM,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT, ReleaseStgMedium};
use windows::Win32::UI::Shell::{
    CFSTR_DROPDESCRIPTION, CFSTR_FILECONTENTS, CFSTR_FILEDESCRIPTORW, DROPIMAGETYPE, DragQueryFileW, FD_FILESIZE,
    FILEDESCRIPTORW, HDROP, IShellItemArray, SHCreateShellItemArrayFromDataObject, SIGDN_DESKTOPABSOLUTEPARSING,
};
use windows::core::PCWSTR;

/// More than anyone drags at once.
const MOST: u32 = 100_000;
/// A file that is only in the other program's memory may have at most so many bytes.
const LARGEST: usize = 256 << 20;

pub fn format(id: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: id,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    }
}

/// The id of a clipboard format by its name.
pub fn named(name: PCWSTR) -> u16 {
    // SAFETY: callers pass constant terminated names.
    (unsafe { RegisterClipboardFormatW(name) }) as u16
}

/// What `GetData` gave, handed back when dropped.
pub struct Medium(pub STGMEDIUM);

impl Drop for Medium {
    fn drop(&mut self) {
        // SAFETY: this guard owns the medium GetData returned and releases it once.
        unsafe { ReleaseStgMedium(&mut self.0) };
    }
}

impl Medium {
    /// The bytes of a medium in memory or behind a stream.
    fn bytes(&self) -> Option<Vec<u8>> {
        if self.0.tymed == TYMED_HGLOBAL.0 as u32 {
            // SAFETY: the kind was checked; the block is locked while its own size is copied.
            unsafe {
                let global = self.0.u.hGlobal;
                let size = GlobalSize(global);
                let from = GlobalLock(global).cast::<u8>();
                if from.is_null() {
                    return None;
                }
                let bytes = (size <= LARGEST).then(|| std::slice::from_raw_parts(from, size).to_vec());
                let _ = GlobalUnlock(global);
                bytes
            }
        } else if self.0.tymed == TYMED_ISTREAM.0 as u32 {
            // SAFETY: the kind was checked; reads fill a buffer of the length they are told.
            unsafe {
                let stream = (*self.0.u.pstm).clone()?;
                let _ = stream.Seek(0, STREAM_SEEK_SET, None);
                let (mut all, mut part) = (Vec::new(), vec![0u8; 1 << 16]);
                loop {
                    let mut read = 0;
                    stream.Read(part.as_mut_ptr().cast(), part.len() as u32, Some(&mut read)).ok().ok()?;
                    if read == 0 {
                        return Some(all);
                    }
                    all.extend_from_slice(&part[..read as usize]);
                    if all.len() > LARGEST {
                        return None;
                    }
                }
            }
        } else {
            None
        }
    }
}

/// Hands a data object a copy of `bytes` under a clipboard format.
pub fn set(data: &IDataObject, id: u16, bytes: &[u8]) -> Result<()> {
    // SAFETY: the movable block has the size of `bytes` and is locked before writing; SetData
    // takes it over only when it succeeds.
    unsafe {
        let global = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len())?;
        let pointer = GlobalLock(global);
        if pointer.is_null() {
            let _ = GlobalFree(Some(global));
            bail!("Allocating clipboard data");
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.cast(), bytes.len());
        let _ = GlobalUnlock(global);
        let medium = STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: HGLOBAL(global.0) },
            ..Default::default()
        };
        if let Err(error) = data.SetData(&format(id), &medium, true) {
            let _ = GlobalFree(Some(global));
            return Err(error.into());
        }
    }
    Ok(())
}

/// Says what a drop would do beside the picture under the pointer; `%1` in `words` is `place`.
pub fn describe(data: &IDataObject, image: DROPIMAGETYPE, words: &str, place: &str) {
    let mut bytes = image.0.to_le_bytes().to_vec();
    for text in [words, place] {
        let mut wide = [0u16; 260];
        for (slot, unit) in wide[..259].iter_mut().zip(text.encode_utf16()) {
            *slot = unit;
        }
        bytes.extend(wide.iter().flat_map(|unit| unit.to_le_bytes()));
    }
    // Only the words are lost with a source that cannot take them.
    let _ = set(data, named(CFSTR_DROPDESCRIPTION), &bytes);
}

/// The paths of the files it carries.
pub fn files(data: &IDataObject) -> Result<Vec<String>> {
    // SAFETY: IDataObject returns an owned medium, released by the immediately constructed guard.
    let Ok(medium) = (unsafe { data.GetData(&format(CF_HDROP.0)) }) else {
        // ZIP folders and portable devices can supply shell items without CF_HDROP.
        // SAFETY: owned interfaces on the calling apartment, each index below the count; the
        // name is freed once.
        unsafe {
            let items: IShellItemArray = SHCreateShellItemArrayFromDataObject(data)?;
            let count = items.GetCount()?;
            ensure!(count <= MOST, "Too many files");
            return (0..count)
                .map(|i| {
                    let name = items.GetItemAt(i)?.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)?;
                    let text = name.to_string();
                    CoTaskMemFree(Some(name.0.cast()));
                    Ok(text?)
                })
                .collect();
        }
    };
    let medium = Medium(medium);
    ensure!(medium.0.tymed == TYMED_HGLOBAL.0 as u32, "There are no files in it");
    // SAFETY: the kind was checked before reading this union member.
    let drop = HDROP(unsafe { medium.0.u.hGlobal }.0);
    // SAFETY: the live medium owns this handle for the query.
    let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
    ensure!(count <= MOST, "Too many files");
    let mut paths = Vec::with_capacity(count as usize);
    for i in 0..count {
        // SAFETY: the handle is the medium's, which lives on.
        let length = unsafe { DragQueryFileW(drop, i, None) } as usize;
        ensure!(length <= 32_768, "A file's name is too long");
        let mut path = vec![0; length + 1];
        // SAFETY: the buffer has the length just asked for and room for the end.
        unsafe { DragQueryFileW(drop, i, Some(&mut path)) };
        paths.push(String::from_utf16_lossy(&path[..length]));
    }
    Ok(paths)
}

/// Whether it carries files, something that can become one, or text.
pub fn can_be_kept(data: &IDataObject) -> bool {
    let has = |id: u16| {
        // SAFETY: a live object and a format on this stack.
        unsafe { data.QueryGetData(&format(id)) }.is_ok()
    };
    has(CF_HDROP.0) || has(named(CFSTR_FILEDESCRIPTORW)) || has(CF_UNICODETEXT.0)
}

fn bytes(data: &IDataObject, format: &FORMATETC) -> Option<Vec<u8>> {
    // SAFETY: a live object and format; the medium is released by its guard.
    Medium(unsafe { data.GetData(format) }.ok()?).bytes()
}

/// A file that is only in the other program: a picture out of a browser, one in a ZIP folder.
pub struct Virtual {
    /// Its name, with the folders it is in.
    pub name: String,
    pub folder: bool,
    index: i32,
    size: Option<u64>,
}

#[cfg(test)]
impl Virtual {
    pub fn new(name: &str, folder: bool) -> Self {
        Self { name: name.into(), folder, index: 0, size: None }
    }
}

pub fn virtual_files(data: &IDataObject) -> Vec<Virtual> {
    const EACH: usize = size_of::<FILEDESCRIPTORW>();
    let list = bytes(data, &format(named(CFSTR_FILEDESCRIPTORW))).unwrap_or_default();
    let Some((count, list)) = list.split_first_chunk::<4>() else { return Vec::new() };
    let described = list.as_chunks::<EACH>().0.iter().take(u32::from_le_bytes(*count).min(MOST) as usize);
    described
        .zip(0..)
        .map(|(each, index)| {
            // SAFETY: plain numbers, from a chunk of exactly this size, at any alignment.
            let file = unsafe { each.as_ptr().cast::<FILEDESCRIPTORW>().read_unaligned() };
            let (name, flags, attributes) = (file.cFileName, file.dwFlags, file.dwFileAttributes);
            let length = name.iter().position(|unit| *unit == 0).unwrap_or(name.len());
            Virtual {
                name: String::from_utf16_lossy(&name[..length]),
                folder: attributes & 0x10 != 0,
                index,
                size: (flags & FD_FILESIZE.0 as u32 != 0)
                    .then_some((u64::from(file.nFileSizeHigh) << 32) | u64::from(file.nFileSizeLow)),
            }
        })
        .collect()
}

/// What is in one of [`virtual_files`].
pub fn contents(data: &IDataObject, file: &Virtual) -> Option<Vec<u8>> {
    let format = FORMATETC {
        lindex: file.index,
        tymed: (TYMED_HGLOBAL.0 | TYMED_ISTREAM.0) as u32,
        ..format(named(CFSTR_FILECONTENTS))
    };
    let mut bytes = bytes(data, &format)?;
    // A block of memory may be longer than what is in it.
    if let Some(size) = file.size {
        bytes.truncate(usize::try_from(size).ok()?);
    }
    Some(bytes)
}

/// The number under a format that has one.
pub fn number(data: &IDataObject, id: u16) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes(data, &format(id))?.first_chunk()?))
}

pub fn text(data: &IDataObject) -> Option<String> {
    let bytes = bytes(data, &format(CF_UNICODETEXT.0))?;
    let units = bytes.as_chunks::<2>().0.iter().map(|unit| u16::from_le_bytes(*unit)).take_while(|unit| *unit != 0);
    Some(String::from_utf16_lossy(&units.collect::<Vec<_>>())).filter(|text| !text.trim().is_empty())
}
