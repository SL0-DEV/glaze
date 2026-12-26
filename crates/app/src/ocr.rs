//! Offline Windows recognition. Run on a worker. Coordinates always refer to the input image.
use anyhow::{Context, Result, ensure};
use glaze_ui::{Image, Rect};
use windows::{
    Globalization::Language,
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};

#[derive(Clone, Debug)]
pub struct Word {
    pub line: usize,
    pub text: String,
    pub bounds: Rect,
}

/// Windows' components on this worker, for as long as it is kept. Held over many pictures, they
/// aren't set up again for each.
pub struct Apartment(std::marker::PhantomData<*const ()>);
impl Apartment {
    pub fn enter() -> Result<Self> {
        // SAFETY: balanced by the drop, on the same thread: a `!Send` value stays there.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self(std::marker::PhantomData))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balances the successful initialization on this worker.
        unsafe { RoUninitialize() };
    }
}

pub fn recognize(image: &Image) -> Result<Vec<Word>> {
    let _apartment = Apartment::enter()?;
    let engine = OcrEngine::TryCreateFromUserProfileLanguages().with_context(|| {
        let language = Language::CurrentInputMethodLanguageTag().map(|s| s.to_string()).unwrap_or_else(|_|"your language".into());
        format!("Install basic typing for {language} in Windows Settings → Time & language → Language options, then try again.")
    })?;
    let max = OcrEngine::MaxImageDimension()?;
    let reduced;
    let source = if image.width.max(image.height) > max {
        let k = max as f64 / image.width.max(image.height) as f64;
        reduced = crate::picture::cover(
            image,
            (image.width as f64 * k).round().max(1.) as u32,
            (image.height as f64 * k).round().max(1.) as u32,
        );
        &reduced
    } else {
        image
    };
    let writer = DataWriter::new()?;
    writer.WriteBytes(&source.pixels)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &writer.DetachBuffer()?,
        BitmapPixelFormat::Bgra8,
        source.width as i32,
        source.height as i32,
    )?;
    let result = engine.RecognizeAsync(&bitmap)?.join()?;
    let (sx, sy) = (
        image.width as f32 / source.width as f32,
        image.height as f32 / source.height as f32,
    );
    let mut words = Vec::new();
    for (line, row) in result.Lines()?.into_iter().enumerate() {
        for word in row.Words()? {
            let r = word.BoundingRect()?;
            words.push(Word {
                line,
                text: word.Text()?.to_string(),
                bounds: Rect::new(r.X * sx, r.Y * sy, r.Width * sx, r.Height * sy),
            });
        }
    }
    Ok(words)
}

/// A user-requested copy should explain why the clipboard did not change.
/// A search can call recognize directly and cache empty results.
pub fn read(image: &Image) -> Result<Vec<Word>> {
    let words = recognize(image)?;
    ensure!(
        !words.is_empty(),
        "No text found. Try a clearer picture or a smaller area."
    );
    Ok(words)
}

pub fn text(words: &[Word]) -> String {
    let mut line = None;
    let mut result = String::new();
    for word in words {
        if line.is_some() {
            result.push(if line == Some(word.line) { ' ' } else { '\n' });
        }
        result.push_str(&word.text);
        line = Some(word.line);
    }
    result
}

/// Each action copies just one useful part of the recognized text.
pub fn snippets(words: &[Word]) -> Vec<(&'static str, String)> {
    let mut found = vec![];
    let sensitive = private(words);
    for word in words {
        let s = word.text.trim_matches(['(', ')', ',', ';', '.', ':', '<', '>']);
        let kind = if s.starts_with("https://") || s.starts_with("http://") || s.starts_with("www.") {
            "link"
        } else if s.split_once('@').is_some_and(|(a, b)| !a.is_empty() && b.contains('.')) {
            "email"
        } else if (4..=8).contains(&s.len())
            && s.bytes().all(|c| c.is_ascii_digit())
            && !sensitive.iter().any(|d| !d.bounds.intersect(word.bounds).is_empty())
        {
            "code"
        } else {
            continue;
        };
        let entry = (kind, s.to_string());
        if !found.contains(&entry) {
            found.push(entry);
        }
        if found.len() == 8 {
            break;
        }
    }
    found
}
/// One proposed solid cover. Keep these local, even when an assistant is enabled.
#[derive(Debug)]
pub struct Detail {
    pub kind: &'static str,
    pub bounds: Rect,
    pub selected: bool,
}

fn card(digits: &str) -> bool {
    (13..=19).contains(&digits.len())
        && digits
            .bytes()
            .rev()
            .enumerate()
            .map(|(i, c)| {
                let n = u32::from(c - b'0') * (1 + (i % 2) as u32);
                n / 10 + n % 10
            })
            .sum::<u32>()
            % 10
            == 0
}

pub fn private(words: &[Word]) -> Vec<Detail> {
    let mut details = vec![];
    for row in words.chunk_by(|a, b| a.line == b.line) {
        let mut i = 0;
        while i < row.len() {
            let start = i;
            let s = &row[i].text;
            i += 1;
            let lower = s.to_ascii_lowercase();
            let kind = if s.contains('@') || row.get(i).is_some_and(|w| w.text.starts_with('@')) {
                if !s.contains('@') {
                    i += 1;
                }
                if row[i - 1].text.ends_with('@') && i < row.len() {
                    i += 1;
                }
                Some("Email")
            } else if [
                "api_key", "apikey", "api-key", "token", "password", "bearer", "secret", "key:",
            ]
            .iter()
            .any(|p| lower.starts_with(p))
                || lower.starts_with("sk-")
                || lower.starts_with("ghp_")
                || (s.len() >= 20
                    && s.bytes().any(|c| c.is_ascii_digit())
                    && s.bytes().any(|c| c.is_ascii_alphabetic()))
            {
                i = row.len();
                Some("Key or token")
            } else if numeric(s) {
                while i < row.len() && numeric(&row[i].text) {
                    i += 1;
                }
                let digits: String = row[start..i]
                    .iter()
                    .flat_map(|w| w.text.chars())
                    .filter_map(|c| match c {
                        'I' | 'l' | '|' => Some('1'),
                        'O' => Some('0'),
                        '0'..='9' => Some(c),
                        _ => None,
                    })
                    .collect();
                if card(&digits) {
                    Some("Card number")
                } else if (7..=15).contains(&digits.len()) {
                    Some("Phone number")
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(kind) = kind {
                let bounds = row[start..i].iter().map(|w| w.bounds).reduce(Rect::union).unwrap();
                details.push(Detail {
                    kind,
                    bounds: bounds.inflate((bounds.height() * 0.16).max(3.)),
                    selected: true,
                });
            }
        }
    }
    details
}

fn numeric(s: &str) -> bool {
    s.chars().all(|c| c.is_ascii_digit() || " +()-.Il|O".contains(c))
}
