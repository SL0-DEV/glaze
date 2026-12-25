//! The clipboard history for the launcher's dashboard layout (docs/bars.md, "Launcher"), on the
//! `clipboard` lane (STA), through `Windows.ApplicationModel.DataTransfer.Clipboard`: Windows' own
//! history (Win+V). It answers an unpackaged process on build 26300 (`examples/winrt-spike.rs`),
//! so there's no history of our own to keep. Picking an entry makes it the clipboard's content;
//! the user pastes it.

use serde::Serialize;
use windows::ApplicationModel::DataTransfer::{
    Clipboard, ClipboardHistoryItem, ClipboardHistoryItemsResultStatus, StandardDataFormats,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

/// The longest text an entry carries.
const PREVIEW: usize = 2000;
/// The most entries listed.
const ENTRIES: usize = 25;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    Link,
    Image,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub kind: Kind,
    /// The text (cut to a preview), or the formats it has.
    pub text: String,
    /// A small image, as a `data:` URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Text that keeps its look when it is pasted.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub styled: bool,
    /// When it was copied, in milliseconds since the epoch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct History {
    /// Clipboard history is on in Settings.
    pub enabled: bool,
    pub entries: Vec<Entry>,
}

/// The first `PREVIEW` characters, whole.
pub fn preview(text: &str) -> String {
    let trimmed = text.trim();
    match trimmed.char_indices().nth(PREVIEW) {
        Some((at, _)) => format!("{}…", &trimmed[..at]),
        None => trimmed.to_owned(),
    }
}

/// Whether a text entry is a link.
pub fn is_link(text: &str) -> bool {
    let text = text.trim();
    !text.contains(char::is_whitespace)
        && (text.starts_with("https://") || text.starts_with("http://"))
}

/// One entry held on to, whatever happens to the history meanwhile.
pub struct Clip(ClipboardHistoryItem);

impl Clip {
    /// Makes it the clipboard's content.
    pub fn put(&self) -> Result<(), String> {
        Clipboard::SetHistoryItemAsContent(&self.0).map(|_| ()).map_err(|e| e.to_string())
    }

    /// All of its text, if it is one.
    pub fn text(&self) -> Option<String> {
        let content = self.0.Content().ok()?;
        content.Contains(&StandardDataFormats::Text().ok()?).ok()?.then_some(())?;
        Some(content.GetTextAsync().ok()?.join().ok()?.to_string())
    }

    /// Its beginning, or what it is.
    pub fn name(&self) -> String {
        self.text().map_or_else(|| "Picture".into(), |text| preview(&text))
    }
}

pub struct ClipboardLane;

impl ClipboardLane {
    pub fn new() -> Self {
        // SAFETY: COM for this thread (STA), kept for its life.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self
    }

    fn items(&self) -> Option<Vec<ClipboardHistoryItem>> {
        let result = Clipboard::GetHistoryItemsAsync().ok()?.join().ok()?;
        if result.Status().ok()? != ClipboardHistoryItemsResultStatus::Success {
            return None;
        }
        Some(result.Items().ok()?.into_iter().take(ENTRIES).collect())
    }

    pub fn read(&self) -> History {
        let enabled = Clipboard::IsHistoryEnabled().unwrap_or(false);
        let entries = if enabled {
            self.items()
                .unwrap_or_default()
                .iter()
                .filter_map(entry)
                .collect()
        } else {
            Vec::new()
        };
        History { enabled, entries }
    }

    /// Makes entry `index` (as `read` listed it) the clipboard's content.
    pub fn paste(&self, index: usize) -> Result<(), String> {
        self.take(&[index])?.iter().try_for_each(Clip::put)
    }

    /// The entries at `which` places (as `read` listed them), in that order.
    pub fn take(&self, which: &[usize]) -> Result<Vec<Clip>, String> {
        let items = self.items().ok_or("the clipboard history isn't available")?;
        let gone = || "that entry is gone".to_owned();
        which.iter().map(|&at| items.get(at).cloned().map(Clip).ok_or_else(gone)).collect()
    }

    /// The whole texts at `which` places.
    pub fn texts(&self, which: &[usize]) -> Result<Vec<String>, String> {
        let text = |clip: &Clip| clip.text().ok_or_else(|| "only texts go together".to_owned());
        self.take(which)?.iter().map(text).collect()
    }

    /// Takes entry `index` (as `read` listed it) out of the history.
    pub fn delete(&self, index: usize) -> Result<(), String> {
        let items = self.items().ok_or("the clipboard history isn't available")?;
        let item = items.get(index).ok_or("that entry is gone")?;
        match Clipboard::DeleteItemFromHistory(item) {
            Ok(true) => Ok(()),
            Ok(false) => Err("Windows kept that entry".into()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Windows counts 100 ns steps from 1601.
fn epoch_ms(ticks: i64) -> Option<u64> {
    const FROM_1601: i64 = 11_644_473_600_000;
    u64::try_from(ticks / 10_000 - FROM_1601).ok()
}

fn entry(item: &ClipboardHistoryItem) -> Option<Entry> {
    let content = item.Content().ok()?;
    let at = item.Timestamp().ok().and_then(|t| epoch_ms(t.UniversalTime));
    let has = |format: windows::core::Result<windows::core::HSTRING>| {
        format.and_then(|f| content.Contains(&f)).unwrap_or(false)
    };
    if has(StandardDataFormats::Text()) {
        let text = content.GetTextAsync().ok()?.join().ok()?.to_string();
        return Some(Entry {
            kind: if is_link(&text) {
                Kind::Link
            } else {
                Kind::Text
            },
            text: preview(&text),
            image: None,
            styled: has(StandardDataFormats::Html()) || has(StandardDataFormats::Rtf()),
            at,
        });
    }
    if has(StandardDataFormats::Bitmap()) {
        return Some(Entry {
            kind: Kind::Image,
            text: "Image".into(),
            image: bitmap(&content),
            styled: false,
            at,
        });
    }
    let formats: Vec<String> = content
        .AvailableFormats()
        .ok()?
        .into_iter()
        .map(|f| f.to_string())
        .collect();
    Some(Entry {
        kind: Kind::Other,
        text: formats.join(", "),
        image: None,
        styled: false,
        at,
    })
}

/// The bitmap as a `data:` URL, when it's small enough to preview.
fn bitmap(content: &windows::ApplicationModel::DataTransfer::DataPackageView) -> Option<String> {
    let stream = content
        .GetBitmapAsync()
        .ok()?
        .join()
        .ok()?
        .OpenReadAsync()
        .ok()?
        .join()
        .ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > 2 << 20 {
        return None;
    }
    let mime = stream
        .ContentType()
        .map(|t| t.to_string())
        .ok()
        .filter(|t| t.starts_with("image/"))
        .unwrap_or_else(|| "image/png".into());
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    reader.LoadAsync(size as u32).ok()?.join().ok()?;
    let mut bytes = vec![0u8; size as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    Some(format!(
        "data:{mime};base64,{}",
        crate::tray_host::base64(&bytes)
    ))
}


impl Default for ClipboardLane {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_cut_long_text_on_a_character() {
        assert_eq!(preview("  hello \n"), "hello");
        let long = "é".repeat(PREVIEW + 10);
        let cut = preview(&long);
        assert_eq!(cut.chars().count(), PREVIEW + 1);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn a_copy_time_counts_from_1970() {
        assert_eq!(epoch_ms(116_444_736_000_000_000), Some(0));
        assert_eq!(epoch_ms(133_801_632_000_000_000), Some(1_735_689_600_000));
        assert_eq!(epoch_ms(0), None);
    }

    #[test]
    fn links_are_single_urls() {
        assert!(is_link("https://example.com/a?b=c"));
        assert!(!is_link("see https://example.com"));
        assert!(!is_link("example.com"));
    }
}
