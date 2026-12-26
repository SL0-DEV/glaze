//! What needs no model: spellings, spoken line breaks, lists, and Arabic.
use std::sync::LazyLock;

use regex::{Captures, Regex};

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a fixed pattern")
}

macro_rules! regex {
    ($pattern:expr) => {{
        static REGEX: LazyLock<Regex> = LazyLock::new(|| regex($pattern));
        &*REGEX
    }};
}

/// How the person writes something, and what is heard where that isn't nearly the same.
#[derive(Debug, Clone, Copy)]
pub struct Spelling<'a> {
    pub heard: Option<&'a str>,
    pub written: &'a str,
}

/// The letters and digits of a text, small: "T3 Code", "t3code" and "T-3 code" are one.
fn plain(text: &str) -> String {
    text.chars().filter(|ch| ch.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The text with the person's own spellings. A few words may be one spelling ("use state" for
/// `useState`), and the longest one counts.
pub fn spell(text: &str, spellings: &[Spelling]) -> String {
    const MOST: usize = 5;
    let known: Vec<(String, &str)> = spellings
        .iter()
        .flat_map(|spelling| [spelling.heard, Some(spelling.written)].into_iter().flatten().map(|heard| (plain(heard), spelling.written)))
        .filter(|(heard, _)| !heard.is_empty())
        .collect();
    if known.is_empty() {
        return text.to_owned();
    }
    let words: Vec<_> = regex!(r"[\p{L}\p{M}\p{N}]+(?:['’][\p{L}]+)?").find_iter(text).collect();
    let (mut out, mut done, mut at) = (String::with_capacity(text.len()), 0, 0);
    while at < words.len() {
        let found = (1..=MOST.min(words.len() - at)).rev().find_map(|count| {
            let run = &words[at..at + count];
            // Words of one spelling are said in one breath: a sentence doesn't end in it.
            let together = run.windows(2).all(|two| matches!(&text[two[0].end()..two[1].start()], " " | "-" | "." | "_" | ". "));
            let heard = plain(&text[run[0].start()..run[count - 1].end()]);
            let written = known.iter().find(|(said, _)| *said == heard).filter(|_| together)?.1;
            Some((run[0].start(), run[count - 1].end(), written, count))
        });
        let Some((start, end, written, count)) = found else {
            at += 1;
            continue;
        };
        out.push_str(&text[done..start]);
        out.push_str(written);
        done = end;
        at += count;
    }
    out.push_str(&text[done..]);
    out
}

/// Whether the text is English and nothing else, as far as its small words tell.
pub fn is_english(text: &str) -> bool {
    const ENGLISH: [&str; 34] = [
        "the", "and", "you", "it's", "that", "this", "with", "what", "have", "my", "are", "don't", "for", "of", "to", "i'm", "it",
        "i", "is", "we", "they", "can", "let's", "how", "at", "on", "a", "wait", "actually", "just", "um", "uh", "be", "in",
    ];
    // German, Spanish, French, Italian, Dutch, Portuguese, Polish
    const OTHERS: [&str; 60] = [
        "und", "der", "das", "ich", "nicht", "ist", "ein", "eine", "den", "wir", "mit", "que", "el", "los", "las", "una", "por", "para",
        "con", "es", "en", "le", "les", "est", "pas", "une", "je", "des", "vous", "nous", "pour", "che", "non", "di", "sono", "il",
        "per", "della", "het", "een", "niet", "ik", "van", "dat", "zijn", "op", "os", "um", "uma", "com", "do", "da", "nie", "jest",
        "na", "z", "to", "w", "ze", "tak",
    ];
    let letters = text.chars().filter(|ch| ch.is_alphabetic());
    let (all, latin) = letters.fold((0, 0), |(all, latin), ch| (all + 1, latin + usize::from(ch.is_ascii())));
    if all == 0 || latin * 50 < all * 49 {
        return false;
    }
    let small = text.to_lowercase().replace('’', "'");
    let words = || small.split(|ch: char| !(ch.is_alphanumeric() || ch == '\'')).filter(|word| !word.is_empty());
    let count = |list: &[&str]| words().filter(|word| list.contains(word)).count();
    count(&ENGLISH) >= count(&OTHERS)
}

/// Everything the rules can do.
pub fn tidy(text: &str) -> String {
    let text = arabic_noise(text);
    let text = breaks(&text);
    let text = list(&text).unwrap_or(text);
    arabic_marks(text.trim())
}

/// "not a, um, bad idea": the comma stayed where "um" went. Something said between two commas
/// ("we should, honestly, go") keeps both.
pub fn left_marks(text: &str) -> String {
    const LEFT: &str = r"(?xi)\b(?P<word>an?|the|my|your|our|their|every|very|and|or|but|to|of|in|on|at|with|for|from
        |should|would|could|can|will|must|might|may|is|are|was|were|I|we|they),(?P<rest>\ (?P<next>[\w']+)(?P<two>,|\ [\w']+,)?)";
    // What begins an aside of more words: "I would, in fact, …".
    const ASIDE: [&str; 24] = [
        "however", "of", "in", "by", "if", "as", "at", "for", "too", "though", "although", "perhaps", "maybe", "indeed", "instead",
        "therefore", "when", "after", "before", "with", "on", "because", "like", "to",
    ];
    regex!(LEFT)
        .replace_all(text, |found: &Captures| {
            let stays = found.name("two").is_some() || ASIDE.contains(&found["next"].to_lowercase().as_str());
            format!("{}{}{}", &found["word"], if stays { "," } else { "" }, &found["rest"])
        })
        .into_owned()
}

/// "25% more budget, I mean 30%, before …": the second number is meant, where both are of one kind.
/// The model leaves out only the "I mean".
pub fn taken_back(text: &str) -> String {
    const BACK: &str = r"(?xi)(?P<first>[$€£]?\d[\d.,:]*(?:%|\ (?:percent|dollars|euros|pounds|minutes|hours|days|weeks|months|years|people|[ap]\.?m\.?)\b)?)
        (?P<rest>(?:\ [\p{L}'’]+){0,3}),?\ (?:I\ mean|or\ rather|make\ that|no,?\ wait|sorry|no),?\ 
        (?P<second>[$€£]?\d[\d.,:]*(?:%|\ (?:percent|dollars|euros|pounds|minutes|hours|days|weeks|months|years|people|[ap]\.?m\.?)\b)?)(?P<end>,\ \p{L})?";
    let kind = |number: &str| number.chars().filter(|ch| !ch.is_ascii_digit() && !matches!(ch, '.' | ',')).collect::<String>().to_lowercase();
    regex!(BACK)
        .replace_all(text, |found: &Captures| {
            let second = found["second"].trim_end_matches([',', '.']);
            if kind(&found["first"]) != kind(second) {
                return found[0].to_owned();
            }
            let after = &found["second"][second.len()..];
            let end = found.name("end").map_or("", |end| &end.as_str()[1..]);
            format!("{second}{}{after}{end}", &found["rest"])
        })
        .into_owned()
}

/// "new line" and "new paragraph" where they are meant: not in "a new line of shoes".
fn breaks(text: &str) -> String {
    const SPOKEN: &str = r"(?xi)
        \b(?P<what>new[\ -]?line|new\ paragraph|سطر\ جديد|فقرة\ جديدة)\b
        (?P<mark>[\ ]*[.,،:;؛!?؟]+)?[\ ]*(?P<after>[\p{L}\p{M}'’]+)?";
    const NOT_BEFORE: [&str; 40] = [
        "a", "an", "the", "this", "that", "our", "your", "my", "their", "his", "her", "its", "each", "every", "another", "one",
        "any", "some", "no", "add", "start", "insert", "in", "on", "of", "for", "with", "to", "whole", "entire", "في", "على", "من",
        "إلى", "هذا", "هذه", "كل", "أي", "أضف", "اكتب",
    ];
    const NOT_AFTER: [&str; 20] = [
        "of", "for", "is", "was", "that", "which", "in", "to", "at", "on", "character", "characters", "break", "breaks", "from", "with",
        "من", "في", "على", "إلى",
    ];
    let has = |word: Option<regex::Match>, list: &[&str]| word.is_some_and(|word| list.contains(&word.as_str().to_lowercase().as_str()));
    let (mut out, mut done, mut at) = (String::with_capacity(text.len()), 0, 0);
    while let Some(found) = regex!(SPOKEN).captures_at(text, at) {
        let what = found.name("what").expect("always there");
        // The word before belongs to the sentence only when no mark lies between.
        let before = text[..what.start()].trim_end_matches(' ').rsplit(|ch: char| !(ch.is_alphanumeric() || matches!(ch, '\'' | '’'))).next();
        let meant = !before.is_some_and(|word| NOT_BEFORE.contains(&word.to_lowercase().as_str()))
            && (found.name("mark").is_some() || !has(found.name("after"), &NOT_AFTER));
        at = what.end();
        if !meant {
            continue;
        }
        out.push_str(&text[done..what.start()]);
        out.truncate(out.trim_end_matches([' ', ',', '،', ':', ';', '؛']).len());
        let paragraph = what.as_str().ends_with("paragraph") || what.as_str().ends_with("جديدة");
        if !out.is_empty() {
            out.push_str(if paragraph { "\n\n" } else { "\n" });
        }
        done = found.name("mark").map_or(what.end(), |mark| mark.end());
        done += text[done..].len() - text[done..].trim_start_matches(' ').len();
        at = done;
        // A new line begins like a sentence.
        if let Some(first) = text[done..].chars().next() {
            out.extend(first.to_uppercase());
            done += first.len_utf8();
            at = done;
        }
    }
    out.push_str(&text[done..]);
    out
}

/// "First … second … third …" as a list, when there are three or it was announced ("I need two
/// things: …"). `None` when it isn't one.
fn list(text: &str) -> Option<String> {
    const COUNTED: [&str; 8] = [
        "first(?:ly)?|number one|أولا|أولاً|اولا|أولًا",
        "second(?:ly)?|number two|ثانيا|ثانياً|ثانيًا",
        "third(?:ly)?|number three|ثالثا|ثالثاً|ثالثًا",
        "fourth(?:ly)?|number four|رابعا|رابعاً|رابعًا",
        "fifth(?:ly)?|number five|خامسا|خامساً|خامسًا",
        "sixth(?:ly)?|number six|سادسا|سادساً|سادسًا",
        "seventh(?:ly)?|number seven|سابعا|سابعاً|سابعًا",
        "eighth(?:ly)?|number eight|ثامنا|ثامناً|ثامنًا",
    ];
    static STARTS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
        let one = |words: &&str| regex(&format!(r"(?i)(?:^|[.,،:;؛!?؟\n])\s*(?:(?:and|then|and then)\s+|و)?(?:{words})(?:\s*[,،:]\s*|\s+)"));
        COUNTED.iter().map(one).collect()
    });
    let mut starts: Vec<regex::Match> = Vec::new();
    for start in STARTS.iter() {
        match start.find_at(text, starts.last().map_or(0, |last| last.end())) {
            Some(found) => starts.push(found),
            None => break,
        }
    }
    let first = starts.first()?;
    // The mark before "first" belongs to what comes before it.
    let opener = text[..first.start() + first.as_str().chars().next().filter(|ch| ".,،:;؛!?؟".contains(*ch)).map_or(0, char::len_utf8)].trim();
    let announced = opener.ends_with(':')
        || regex!(r"(?i)\b(?:things|steps|points|items|reasons|tasks|list|أشياء|اشياء|خطوات|نقاط|أسباب|أمور|مهام|قائمة)[.,،:]?$").is_match(opener);
    if starts.len() < 3 && !(announced && starts.len() == 2) {
        return None;
    }
    // The last thing ends with its sentence; more after it is text again.
    let last = &text[starts.last()?.end()..];
    let end = regex!(r"[.!?؟](?:\s|$)|\n").find(last).map_or(last.len(), |mark| mark.end());
    let ends = starts[1..].iter().map(|next| next.start()).chain([starts.last()?.end() + end]);
    let things: Vec<&str> = starts.iter().zip(ends).map(|(start, end)| text[start.end()..end.max(start.end())].trim()).collect();
    const LONGEST: usize = 30;
    if things.iter().any(|thing| thing.is_empty() || thing.split_whitespace().count() > LONGEST || thing.contains('\n')) {
        return None;
    }
    let mut out = opener.trim_end_matches([',', '،', '.', ':']).to_owned();
    if !out.is_empty() {
        out.push_str(":\n");
    }
    for (n, thing) in things.iter().enumerate() {
        out.push_str(&format!("{}. {}\n", n + 1, capital(thing.trim_end_matches(['.', ',', '،', ';', '؛']))));
    }
    let rest = last[end..].trim();
    if !rest.is_empty() {
        out.push('\n');
        out.push_str(rest);
    }
    out.truncate(out.trim_end().len());
    Some(out)
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

fn is_arabic(ch: char) -> bool {
    matches!(ch, '\u{0620}'..='\u{065f}' | '\u{0670}'..='\u{06d3}' | '\u{06fa}'..='\u{06ff}' | '\u{0750}'..='\u{077f}' | '\u{08a0}'..='\u{08ff}')
}

/// Leaves out sounds nobody writes, a small word said twice, and a day or a number that was taken
/// back at once ("الأحد، لا قصدي الاثنين"). Nothing else: how somebody speaks stays as it is.
fn arabic_noise(text: &str) -> String {
    if !text.chars().any(is_arabic) {
        return text.to_owned();
    }
    const DAY: &str = "الأحد|الاحد|الاثنين|الإثنين|الثلاثاء|الأربعاء|الاربعاء|الخميس|الجمعة|السبت";
    const NUMBER: &str = "واحدة|واحد|اثنين|اثنان|ثنتين|ثلاثة|ثلاث|أربعة|اربعة|أربع|اربع|خمسة|خمس|ستة|ست|سبعة|سبع|ثمانية|ثمان|تسعة|تسع|عشرة|عشر|[0-9٠-٩]+";
    static BACK: LazyLock<[Regex; 2]> = LazyLock::new(|| [DAY, NUMBER].map(|same| {
        regex(&format!(
            r"(?P<with>^|[\s،,])(?:{same})[\s،,.]+(?:(?:لا|لأ)[\s،,.]+)?(?:قصدي|أقصد|اقصد|عفوا|عفواً|عفوًا)[\s،,.]+(?P<meant>{same})(?P<end>$|[\s.,،؟?!:])"
        ))
    }));
    let mut text = regex!(r"(?P<with>^|\s)(?:[اآأإ]{2,}[هم]*|[اآأإ]?م{2,}|[اآأإ]ه{2,}م*)[،,.]?(?P<end>\s|$)").replace_all(text, "$with").into_owned();
    for back in &*BACK {
        text = back.replace_all(&text, "$with$meant$end").into_owned();
    }
    const SMALL: [&str; 22] = [
        "في", "من", "على", "إلى", "الى", "عن", "أن", "ان", "إن", "هو", "هي", "هذا", "هذه", "ما", "أنا", "انا", "نحن", "مع", "أو", "او",
        "التي", "الذي",
    ];
    // The models leave the hamza out now and then; these can't be read in another way.
    const WHOLE: [(&str, &str); 7] =
        [("او", "أو"), ("الى", "إلى"), ("انا", "أنا"), ("انت", "أنت"), ("اذا", "إذا"), ("الاحد", "الأحد"), ("الاربعاء", "الأربعاء")];
    let mut last = "";
    let mut out = String::with_capacity(text.len());
    for word in text.split_inclusive(char::is_whitespace) {
        let bare = word.trim_end();
        if bare == last && SMALL.contains(&bare) {
            continue;
        }
        last = bare;
        let letters = bare.trim_end_matches(['،', ',', '.', '؟', '?', '!', ':']);
        match WHOLE.iter().find(|(half, _)| *half == letters) {
            Some((_, whole)) => out.extend([*whole, &word[letters.len()..]]),
            None => out.push_str(word),
        }
    }
    out
}

/// Arabic has marks of its own, and none has a space before it.
fn arabic_marks(text: &str) -> String {
    if !text.chars().any(is_arabic) {
        return text.to_owned();
    }
    let text = regex!(r"(?P<letter>[\p{Arabic}\p{M}»)\]])[ ]+(?P<mark>[،؛؟,.!?;:]+)(?P<end>\s|$)").replace_all(text, "$letter$mark$end");
    let own = regex!(r"(?P<letter>[\p{Arabic}\p{M}][»)\]”]?)(?P<mark>[,;?])(?P<after>.?)").replace_all(&text, |found: &Captures| {
        let mark = match &found["mark"] {
            "," => '،',
            ";" => '؛',
            _ => '؟',
        };
        let space = if found["after"].chars().any(char::is_alphanumeric) { " " } else { "" };
        format!("{}{mark}{space}{}", &found["letter"], &found["after"])
    });
    let mut text = regex!(r"(?P<mark>[،؛؟])(?P<after>[\p{L}\p{N}])").replace_all(&own, "$mark $after").into_owned();
    // The models forget the mark of a question more than any other.
    const ASKED: &str = r"(?:^|[.،؛؟!?\n]\s*)(?:و|ف)?(?:كيف|متى|أين|اين|وين|ليش|لماذا|ليه|كم|شو|ايش|إيش|وش|مين|ماذا|أي)\s[^.،؛؟!?\n]*$|(?:^|\s)هل\s[^.؛؟!?\n]*$";
    if text.chars().next_back().is_some_and(char::is_alphanumeric) && regex!(ASKED).is_match(&text) {
        text.push('؟');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_persons_spellings_win() {
        let own = |heard, written| Spelling { heard, written };
        let words = [own(None, "useState"), own(None, "T3 Code"), own(Some("cloud code"), "Claude Code"), own(None, "Glaze"), own(None, "إسلام")];
        let spelled = |text| spell(text, &words);
        assert_eq!(spelled("Open glaze, then T-3 code. Use state is a hook."), "Open Glaze, then T3 Code. useState is a hook.");
        assert_eq!(spelled("I like cloud code's plan and Cloud. Code works."), "I like cloud code's plan and Claude Code works.");
        assert_eq!(spelled("Glazed windows"), "Glazed windows");
        assert_eq!(spelled("مرحبا إسلام"), "مرحبا إسلام");
        assert_eq!(spell("as it was", &[]), "as it was");
    }

    #[test]
    fn a_new_line_is_spoken_only_where_it_is_meant() {
        assert_eq!(tidy("Send the report today, new line, thank you."), "Send the report today\nThank you.");
        assert_eq!(tidy("Hello John. New paragraph. how are you? New line I am fine."), "Hello John.\n\nHow are you?\nI am fine.");
        assert_eq!(tidy("We have a new line of shoes. The new line, as I said, sells."), "We have a new line of shoes. The new line, as I said, sells.");
        assert_eq!(tidy("أرسل التقرير اليوم، سطر جديد، شكرا جزيلا."), "أرسل التقرير اليوم\nشكرا جزيلا.");
        assert_eq!(tidy("هذا سطر جديد في الملف"), "هذا سطر جديد في الملف");
        assert_eq!(tidy("New line."), "");
    }

    #[test]
    fn things_counted_out_loud_are_a_list() {
        assert_eq!(
            tidy("I need three things. First, a new keyboard. Second, a longer cable, and third, a better chair. Thanks."),
            "I need three things:\n1. A new keyboard\n2. A longer cable\n3. A better chair\n\nThanks."
        );
        assert_eq!(tidy("أحتاج ثلاثة أشياء. أولا، لوحة مفاتيح. ثانيا، كابل أطول. ثالثا كرسي مريح."), "أحتاج ثلاثة أشياء:\n1. لوحة مفاتيح\n2. كابل أطول\n3. كرسي مريح");
        for text in ["First, thank you. Second, I will be late.", "The first one is good. The second one is not. The third is fine."] {
            assert_eq!(tidy(text), text);
        }
    }

    #[test]
    fn arabic_has_its_own_marks_and_loses_only_noise() {
        assert_eq!(tidy("مرحبا, كيف حالك ? أنا بخير."), "مرحبا، كيف حالك؟ أنا بخير.");
        assert_eq!(tidy("السعر 10,000 ريال, صح?"), "السعر 10,000 ريال، صح؟");
        assert_eq!(tidy("الموعد يوم الأحد، لا قصدي الاثنين الساعة خمسة."), "الموعد يوم الاثنين الساعة خمسة.");
        assert_eq!(tidy("الساعة خمسة، قصدي ستة."), "الساعة ستة.");
        assert_eq!(tidy("آآ أنا في في البيت، امم جدا جدا تعبان"), "أنا في البيت، جدا جدا تعبان");
        assert_eq!(tidy("افتح الـ branch الجديد, please?"), "افتح الـ branch الجديد، please?");
        assert_eq!(tidy("السلام عليكم هل الموعد يوم الاحد او الاثنين"), "السلام عليكم هل الموعد يوم الأحد أو الاثنين؟");
        assert_eq!(tidy("أعرف كيف أصل"), "أعرف كيف أصل");
    }

    #[test]
    fn what_was_said_between_leaves_no_marks() {
        assert_eq!(left_marks("It is not a, bad idea. We should, meet on Monday, and, some say, soon."), "It is not a bad idea. We should meet on Monday, and, some say, soon.");
        for text in ["We should, honestly, go.", "I would, in fact, like it.", "Milk, eggs and bread."] {
            assert_eq!(left_marks(text), text);
        }
        assert_eq!(taken_back("We need 25% more budget, I mean 30%, before March."), "We need 30% more budget before March.");
        assert_eq!(taken_back("It costs $10, sorry, $12.50."), "It costs $12.50.");
        assert_eq!(taken_back("Take 2 of them, I mean 30%."), "Take 2 of them, I mean 30%.");
    }

    #[test]
    fn english_is_told_from_the_others() {
        for text in ["Send the report on Tuesday, no wait, Wednesday.", "Um, ship it.", "Keep useState unchanged."] {
            assert!(is_english(text), "{text}");
        }
        for text in ["Ich bin nicht zu Hause.", "Nos vemos en la oficina por la tarde", "افتح الملف", "Open الملف please", "Ik ben niet thuis", ""] {
            assert!(!is_english(text), "{text}");
        }
    }
}
