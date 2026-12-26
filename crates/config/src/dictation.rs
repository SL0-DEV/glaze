//! Writing down what is said (docs/dictation.md): the choices, and where its files are.
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayoutList, HKL};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DictationConfig {
    /// Ctrl and the Windows key listen for as long as they are held, and with Space until nothing
    /// more is said.
    pub shortcut: bool,
    /// Unset: the one for what is written on this PC, see [`Self::model`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<SpeechModel>,
    /// What is spoken, as its two-letter code. Unset, or not known to the model: it is heard each
    /// time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Written as if typed: without "um", repeated words and what was taken back, with new lines,
    /// lists and numbers where they are spoken.
    pub tidy: bool,
    /// How the person writes names and words, one on each line; "cloud code = Claude Code" writes
    /// the second where the first is heard.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub words: String,
    /// Without the keys held it ends by itself after this many seconds without a voice; 0 never.
    #[serde(skip_serializing_if = "is_usual")]
    pub pause: u8,
}

const PAUSE: u8 = 5;

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde asks with a reference")]
fn is_usual(pause: &u8) -> bool {
    *pause == PAUSE
}

impl Default for DictationConfig {
    fn default() -> Self {
        Self { shortcut: false, model: None, language: None, tidy: true, words: String::new(), pause: PAUSE }
    }
}

impl DictationConfig {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The one that understands. The quick one knows Arabic from the news: of a dialect it makes
    /// other words. Who has an Arabic keyboard gets the larger one, on a PC that keeps up with it.
    pub fn model(&self) -> SpeechModel {
        static USUAL: std::sync::LazyLock<SpeechModel> = std::sync::LazyLock::new(|| match writes_arabic() && is_fast() {
            true => SpeechModel::Accurate,
            false => SpeechModel::Quick,
        });
        self.model.unwrap_or_else(|| *USUAL)
    }

    /// The language to tell the model.
    pub fn spoken(&self) -> Option<&str> {
        self.language.as_deref().filter(|code| self.model().knows(code))
    }

    /// Each of [`Self::words`]: what is heard, where that isn't nearly the same, and what is written.
    pub fn spellings(&self) -> impl Iterator<Item = (Option<&str>, &str)> {
        let lines = self.words.lines().map(|line| line.split_once('=').map_or((None, line), |(heard, written)| (Some(heard.trim()), written)));
        lines.map(|(heard, written)| (heard, written.trim())).filter(|(_, written)| !written.is_empty())
    }
}

fn writes_arabic() -> bool {
    const ARABIC: usize = 0x01;
    let mut layouts = [HKL::default(); 32];
    // SAFETY: fills at most the slice it is given.
    let count = unsafe { GetKeyboardLayoutList(Some(&mut layouts)) }.clamp(0, 32) as usize;
    layouts[..count].iter().any(|layout| layout.0 as usize & 0x3ff == ARABIC)
}

/// It needs 1.6 GB while one speaks, and four cores to be done soon after.
fn is_fast() -> bool {
    let mut memory = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a structure of the size it says.
    let known = unsafe { GlobalMemoryStatusEx(&mut memory) }.is_ok();
    known && memory.ullTotalPhys > 7 << 30 && std::thread::available_parallelism().is_ok_and(|cores| cores.get() >= 8)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeechModel {
    /// 14 languages, English and Arabic among them, faster than one speaks on any PC.
    Quick,
    /// The same languages with fewer mistakes, and dialects of Arabic, for a fast PC.
    Accurate,
    /// 99 languages.
    Languages,
}

impl SpeechModel {
    pub const ALL: [Self; 3] = [Self::Quick, Self::Accurate, Self::Languages];

    /// Its file in [`folder`].
    pub fn file(self) -> &'static str {
        match self {
            Self::Quick => "cohere-transcribe-2.0-nano.gguf",
            Self::Accurate => "cohere-transcribe-2.0.gguf",
            Self::Languages => "whisper-small.gguf",
        }
    }

    pub fn bytes(self) -> u64 {
        match self {
            Self::Quick => 334_728_224,
            Self::Accurate => 1_404_711_296,
            Self::Languages => 171_630_656,
        }
    }

    /// Whether it was taught the language with this code.
    pub fn knows(self, language: &str) -> bool {
        const TAUGHT: [&str; 14] = ["ar", "de", "el", "en", "es", "fr", "it", "ja", "ko", "nl", "pl", "pt", "vi", "zh"];
        self == Self::Languages || TAUGHT.contains(&language)
    }

    /// What is still to be fetched before it can be used, in bytes.
    pub fn missing(self) -> u64 {
        let dir = folder().unwrap_or_default();
        let engine = if dir.join(ENGINE).is_dir() { 0 } else { ENGINE_BYTES };
        engine + if dir.join(self.file()).is_file() { 0 } else { self.bytes() }
    }

    pub fn is_here(self) -> bool {
        self.missing() == 0
    }
}

/// The folder with the program that runs the models. A new version of it has another name.
pub const ENGINE: &str = "engine-0.6.0";
/// The size of its download.
pub const ENGINE_BYTES: u64 = 20_096_541;

/// Where they are, for this person on this PC.
pub fn folder() -> Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(local).join("glaze").join("speech"))
}

/// The space they take.
pub fn size() -> u64 {
    fn of(dir: &std::path::Path) -> u64 {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries
            .map(|entry| match entry.metadata() {
                Ok(about) if about.is_dir() => of(&entry.path()),
                Ok(about) => about.len(),
                Err(_) => 0,
            })
            .sum()
    }
    folder().map_or(0, |dir| of(&dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_file_reads_and_an_untouched_choice_is_not_written() {
        let config = crate::Config::parse("{}").unwrap();
        assert_eq!(config.dictation, DictationConfig::default());
        assert!(!serde_json::to_string(&config).unwrap().contains("dictation"));
        let config = crate::Config::parse(r#"{"dictation":{"shortcut":true,"model":"languages","language":"ar"}}"#).unwrap();
        assert!(config.dictation.shortcut && config.dictation.tidy);
        let words = DictationConfig { words: "Glaze\n\n cloud code = Claude Code\r\nx =\n".into(), ..Default::default() };
        assert_eq!(words.spellings().collect::<Vec<_>>(), [(None, "Glaze"), (Some("cloud code"), "Claude Code")]);
        assert_eq!((config.dictation.model, config.dictation.language.as_deref()), (Some(SpeechModel::Languages), Some("ar")));
    }

    #[test]
    fn a_language_the_model_was_not_taught_is_heard_instead() {
        let mut config = DictationConfig { language: Some("tr".into()), ..Default::default() };
        assert_eq!(config.spoken(), None);
        config.model = Some(SpeechModel::Languages);
        assert_eq!(config.spoken(), Some("tr"));
    }
}
