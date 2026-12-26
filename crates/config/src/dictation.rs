//! Writing down what is said (docs/dictation.md): the choices, and where its files are.
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DictationConfig {
    /// Win+H starts it, instead of Windows' voice typing.
    pub shortcut: bool,
    pub model: SpeechModel,
    /// What is spoken, as its two-letter code. Unset, or not known to the model: it is heard each
    /// time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Leaves out "um", repeated words and false starts, with a model that can.
    pub tidy: bool,
}

impl Default for DictationConfig {
    fn default() -> Self {
        Self { shortcut: false, model: SpeechModel::default(), language: None, tidy: true }
    }
}

impl DictationConfig {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The language to tell the model.
    pub fn spoken(&self) -> Option<&str> {
        self.language.as_deref().filter(|code| self.model.knows(code))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeechModel {
    /// 14 languages, English and Arabic among them, faster than one speaks on any PC.
    #[default]
    Quick,
    /// The same languages with fewer mistakes, for a fast PC.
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
        assert_eq!((config.dictation.model, config.dictation.language.as_deref()), (SpeechModel::Languages, Some("ar")));
    }

    #[test]
    fn a_language_the_model_was_not_taught_is_heard_instead() {
        let mut config = DictationConfig { language: Some("tr".into()), ..Default::default() };
        assert_eq!(config.spoken(), None);
        config.model = SpeechModel::Languages;
        assert_eq!(config.spoken(), Some("tr"));
    }
}
