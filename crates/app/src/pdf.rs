//! PDF pages, drawn by Windows' own PDF component, and the words in them: those the document
//! carries, and those Windows' text recognition reads off a page.
use crate::ocr;
use anyhow::{Context, Result, ensure};
use glaze_ui::Image;
use std::path::Path;
use windows::{
    Data::Pdf::{PdfDocument, PdfPage, PdfPageRenderOptions},
    Storage::Streams::{DataReader, IRandomAccessStream, InMemoryRandomAccessStream},
    Win32::{
        Foundation::ERROR_WRONG_PASSWORD,
        Storage::IndexServer::{
            CHUNK_NO_BREAK, CHUNK_TEXT, FILTER_E_END_OF_CHUNKS, FILTER_S_LAST_TEXT, IFILTER_INIT_APPLY_INDEX_ATTRIBUTES,
            IFilter, STAT_CHUNK,
        },
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IStream, STGM_READ, STGM_SHARE_DENY_NONE},
            WinRT::*,
        },
        UI::Shell::{PropertiesSystem::IInitializeWithStream, SHCreateStreamOnFileEx},
    },
    core::{GUID, HRESULT, HSTRING, Interface, PWSTR},
};

/// How wide a page is drawn for reading its words.
pub const READ_AT: u32 = 1800;
/// The component Windows' own search reads PDFs with.
const WORDS: GUID = GUID::from_u128(0x6c337b26_3e38_4f98_813b_fba18bab64f5);

/// A document as the opening thread hands it over: the component may be used from any thread.
pub struct Loaded {
    document: PdfDocument,
    /// The size of each page, in design pixels at 100 %.
    pub sizes: Vec<(f32, f32)>,
}
// SAFETY: PdfDocument is an agile, free-threaded Windows Runtime class.
unsafe impl Send for Loaded {}
// SAFETY: as above.
unsafe impl Sync for Loaded {}

/// Lets this thread use Windows' components.
pub fn start() {
    // SAFETY: a worker thread of this app; the apartment lasts as long as the thread.
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
}

/// The file, read as it goes, without keeping others from writing it or putting another in its place.
fn stream(path: &Path) -> Result<IStream> {
    // SAFETY: the path outlives the call.
    Ok(unsafe { SHCreateStreamOnFileEx(&HSTRING::from(path), (STGM_READ | STGM_SHARE_DENY_NONE).0, 0, false, None)? })
}

/// `None` when the document asks for a password, or for another one.
pub fn load(path: &Path, password: Option<&str>) -> Result<Option<Loaded>> {
    start();
    // SAFETY: the stream is counted.
    let stream: IRandomAccessStream = unsafe { CreateRandomAccessStreamOverStream(&stream(path)?, BSOS_DEFAULT)? };
    let load = match password {
        Some(password) => PdfDocument::LoadFromStreamWithPasswordAsync(&stream, &HSTRING::from(password))?.join(),
        None => PdfDocument::LoadFromStreamAsync(&stream)?.join(),
    };
    let document = match load {
        Err(error) if error.code() == ERROR_WRONG_PASSWORD.to_hresult() => return Ok(None),
        document => document.with_context(|| {
            // The newest way of locking a PDF is one Windows' reader doesn't know.
            let locked = std::fs::read(path).is_ok_and(|b| b.windows(8).any(|w| w == b"/Encrypt"));
            if locked { "This PDF is locked in a way Windows can’t open yet. A web browser can." } else { "Windows can’t read this PDF. It may be damaged." }
        })?,
    };
    let count = document.PageCount()?;
    ensure!(count > 0, "This PDF has no pages.");
    let size = |i| -> Result<(f32, f32)> {
        let size = document.GetPage(i)?.Size()?;
        Ok((size.Width.max(1.0), size.Height.max(1.0)))
    };
    let sizes = (0..count).map(size).collect::<Result<_>>()?;
    Ok(Some(Loaded { document, sizes }))
}

impl Loaded {
    pub fn pages(&self) -> usize {
        self.sizes.len()
    }
    pub fn page(&self, page: usize) -> Result<PdfPage> {
        Ok(self.document.GetPage(page as u32)?)
    }
    /// The words of some pages, each under its number.
    pub fn text(&self, from: usize, count: usize) -> Result<String> {
        let mut out = String::new();
        for page in from..self.pages().min(from.saturating_add(count)) {
            let words = ocr::recognize(&self.draw(page, READ_AT)?)?;
            out.push_str(&format!("[Page {}]\n{}\n\n", page + 1, ocr::text(&words)));
        }
        Ok(out)
    }
    /// A page's picture, this wide.
    pub fn draw(&self, page: usize, width: u32) -> Result<Image> {
        let page = self.page(page)?;
        let options = PdfPageRenderOptions::new()?;
        options.SetDestinationWidth(width)?;
        // Windows' BMP encoder: no time spent on compressing what is read back at once.
        options.SetBitmapEncoderId(GUID::from_u128(0x69be8bb4_d66d_47c8_865a_ed1589433782))?;
        let stream = InMemoryRandomAccessStream::new()?;
        page.RenderWithOptionsToStreamAsync(&stream, &options)?.join()?;
        let size = u32::try_from(stream.Size()?)?;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        reader.LoadAsync(size)?.join()?;
        let mut bytes = vec![0; size as usize];
        reader.ReadBytes(&mut bytes)?;
        bitmap(&bytes)
    }
}

/// The words a PDF carries as text, up to about `most` bytes of them. A scan has none.
pub fn written(path: &Path, most: usize) -> Result<String> {
    start();
    let mut out = String::new();
    // SAFETY: Windows' own component, by its id, on this thread; every buffer outlives its call.
    unsafe {
        let reader: IFilter = CoCreateInstance(&WORDS, None, CLSCTX_INPROC_SERVER)?;
        reader.cast::<IInitializeWithStream>()?.Initialize(&stream(path)?, STGM_READ.0)?;
        HRESULT(reader.Init(IFILTER_INIT_APPLY_INDEX_ATTRIBUTES.0 as u32, &[], &mut 0)).ok()?;
        let mut piece = STAT_CHUNK::default();
        let mut buffer = vec![0; 8192];
        while out.len() < most {
            let answer = HRESULT(reader.GetChunk(&mut piece));
            if answer == FILTER_E_END_OF_CHUNKS {
                break;
            }
            answer.ok()?;
            if piece.flags != CHUNK_TEXT {
                continue;
            }
            if piece.breakType != CHUNK_NO_BREAK {
                out.push('\n');
            }
            while out.len() < most {
                let mut count = buffer.len() as u32;
                let answer = HRESULT(reader.GetText(&mut count, PWSTR(buffer.as_mut_ptr())));
                // No more of it, or none.
                if answer.is_err() {
                    break;
                }
                out.push_str(&String::from_utf16_lossy(&buffer[..buffer.len().min(count as usize)]));
                if answer == FILTER_S_LAST_TEXT {
                    break;
                }
            }
        }
    }
    Ok(out)
}

/// The pixels of a BMP file with 24 or 32 bits each.
fn bitmap(b: &[u8]) -> Result<Image> {
    let word = |at: usize| -> Result<i32> { Ok(i32::from_le_bytes(b.get(at..at + 4).context("no picture arrived")?.try_into()?)) };
    let (start, width, height) = (word(10)? as usize, word(18)?, word(22)?);
    let depth = (word(26)? as u32 >> 16) as usize / 8;
    ensure!(width > 0 && height != 0 && matches!(depth, 3 | 4), "an unexpected picture arrived");
    let (w, h) = (width as usize, height.unsigned_abs() as usize);
    let stride = (w * depth).next_multiple_of(4);
    let rows = b.get(start..start + stride * h).context("no picture arrived")?;
    let mut pixels = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let y = if height > 0 { h - 1 - y } else { y };
        for p in rows[y * stride..][..w * depth].chunks_exact(depth) {
            pixels.extend([p[0], p[1], p[2], 255]);
        }
    }
    Ok(Image { width: w as u32, height: h as u32, pixels })
}
