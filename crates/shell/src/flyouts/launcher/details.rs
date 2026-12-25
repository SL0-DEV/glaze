//! The chosen file or clip, read off the UI thread for the pane beside the list: a picture or
//! the first lines, and a few facts.

use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use glaze_bars::flyouts::clipboard::{Entry, Kind};
use glaze_ui::Image;

use crate::widgets::time::{Stamp, date_label};

/// The most text shown, in bytes.
const TEXT: usize = 4096;

pub enum Source {
    File { path: String, directory: bool },
    Clip(Entry),
}

#[derive(Clone, Default)]
pub struct Details {
    pub picture: Option<Arc<Image>>,
    /// A copied picture as its file's bytes: only the UI thread has the decoder.
    pub encoded: Option<Vec<u8>>,
    pub text: Option<String>,
    pub facts: Vec<(&'static str, String)>,
}

/// The start of a lane for pictures: Windows' thumbnails want an STA.
pub fn start() {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    // SAFETY: COM for this thread, kept for its life.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
}

/// Reads `source`, its picture at most `side` px.
pub fn read(source: Source, side: u32) -> Details {
    match source {
        Source::File { path, directory } => file(&path, directory, side),
        Source::Clip(entry) => clip(&entry),
    }
}

fn file(path: &str, directory: bool, side: u32) -> Details {
    let place = Path::new(path);
    let mut facts = Vec::new();
    if let Some(parent) = place.parent().filter(|p| !p.as_os_str().is_empty()) {
        facts.push(("Where", parent.display().to_string()));
    }
    let known = std::fs::metadata(place).ok();
    let kind = place.extension().map(|e| e.to_string_lossy().to_uppercase());
    facts.push(("Kind", if directory { "Folder".into() } else { kind.map_or("File".into(), |k| format!("{k} file")) }));
    if directory {
        // Counting stops early: a folder of a million files must not keep the pane waiting.
        const MOST: usize = 5000;
        if let Ok(entries) = std::fs::read_dir(place) {
            let count = entries.take(MOST).count();
            facts.push(("Holds", if count == MOST { format!("Over {MOST} items") } else { format!("{count} {}", if count == 1 { "item" } else { "items" }) }));
        }
    } else if let Some(known) = &known {
        facts.push(("Size", size(known.len())));
    }
    if let Some(at) = known.as_ref().and_then(|m| m.modified().ok()) {
        facts.push(("Changed", when(at)));
    }
    let text = (!directory).then(|| first_lines(place)).flatten();
    let picture = if text.is_some() { None } else { picture(path, side) };
    Details { picture, encoded: None, text, facts }
}

fn clip(entry: &Entry) -> Details {
    let mut facts = Vec::new();
    if let Some(at) = entry.at {
        facts.push(("Copied", when(SystemTime::UNIX_EPOCH + std::time::Duration::from_millis(at))));
    }
    if matches!(entry.kind, Kind::Text | Kind::Link) {
        let lines = entry.text.lines().count();
        let count = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        facts.push(("Length", format!("{}, {}", count(entry.text.chars().count(), "character"), count(lines, "line"))));
    }
    if let Some((_, gone)) = super::link::cleaned(&entry.text).filter(|_| entry.kind == Kind::Link) {
        facts.push(("Trackers", gone.join(", ")));
    }
    let encoded = entry.image.as_deref().and_then(data_url);
    let text = encoded.is_none().then(|| entry.text.clone());
    Details { picture: None, encoded, text, facts }
}

/// The beginning of a text file, by its name and with no zero byte in it.
fn first_lines(path: &Path) -> Option<String> {
    use std::io::Read;
    const PLAIN: &str = "txt md log csv tsv json jsonc toml yaml yml ini cfg conf env xml html css scss js mjs ts tsx jsx rs py rb go java kt \
        c h cpp hpp cs swift php sh bash ps1 psm1 bat cmd sql lua vim gitignore lock srt tex";
    let extension = path.extension().unwrap_or(path.file_name()?).to_string_lossy().to_lowercase();
    PLAIN.split_whitespace().any(|known| known == extension.trim_start_matches('.')).then_some(())?;
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(TEXT as u64).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || bytes.contains(&0) {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').trim_end_matches('\u{fffd}').replace('\t', "    "))
}

/// Windows' thumbnail of a file, or its icon.
pub fn picture(path: &str, side: u32) -> Option<Arc<Image>> {
    image(glaze_bars::icons::thumbnail(path, side)?)
}

/// The preview of what is inside a file, or its icon at `icon` px.
pub fn preview(path: &str, side: u32, icon: u32) -> Option<Arc<Image>> {
    image(glaze_bars::icons::preview(path, side, icon)?)
}

/// The icon of a program or file in `side` px.
pub fn icon(path: &str, side: u32) -> Option<Arc<Image>> {
    image(glaze_bars::icons::app_icon(path, side)?)
}

fn image((width, height, mut pixels): (u32, u32, Vec<u8>)) -> Option<Arc<Image>> {
    // Old icons come without any transparency at all.
    let (each, _) = pixels.as_chunks_mut::<4>();
    if each.iter().all(|p| p[3] == 0) {
        each.iter_mut().for_each(|p| p[3] = 255);
    }
    Some(Arc::new(Image { width, height, pixels }))
}

/// The bytes of a `data:image/...;base64,...` address.
fn data_url(address: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let (_, text) = address.strip_prefix("data:")?.split_once(";base64,")?;
    base64::engine::general_purpose::STANDARD.decode(text).ok()
}

pub fn size(bytes: u64) -> String {
    let units = [("TB", 1u64 << 40), ("GB", 1 << 30), ("MB", 1 << 20), ("KB", 1 << 10)];
    match units.iter().find(|(_, scale)| bytes >= *scale) {
        Some((unit, scale)) => format!("{:.1} {unit}", bytes as f64 / *scale as f64),
        None => format!("{bytes} bytes"),
    }
}

/// "Today at 14:05", "Yesterday at 9:30", a date before that.
pub fn when(at: SystemTime) -> String {
    let ms = at.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let (then, now) = (Stamp::at(ms), Stamp::now());
    let clock = then.clock(&glaze_bars::clock::preferences(), false);
    match now.date.ordinal() - then.date.ordinal() {
        0 => format!("Today at {clock}"),
        1 => format!("Yesterday at {clock}"),
        _ => format!("{} at {clock}", date_label(then.date, false)),
    }
}
