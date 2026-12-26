//! How well what is typed fits a result, and what the launcher learned from earlier choices.
//!
//! A name matches in this order: whole, its beginning, the beginning of a word, initials
//! ("vsc"), the beginnings of several words ("vi co"), somewhere inside, a search word, words in
//! any order, then typos and scattered letters. Accents and capitals never matter. Choosing a
//! result for `wha` lifts it for `w`, `wh`, `wha` and `what` from then on, above other fits but
//! never above a name typed in full.

use glaze_bars::flyouts::index::History;

/// A name typed in full, longer than a guess, stays first whatever was learned.
const WHOLE: u32 = 4000;
const WHOLE_SHORT: u32 = 1400;
const ALIAS: u32 = 3000;
/// From here on a result begins like what was typed, or was chosen for it before.
pub const GOOD: u32 = 700;
/// Under this a name only looks like what was typed: a typo, or its letters somewhere in the name.
pub const SURE: u32 = 480;
/// Lift for a result chosen before for exactly this, and for something starting the same.
const LEARNED: u32 = 1500;
const LEARNED_NEAR: u32 = 900;

/// `text` in lower case without accents, so "cafe" finds "Café".
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        match c {
            '\u{300}'..='\u{36f}' => {}
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => out.push('a'),
            'ç' | 'ć' | 'č' => out.push('c'),
            'ď' | 'đ' => out.push('d'),
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => out.push('e'),
            'ğ' => out.push('g'),
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' => out.push('i'),
            'ł' => out.push('l'),
            'ñ' | 'ń' | 'ň' => out.push('n'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => out.push('o'),
            'ř' => out.push('r'),
            'ś' | 'š' | 'ş' | 'ș' => out.push('s'),
            'ť' | 'ț' | 'ţ' => out.push('t'),
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => out.push('u'),
            'ý' | 'ÿ' => out.push('y'),
            'ź' | 'ż' | 'ž' => out.push('z'),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            'ß' => out.push_str("ss"),
            // Arabic: the forms of alef, taa marbuta and alef maqsura people use for each other.
            'أ' | 'إ' | 'آ' => out.push('ا'),
            'ة' => out.push('ه'),
            'ى' => out.push('ي'),
            '\u{64b}'..='\u{652}' | 'ـ' => {}
            c => out.push(c),
        }
    }
    out
}

/// What was meant when the keyboard was still on the Arabic layout: the Latin letters on the
/// same keys ("ؤاقخةث" is "chrome"). `None` when nothing typed is on such a key.
pub fn other_layout(query: &str) -> Option<String> {
    const KEYS: [(char, char); 32] = [
        ('ض', 'q'), ('ص', 'w'), ('ث', 'e'), ('ق', 'r'), ('ف', 't'), ('غ', 'y'), ('ع', 'u'), ('ه', 'i'),
        ('خ', 'o'), ('ح', 'p'), ('ش', 'a'), ('س', 's'), ('ي', 'd'), ('ب', 'f'), ('ل', 'g'), ('ا', 'h'),
        ('ت', 'j'), ('ن', 'k'), ('م', 'l'), ('ئ', 'z'), ('ء', 'x'), ('ؤ', 'c'), ('ر', 'v'), ('ى', 'n'),
        ('ة', 'm'), ('و', ','), ('ز', '.'), ('ظ', '/'), ('ط', '\''), ('ك', ';'), ('ج', '['), ('د', ']'),
    ];
    let mut any = false;
    // Lam-alef is one key: B.
    let text: String = query
        .replace("لا", "b")
        .chars()
        .map(|c| {
            let key = KEYS.iter().find(|k| k.0 == c).map(|k| k.1);
            any |= key.is_some();
            key.unwrap_or(c)
        })
        .collect();
    (any || text != query).then_some(text)
}

/// A name's words: split at spaces and signs, and at capitals ("PowerPoint", "OneNote").
fn words(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut lower = false;
    let mut open = false;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            (open, lower) = (false, false);
            continue;
        }
        if !open || (lower && c.is_uppercase()) {
            out.push(String::new());
        }
        (open, lower) = (true, c.is_lowercase());
        if let Some(word) = out.last_mut() {
            word.push(c);
        }
    }
    out.iter().map(|w| fold(w)).collect()
}

/// A result's name and search words, folded once: ranking runs on every key.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Key {
    name: String,
    words: Vec<String>,
    initials: String,
    more: Vec<String>,
}

impl Key {
    pub fn new(name: &str, keywords: &[String]) -> Self {
        let words = words(name);
        Self {
            name: fold(name),
            initials: words.iter().filter_map(|w| w.chars().next()).collect(),
            words,
            more: keywords.iter().map(|k| fold(k)).collect(),
        }
    }
}

/// How well `query` (folded) fits; higher is better, `None` for not at all. The edit-distance
/// work is bounded to short names and a length-scaled threshold, so no input can turn a key into
/// quadratic work.
pub fn fit(query: &str, key: &Key) -> Option<u32> {
    if query.is_empty() {
        return Some(0);
    }
    let name = key.name.as_str();
    if name == query {
        return Some(if query.chars().count() > 3 { WHOLE } else { WHOLE_SHORT });
    }
    if name.starts_with(query) {
        return Some(1000 - (name.len() - query.len()).min(200) as u32);
    }
    if key.words.iter().any(|w| w.starts_with(query)) {
        return Some(800);
    }
    if key.initials.starts_with(query) {
        return Some(750);
    }
    let several = query.split_whitespace().nth(1).is_some();
    if several {
        let mut words = key.words.iter();
        if query.split_whitespace().all(|part| words.any(|w| w.starts_with(part))) {
            return Some(700);
        }
    }
    if name.contains(query) {
        return Some(600);
    }
    if key.more.iter().any(|k| k == query) {
        return Some(560);
    }
    if key.more.iter().any(|k| k.starts_with(query)) {
        return Some(500);
    }
    // Several words in any order, from the name and its search words: "dock size", "size dock".
    if several
        && query.split_whitespace().all(|part| {
            key.words
                .iter()
                .map(String::as_str)
                .chain(key.more.iter().flat_map(|k| k.split_whitespace()))
                .any(|word| word.starts_with(part))
        })
    {
        return Some(480);
    }
    let mut letters = name.chars();
    let mut gaps = 0u32;
    let scattered = query
        .chars()
        .all(|q| {
            for c in letters.by_ref() {
                if c == q {
                    return true;
                }
                gaps += 1;
            }
            false
        })
        .then(|| 300u32.saturating_sub(gaps.min(250)));
    let limit = match query.chars().count() {
        0..=3 => 0,
        4..=7 => 1,
        8..=12 => 2,
        _ => 3,
    };
    if limit == 0 {
        return scattered;
    }
    let typo = std::iter::once(name)
        .chain(key.words.iter().map(String::as_str))
        .chain(key.more.iter().map(String::as_str))
        .filter_map(|candidate| {
            if query.is_ascii() && candidate.is_ascii() {
                edit_distance(query.as_bytes(), candidate.as_bytes(), limit)
            } else {
                edit_distance(
                    &query.chars().collect::<Vec<_>>(),
                    &candidate.chars().collect::<Vec<_>>(),
                    limit,
                )
            }
        })
        .min()
        .map(|distance| 460 - distance as u32 * 60);
    typo.max(scattered)
}

/// Banded optimal-string-alignment Damerau-Levenshtein: includes adjacent transpositions.
/// Three stack rows avoid per-candidate matrices; length checks bound work before scanning.
fn edit_distance<T: Eq>(a: &[T], b: &[T], limit: usize) -> Option<usize> {
    const MAX: usize = 64;
    if a.len().max(b.len()) > MAX || a.len().abs_diff(b.len()) > limit {
        return None;
    }
    let far = limit + 1;
    let mut previous_previous = [far; MAX + 1];
    let mut previous = [far; MAX + 1];
    for (j, value) in previous.iter_mut().enumerate().take(b.len() + 1) {
        *value = j;
    }
    for i in 1..=a.len() {
        let mut current = [far; MAX + 1];
        current[0] = i;
        let start = i.saturating_sub(limit).max(1);
        let end = (i + limit).min(b.len());
        let mut best = current[0];
        for j in start..=end {
            current[j] = (previous[j] + 1)
                .min(current[j - 1] + 1)
                .min(previous[j - 1] + usize::from(a[i - 1] != b[j - 1]));
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                current[j] = current[j].min(previous_previous[j - 2] + 1);
            }
            best = best.min(current[j]);
        }
        if best > limit {
            return None;
        }
        previous_previous = previous;
        previous = current;
    }
    (previous[b.len()] <= limit).then_some(previous[b.len()])
}

/// What earlier use adds to a fit: how often and how lately it ran, what was chosen for this
/// text before, and the short name it was given.
pub struct Memory<'a> {
    history: &'a History,
    query: &'a str,
    now: u64,
}

impl<'a> Memory<'a> {
    pub fn new(history: &'a History, query: &'a str, now: u64) -> Self {
        Self { history, query, now }
    }

    /// The score of the result `id` with `fit`, or `None` when neither the name, a short name
    /// nor an earlier choice brings it up.
    pub fn score(&self, id: &str, fit: Option<u32>) -> Option<u32> {
        if self.query.is_empty() {
            return Some(self.use_of(id));
        }
        let alias = self.history.aliases.iter().find(|a| a.id == id).and_then(|a| {
            if a.name == self.query {
                Some(ALIAS)
            } else {
                a.name.starts_with(self.query).then_some(900)
            }
        });
        let fit = fit.max(alias)?;
        let learned = self
            .history
            .learned
            .iter()
            .filter(|l| l.id == id)
            .filter_map(|l| {
                let lift = if l.query == self.query {
                    LEARNED
                } else if l.query.starts_with(self.query) || self.query.starts_with(l.query.as_str()) {
                    LEARNED_NEAR
                } else {
                    return None;
                };
                Some(lift + l.count.min(9) * 10)
            })
            .max()
            .unwrap_or(0);
        Some(fit + learned + self.use_of(id))
    }

    /// Up to 90 for a result that runs often and ran lately.
    fn use_of(&self, id: &str) -> u32 {
        self.history.recent.iter().find(|r| r.id == id).map_or(0, |r| {
            let lately = match self.now.saturating_sub(r.last) / 86_400_000 {
                0 => 40,
                1..=6 => 20,
                7..=29 => 10,
                _ => 0,
            };
            r.count.min(50) + lately
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(query: &str, name: &str) -> Option<u32> {
        fit(&fold(query), &Key::new(name, &[]))
    }

    #[test]
    fn names_fit_by_their_beginning_words_initials_and_with_typos() {
        let best = |query: &str, names: &[&str]| {
            names.iter().copied().max_by_key(|n| score(query, n)).filter(|n| score(query, n).is_some()).map(str::to_owned)
        };
        assert_eq!(best("cal", &["Google Calendar", "Calculator"]).unwrap(), "Calculator");
        assert_eq!(best("code", &["Encoder", "Visual Studio Code"]).unwrap(), "Visual Studio Code");
        assert_eq!(best("vsc", &["Visual Studio Code", "Voice Recorder"]).unwrap(), "Visual Studio Code");
        assert_eq!(best("vi co", &["Voice Recorder", "Visual Studio Code"]).unwrap(), "Visual Studio Code");
        assert_eq!(best("point", &["PowerPoint", "Endpointer"]).unwrap(), "PowerPoint");
        assert_eq!(best("chorme", &["Google Chrome", "Chess"]).unwrap(), "Google Chrome");
        assert_eq!(best("cafe", &["Café Libre", "Calendar"]).unwrap(), "Café Libre");
        assert_eq!(score("xyz", "Visual Studio Code"), None);
    }

    #[test]
    fn the_arabic_layout_still_finds_latin_names() {
        assert_eq!(other_layout("ؤاقخةث").unwrap(), "chrome");
        assert_eq!(other_layout("لاقشرث").unwrap(), "brave");
        assert_eq!(other_layout("chrome"), None);
    }

    #[test]
    fn a_choice_is_learned_for_what_was_typed_and_what_starts_the_same() {
        let mut history = History::default();
        let names = ["WhatsApp", "Whiteboard", "Windows Security", "Word"];
        let first = |history: &History, query: &str| {
            let memory = Memory::new(history, query, 1_000);
            let mut found: Vec<_> = names.iter().filter_map(|n| Some((memory.score(n, score(query, n))?, *n))).collect();
            found.sort_by(|a, b| b.0.cmp(&a.0));
            found.first().map(|f| f.1)
        };
        assert_eq!(first(&history, "wh"), Some("WhatsApp"));
        history.learn("whi", "Whiteboard", 1_000);
        for query in ["w", "wh", "whi", "whit"] {
            assert_eq!(first(&history, query), Some("Whiteboard"), "{query}");
        }
        // A name typed in full wins over anything learned.
        history.learn("word", "WhatsApp", 1_000);
        assert_eq!(first(&history, "word"), Some("Word"));
        assert_eq!(first(&history, "win"), Some("Windows Security"));
    }

    #[test]
    fn a_short_name_finds_its_result_whatever_it_is_called() {
        let mut history = History::default();
        history.name("Visual Studio Code", "ed");
        let memory = Memory::new(&history, "ed", 0);
        let code = memory.score("Visual Studio Code", score("ed", "Visual Studio Code"));
        assert!(code > memory.score("Editor", score("ed", "Editor")));
    }
}
