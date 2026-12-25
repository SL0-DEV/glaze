//! What is on the clipboard as a file: a copied picture, text or link becomes a new file in the
//! folder it is pasted into. Copied files themselves stay with the shell's own paste.

use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, IWICImagingFactory, WICBitmapEncoderNoCache,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, STATFLAG_NONAME, STATSTG};
use windows::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{CFSTR_SHELLIDLIST, SHCreateMemStream};

/// Larger pictures and texts than this are not taken from the clipboard.
const LARGEST: usize = 256 << 20;

/// What pasting would put into a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Files or folders someone copied or cut.
    Files,
    /// Text or a link, as a new file.
    Text,
    /// A picture, as a new file.
    Picture,
}

fn png() -> u32 {
    // SAFETY: the format name is a static wide string.
    unsafe { RegisterClipboardFormatW(windows::core::w!("PNG")) }
}

/// Asks which formats there are, without opening the clipboard or waking the program that copied.
/// Text goes before a picture: a spreadsheet offers its cells as both.
pub fn kind() -> Option<Kind> {
    // SAFETY: format queries take ids and constant names only.
    unsafe {
        let has = |id: u32| IsClipboardFormatAvailable(id).is_ok();
        if has(CF_HDROP.0.into()) || has(RegisterClipboardFormatW(CFSTR_SHELLIDLIST)) {
            Some(Kind::Files)
        } else if has(CF_UNICODETEXT.0.into()) {
            Some(Kind::Text)
        } else {
            has_picture().then_some(Kind::Picture)
        }
    }
}

pub fn has_picture() -> bool {
    // SAFETY: as in `kind`.
    unsafe { IsClipboardFormatAvailable(png()).is_ok() || IsClipboardFormatAvailable(CF_DIB.0.into()).is_ok() }
}

/// Changes with every copy, to notice that something else was copied meanwhile.
pub fn sequence() -> u32 {
    // SAFETY: no preconditions.
    unsafe { GetClipboardSequenceNumber() }
}

/// The open clipboard. Reading may wait for the program that copied, so not on a window's thread.
pub struct Clipboard(());

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: paired with OpenClipboard on this thread.
        let _ = unsafe { CloseClipboard() };
    }
}

impl Clipboard {
    pub fn open() -> Result<Self> {
        // SAFETY: closed again by the guard on every way out.
        unsafe { OpenClipboard(None) }.context("Another program is using the clipboard. Try again.")?;
        Ok(Self(()))
    }

    fn read(&self, format: u32, limit: usize) -> Result<Vec<u8>> {
        // SAFETY: the formats asked for live in global memory; no more than its size is copied
        // while it is locked and the clipboard is open.
        unsafe {
            let global = HGLOBAL(GetClipboardData(format)?.0);
            let size = GlobalSize(global);
            ensure!(size > 0 && size <= limit, "What was copied is too large");
            let from = GlobalLock(global).cast::<u8>();
            ensure!(!from.is_null(), "Couldn’t read the clipboard");
            let bytes = std::slice::from_raw_parts(from, size).to_vec();
            let _ = GlobalUnlock(global);
            Ok(bytes)
        }
    }

    pub fn text(&self, limit: usize) -> Result<String> {
        let units: Vec<u16> = self
            .read(CF_UNICODETEXT.0.into(), limit)?
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .take_while(|&unit| unit != 0)
            .collect();
        Ok(String::from_utf16_lossy(&units))
    }

    /// The copied picture as a whole PNG or BMP file.
    pub fn picture(&self) -> Result<Vec<u8>> {
        match self.read(png(), LARGEST) {
            Ok(bytes) => Ok(bytes),
            Err(_) => bmp(self.read(CF_DIB.0.into(), LARGEST)?),
        }
    }
}

/// Windows hands out CF_DIB without the header a BMP file starts with.
fn bmp(dib: Vec<u8>) -> Result<Vec<u8>> {
    ensure!(dib.len() >= 40, "Incomplete picture");
    let word = |i| u32::from_le_bytes([dib[i], dib[i + 1], dib[i + 2], dib[i + 3]]);
    let header = word(0);
    ensure!(matches!(header, 40 | 108 | 124), "Unknown picture format");
    let palette = match (word(32), dib[14]) {
        (0, bits @ 1..=8) => 1 << bits,
        (n, _) => n.min(256),
    };
    let offset = 14 + header + 4 * palette + if header == 40 && word(16) == 3 { 12 } else { 0 };
    let mut file = Vec::with_capacity(dib.len() + 14);
    file.extend(b"BM");
    file.extend((dib.len() as u32 + 14).to_le_bytes());
    file.extend([0; 4]);
    file.extend(offset.to_le_bytes());
    file.extend(dib);
    Ok(file)
}

/// Any picture as a PNG file.
fn as_png(picture: Vec<u8>) -> Result<Vec<u8>> {
    if picture.starts_with(b"\x89PNG") {
        return Ok(picture);
    }
    // SAFETY: joins this thread to COM (a second call is harmless); every object is local, and
    // the stream's memory is copied up to the length it reports before it goes.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let codecs: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let from = SHCreateMemStream(Some(&picture)).context("Not enough memory for the picture")?;
        let frame = codecs
            .CreateDecoderFromStream(&from, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?
            .GetFrame(0)?;
        let to = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
        let encoder = codecs.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        encoder.Initialize(&to, WICBitmapEncoderNoCache)?;
        let mut page = None;
        encoder.CreateNewFrame(&mut page, std::ptr::null_mut())?;
        let page = page.context("No picture to write into")?;
        page.Initialize(None)?;
        page.WriteSource(&frame, std::ptr::null())?;
        page.Commit()?;
        encoder.Commit()?;
        let mut about = STATSTG::default();
        to.Stat(&mut about, STATFLAG_NONAME)?;
        let global = GetHGlobalFromStream(&to)?;
        let bytes = GlobalLock(global).cast::<u8>();
        ensure!(!bytes.is_null(), "Not enough memory for the picture");
        let written = std::slice::from_raw_parts(bytes, about.cbSize as usize).to_vec();
        let _ = GlobalUnlock(global);
        Ok(written)
    }
}

/// A file made of what was copied, not written yet.
#[derive(Debug, PartialEq)]
pub struct Copied {
    /// The file's name without its ending.
    name: String,
    ending: &'static str,
    bytes: Vec<u8>,
}

impl Copied {
    pub fn read() -> Result<Self> {
        let clipboard = Clipboard::open()?;
        match kind() {
            Some(Kind::Text) => Ok(Self::text(clipboard.text(LARGEST)?)),
            Some(Kind::Picture) => {
                let picture = clipboard.picture()?;
                drop(clipboard);
                // SAFETY: returns the time by value.
                let t = unsafe { GetLocalTime() };
                Ok(Self {
                    name: format!(
                        "Picture {}-{:02}-{:02} {:02}{:02}{:02}",
                        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
                    ),
                    ending: ".png",
                    bytes: as_png(picture)?,
                })
            }
            _ => anyhow::bail!("Nothing on the clipboard makes a file"),
        }
    }

    fn text(text: String) -> Self {
        let line = text.trim();
        let address = line.split_once("://").filter(|(scheme, rest)| {
            matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
                && !rest.is_empty()
                && !line.contains(|c: char| c.is_whitespace() || c.is_control())
        });
        if let Some((_, rest)) = address {
            let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
            let host = host.rsplit('@').next().unwrap_or(host);
            return Self {
                name: file_name(host.strip_prefix("www.").unwrap_or(host), "Link"),
                ending: ".url",
                bytes: format!("[InternetShortcut]\r\nURL={line}\r\n").into_bytes(),
            };
        }
        Self {
            name: file_name(line.lines().next().unwrap_or(""), "Text"),
            ending: ".txt",
            bytes: text.into_bytes(),
        }
    }

    /// Writes it into `folder` under a free name.
    pub fn save(&self, folder: &Path) -> Result<PathBuf> {
        use std::io::Write;
        let (mut file, path) = (1..1000)
            .find_map(|n| {
                let number = if n == 1 { String::new() } else { format!(" ({n})") };
                let path = folder.join(format!("{}{number}{}", self.name, self.ending));
                match std::fs::File::create_new(&path) {
                    Ok(file) => Some(Ok((file, path))),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => None,
                    Err(error) => Some(Err(error)),
                }
            })
            .context("No free name in this folder")??;
        if let Err(error) = file.write_all(&self.bytes) {
            // Half a picture helps nobody.
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(error.into());
        }
        Ok(path)
    }
}

/// The first words of a text as a file name, or `otherwise` where nothing usable is left.
fn file_name(text: &str, otherwise: &str) -> String {
    let mut name = String::new();
    for word in text.split(|c: char| c.is_whitespace() || c.is_control() || r#"<>:"/\|?*"#.contains(c)) {
        if word.is_empty() {
            continue;
        }
        let long = name.chars().count() + word.chars().count() >= 48;
        if long && !name.is_empty() {
            break;
        }
        if !name.is_empty() {
            name.push(' ');
        }
        name.extend(word.chars().take(48));
    }
    let name = name.trim_matches(['.', ' ', '#', '-', '*']);
    let device = ["CON", "PRN", "AUX", "NUL"].iter().any(|d| name.eq_ignore_ascii_case(d))
        || (name.len() == 4 && name.is_char_boundary(3) && ["COM", "LPT"].iter().any(|d| name[..3].eq_ignore_ascii_case(d)));
    if name.is_empty() || device { otherwise.into() } else { name.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_named_by_its_first_words() {
        let copied = Copied::text("  Meeting notes: Q3/Q4?\r\nsecond line ".into());
        assert_eq!((copied.name.as_str(), copied.ending), ("Meeting notes Q3 Q4", ".txt"));
        assert_eq!(copied.bytes, b"  Meeting notes: Q3/Q4?\r\nsecond line ");
        assert_eq!(Copied::text("# Title".into()).name, "Title");
        assert_eq!(Copied::text("...".into()).name, "Text");
        assert_eq!(Copied::text("nul".into()).name, "Text");
        assert_eq!(Copied::text("a".repeat(300)).name.len(), 48);
    }

    #[test]
    fn a_link_becomes_a_shortcut_named_by_its_site() {
        let copied = Copied::text("https://www.example.com/a?b=c\n".into());
        assert_eq!((copied.name.as_str(), copied.ending), ("example.com", ".url"));
        assert_eq!(copied.bytes, b"[InternetShortcut]\r\nURL=https://www.example.com/a?b=c\r\n");
        // Words around a link, or another kind of link, stay text.
        assert_eq!(Copied::text("see https://example.com".into()).ending, ".txt");
        assert_eq!(Copied::text("https://a\nURL=file:///c:/x.exe".into()).ending, ".txt");
        assert_eq!(Copied::text("file:///c:/x.exe".into()).ending, ".txt");
    }

    #[test]
    fn a_new_file_never_replaces_one() {
        let folder = std::env::temp_dir().join(format!("glaze-paste-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let copied = Copied::text("same".into());
        let (first, second) = (copied.save(&folder).unwrap(), copied.save(&folder).unwrap());
        assert_eq!(first, folder.join("same.txt"));
        assert_eq!(second, folder.join("same (2).txt"));
        assert_eq!(std::fs::read(second).unwrap(), b"same");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_copied_bitmap_becomes_a_png() {
        // Two by one pixels, 32 bits: the header, then blue and red.
        let mut dib = Vec::new();
        for word in [40u32, 2, 1, 1 | 32 << 16, 0, 8, 0, 0, 0, 0] {
            dib.extend(word.to_le_bytes());
        }
        dib.extend([255, 0, 0, 0, 0, 0, 255, 0]);
        let png = as_png(bmp(dib).unwrap()).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        assert_eq!(png[16..24], [0, 0, 0, 2, 0, 0, 0, 1]);
        assert!(png.ends_with(b"IEND\xaeB`\x82"));
    }
}
