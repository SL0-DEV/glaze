//! Lists, from the ways people say them: counted ("first …, second …", "number one …", "one, …",
//! "أول شي …"), as bullets, or named at once ("my shopping list is milk, eggs and bread").
use std::sync::LazyLock;

use regex::Regex;

use crate::regex;

/// The marks between two things, with those of Arabic.
const MARKS: &str = ".,،:;؛!?؟";
/// More words than this are a story, not one thing of a list.
const LONGEST: usize = 30;

/// How each of ten things begins, in one way of counting them.
type Said = [Regex; 10];

static ORDINALS: LazyLock<Said> = LazyLock::new(|| {
    const FIRST: [&str; 10] = ["first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth"];
    const ADVERBS: [&str; 10] = [
        "أولا|أولاً|اولا|أولًا", "ثانيا|ثانياً|ثانيًا", "ثالثا|ثالثاً|ثالثًا", "رابعا|رابعاً|رابعًا", "خامسا|خامساً|خامسًا",
        "سادسا|سادساً|سادسًا", "سابعا|سابعاً|سابعًا", "ثامنا|ثامناً|ثامنًا", "تاسعا|تاسعاً|تاسعًا", "عاشرا|عاشراً|عاشرًا",
    ];
    const BEFORE: [&str; 10] = ["[أا]ول", "ثاني", "ثالث", "رابع", "خامس", "سادس", "سابع", "ثامن", "تاسع", "عاشر"];
    // "النقطة الأولى": after its noun, with the article.
    const AFTER: [&str; 10] = [
        "ال[أا]ولى|ال[أا]ول", "الثانية|الثاني", "الثالثة|الثالث", "الرابعة|الرابع", "الخامسة|الخامس", "السادسة|السادس",
        "السابعة|السابع", "الثامنة|الثامن", "التاسعة|التاسع", "العاشرة|العاشر",
    ];
    std::array::from_fn(|n| {
        let (english, one) = (FIRST[n], if n == 0 { "" } else { "|one" });
        let word = [
            // Not "the first one is good".
            format!(r"(?:the\s+)?{english}\s+(?:thing|point|step|task|item|reason|option|question|idea{one})\s+(?:is|was)(?:\s+(?:to|that))?"),
            format!("{english}(?:ly|\\s+of\\s+all)?"),
            ADVERBS[n].into(),
            format!(r"{}\s+(?:شيء|شي|حاجة|نقطة|خطوة|مهمة)(?:\s+(?:هو|هي))?", BEFORE[n]),
            format!(r"(?:النقطة|الخطوة|المهمة|الشيء|الشي|الحاجة)\s+(?:{})(?:\s+(?:هو|هي))?", AFTER[n]),
        ];
        starts(&word.join("|"), false)
    })
});

static NUMBERS: LazyLock<Said> = LazyLock::new(|| {
    std::array::from_fn(|n| starts(&format!(r"number\s+(?:{}|{})|رقم\s+(?:{}|{})", ENGLISH[n], n + 1, ARABIC[n], n + 1), true))
});

/// "1. Buy milk. 2. Call Sam.", as the models write some of the others.
static DIGITS: LazyLock<Said> = LazyLock::new(|| std::array::from_fn(|n| regex(&format!(r"(?:^|\s){}[.):]\s+", n + 1))));

static CARDINALS: LazyLock<Said> = LazyLock::new(|| {
    // "Two people came" isn't one: in English a mark follows.
    std::array::from_fn(|n| regex(&format!(r"(?i){CLAUSE}(?:(?:{}|{})\s*[,:]\s*|(?:{})(?:\s*[,،:]\s*|\s+))", ENGLISH[n], n + 1, ARABIC[n])))
});

const ENGLISH: [&str; 10] = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
const ARABIC: [&str; 10] = [
    "واحد", "[اإ]ثنين|[اإ]ثنان|ثنين", "ثلاثة|ثلاثه", "[أا]ربعة|[أا]ربعه", "خمسة|خمسه", "ستة|سته", "سبعة|سبعه", "ثمانية|ثمانيه", "تسعة|تسعه",
    "عشرة|عشره",
];

/// Where a clause begins, and what may join it to the one before.
const CLAUSE: &str = r"(?:^|[.,،:;؛!?؟\n])\s*(?:(?:and\s+then|and|then)\s+|و)?";

/// Where a thing begins with one of `words`. `anywhere`: they mean nothing else, so no mark has to
/// be there, which the models forget.
fn starts(words: &str, anywhere: bool) -> Regex {
    let before = if anywhere { r"(?:^|[.,،:;؛!?؟\n]|\s)\s*(?:(?:and\s+then|and|then)\s+|و)?" } else { CLAUSE };
    regex(&format!(r"(?i){before}(?:{words})(?:\s*[,،:]\s*|\s+)"))
}

/// The text with its list. `None` when there is none.
pub fn list(text: &str) -> Option<String> {
    let counted = [&*NUMBERS, &*DIGITS, &*ORDINALS, &*CARDINALS].into_iter().find_map(|said| counted(text, said));
    counted.or_else(|| bullets(text)).or_else(|| named(text))
}

/// Things that are counted: three of them, or two that were announced ("I need two things: …").
fn counted(text: &str, said: &Said) -> Option<String> {
    let mut starts: Vec<regex::Match> = Vec::new();
    for start in said {
        match start.find_at(text, starts.last().map_or(0, regex::Match::end)) {
            Some(found) => starts.push(found),
            None => break,
        }
    }
    let least = if announced(opener(text, starts.first()?)) { 2 } else { 3 };
    (starts.len() >= least).then(|| written(text, &starts, |n| format!("{}. ", n + 1)))?
}

fn bullets(text: &str) -> Option<String> {
    let start = regex!(
        r"(?i)(?:^|[.,،:;؛!?؟\n]|\s)\s*(?:(?:and|then)\s+|و)?(?:(?:next\s+)?bullet(?:\s+point)?|نقطة\s+جديدة|النقطة\s+التالية)(?:\s*[,،:.]\s*|\s+)"
    );
    let starts: Vec<regex::Match> = start.find_iter(text).collect();
    (starts.len() >= 2).then(|| written(text, &starts, |_| "- ".into()))?
}

/// What comes before the first thing. The mark in front of that belongs to it.
fn opener<'a>(text: &'a str, first: &regex::Match) -> &'a str {
    let mark = first.as_str().chars().next().filter(|ch| MARKS.contains(*ch)).map_or(0, char::len_utf8);
    text[..first.start() + mark].trim()
}

fn announced(opener: &str) -> bool {
    const SAID: &str = r"(?i)\b(?:things|steps|points|items|reasons|tasks|options|questions|ideas|list|أشياء|اشياء|خطوات|نقاط|أسباب|أمور|مهام|قائمة)[.,،:]?$";
    opener.ends_with(':') || regex!(SAID).is_match(opener)
}

/// The things that begin with `starts`, each on a line of its own after `mark`.
fn written(text: &str, starts: &[regex::Match], mark: impl Fn(usize) -> String) -> Option<String> {
    // The last thing ends with its sentence; more after it is text again.
    let last = &text[starts.last()?.end()..];
    let end = regex!(r"[.!?؟](?:\s|$)|\n").find(last).map_or(last.len(), |mark| mark.end());
    let ends = starts[1..].iter().map(regex::Match::start).chain([starts.last()?.end() + end]);
    let things: Vec<&str> = starts.iter().zip(ends).map(|(start, end)| text[start.end()..end.max(start.end())].trim()).collect();
    let one = |thing: &&str| thing.chars().any(char::is_alphabetic) && thing.split_whitespace().count() <= LONGEST && !thing.contains('\n');
    things.iter().all(one).then(|| lines(opener(text, &starts[0]), &things, mark, &last[end..]))
}

fn lines(opener: &str, things: &[&str], mark: impl Fn(usize) -> String, rest: &str) -> String {
    let mut out = opener.trim_end_matches([',', '،', '.', ':', ' ']).to_owned();
    if !out.is_empty() {
        out.push_str(":\n");
    }
    for (n, thing) in things.iter().enumerate() {
        let mut thing = thing.trim_end_matches(['.', ',', '،', ';', '؛']).chars();
        out.push_str(&mark(n));
        out.extend(thing.next().into_iter().flat_map(char::to_uppercase));
        out.push_str(thing.as_str());
        out.push('\n');
    }
    if !rest.trim().is_empty() {
        out.push('\n');
        out.push_str(rest.trim());
    }
    out.truncate(out.trim_end().len());
    out
}

/// "My shopping list is milk, eggs and bread" and "three things: a, b and c": a sentence that says
/// a list follows, and three short things or more. Any other sentence with commas stays one.
fn named(text: &str) -> Option<String> {
    const LISTS: &str = r"(?i)\b(?:shopping|grocery|to-?\s?do|packing|guest|wish)\s+list(?:\s+(?:is|are|has|includes)\b|\s*:)\s*|\b(?:things|items|options|ingredients|the\s+following)\s*:\s*|(?:قائمة\s+(?:المشتريات|التسوق|المهام|الأغراض)|(?:أشياء|اشياء|أغراض|اغراض)\s*[:،])(?:\s*(?:هي|فيها))?[\s:،]\s*";
    let start = regex!(LISTS).find(text)?;
    let after = &text[start.end()..];
    let end = regex!(r"[.!?؟](?:\s|$)|\n").find(after).map_or(after.len(), |mark| mark.end());
    let sentence = after[..end].trim().trim_end_matches(['.', ' ']);
    // "و" is written at the word after it. These begin with that letter themselves.
    const OWN: [&str; 14] =
        ["ورق", "ورقة", "ورد", "وردة", "وقت", "وقود", "وجبة", "وجبات", "وصلة", "ولاعة", "وسادة", "وسائد", "وعاء", "وثائق"];
    let sentence = regex!(r"(?P<gap>^|[\s،,])و(?P<word>\p{Arabic}{2,})").replace_all(sentence, |found: &regex::Captures| {
        let whole = &found[0];
        let joined = !found["gap"].is_empty() && !OWN.contains(&whole.trim_start_matches([' ', '،', ',']));
        if joined { format!("،{}", &found["word"]) } else { whole.to_owned() }
    });
    let things: Vec<&str> = regex!(r"(?i)\s*[,،]\s*(?:and\s+)?|\s+and\s+").split(&sentence).filter(|thing| !thing.is_empty()).collect();
    const FEW: usize = 6;
    let short = things.iter().all(|thing| thing.split_whitespace().count() <= FEW);
    let opener = regex!(r"(?i)\s+(?:is|are|has|includes|هي|فيها)$").replace(text[..start.end()].trim(), "").into_owned();
    (things.len() >= 3 && short).then(|| lines(&opener, &things, |_| "- ".into(), &after[end..]))
}

#[cfg(test)]
mod tests {
    use crate::rules::tidy;

    #[test]
    fn things_counted_out_loud_are_a_list() {
        let same = [
            // What the models write for "one, … two, … three, …".
            ("I need to do three things today. 1. Buy milk. 2. Call Sam about the car. 3. Finish the report.", "I need to do three things today:\n1. Buy milk\n2. Call Sam about the car\n3. Finish the report"),
            ("One, buy milk. Two, call Sam. Three, sleep.", "1. Buy milk\n2. Call Sam\n3. Sleep"),
            ("For tomorrow, number one, check the server. Number two write the notes and number three, send them.", "For tomorrow:\n1. Check the server\n2. Write the notes\n3. Send them"),
            ("I need three things. First, a new keyboard. Second, a longer cable, and third, a better chair. Thanks.", "I need three things:\n1. A new keyboard\n2. A longer cable\n3. A better chair\n\nThanks."),
            ("The first thing is to fix the login. The second thing is the new icon. And the third one is to update the website.", "1. Fix the login\n2. The new icon\n3. Update the website"),
            ("Two steps: first, close it, second, open it again.", "Two steps:\n1. Close it\n2. Open it again"),
            ("أحتاج ثلاثة أشياء. أولا، لوحة مفاتيح. ثانيا، كابل أطول. ثالثا كرسي مريح.", "أحتاج ثلاثة أشياء:\n1. لوحة مفاتيح\n2. كابل أطول\n3. كرسي مريح"),
            ("اليوم عندي ثلاث أشياء. واحد أشتري حليب. اثنين أكلم سامي. ثلاثة أخلص التقرير.", "اليوم عندي ثلاث أشياء:\n1. أشتري حليب\n2. أكلم سامي\n3. أخلص التقرير"),
            ("أول شي نصلح الموقع، ثاني شي نغير الأيقونة، وثالث شي نرسل التحديث.", "1. نصلح الموقع\n2. نغير الأيقونة\n3. نرسل التحديث"),
            ("النقطة الأولى نبدأ بكير. النقطة الثانية نقسم الشغل. النقطة الثالثة نراجع كل شي.", "1. نبدأ بكير\n2. نقسم الشغل\n3. نراجع كل شي"),
            ("رقم واحد راجع الملف رقم اثنين أرسله للفريق رقم ثلاثة أحجز الاجتماع", "1. راجع الملف\n2. أرسله للفريق\n3. أحجز الاجتماع"),
        ];
        for (said, list) in same {
            assert_eq!(tidy(said), list);
        }
    }

    #[test]
    fn bullets_and_named_lists_have_no_numbers() {
        let same = [
            ("We have a few options bullet point stay at home, bullet point go to the beach, bullet point visit the museum.", "We have a few options:\n- Stay at home\n- Go to the beach\n- Visit the museum"),
            ("My shopping list is milk, eggs, bread, and two bottles of water. Thanks!", "My shopping list:\n- Milk\n- Eggs\n- Bread\n- Two bottles of water\n\nThanks!"),
            ("I need three things: a cable, a mouse and tape.", "I need three things:\n- A cable\n- A mouse\n- Tape"),
            ("قائمة المشتريات حليب وبيض وخبز وجبنة وورق", "قائمة المشتريات:\n- حليب\n- بيض\n- خبز\n- جبنة\n- ورق"),
        ];
        for (said, list) in same {
            assert_eq!(tidy(said), list);
        }
    }

    #[test]
    fn what_only_counts_or_tells_stays_as_it_is() {
        for text in [
            "First, thank you. Second, I will be late.",
            "The first one is good. The second one is not. The third is fine.",
            "Let's count 1 2 3 4.",
            "One, two, three, go!",
            "One day I left. Two people came. Three stayed.",
            "I have two cats, one dog, and three birds at home.",
            "The list is long, boring, and sad.",
            "Steps to install it. First, download the file, then open it, and finally, restart the computer.",
            "Version 1. 2. 3. is out.",
            "He made a bullet for the gun.",
            "طيب، خلنا نسوي واحد، اثنين، ثلاثة، وأربعة.",
            "عندي قطتين وكلب واحد وثلاث عصافير.",
        ] {
            assert_eq!(tidy(text), text);
        }
    }
}
