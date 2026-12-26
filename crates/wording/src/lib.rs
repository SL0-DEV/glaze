//! Makes dictated words read as if they had been typed (docs/dictation.md): the person's own
//! spellings, without "um" and what was taken back, new lines and lists where they were spoken, and
//! the marks of the script. All of it on this PC, by fixed rules; a small model helps with English.
use regex::Regex;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a fixed pattern")
}

/// A pattern that is read once.
macro_rules! regex {
    ($pattern:expr) => {{
        static REGEX: std::sync::LazyLock<::regex::Regex> = std::sync::LazyLock::new(|| crate::regex($pattern));
        &*REGEX
    }};
}

mod cleaner;
mod lists;
mod rules;

pub use cleaner::{Cleaner, FILES};
pub use rules::{Spelling, is_english, spell};

/// The text without what nobody would type. `cleaner` helps where [`is_english`]; without it, or
/// when it fails, the rules still do their part.
pub fn tidy(text: &str, cleaner: Option<&Cleaner>, spellings: &[Spelling]) -> String {
    let known = cleaner::Known::new(spellings.iter().map(|spelling| spelling.written));
    let cleaned = cleaner.and_then(|cleaner| cleaner.clean(&rules::taken_back(text), &known).ok());
    rules::tidy(&cleaned.map_or_else(|| text.to_owned(), |text| rules::left_marks(&text)))
}
