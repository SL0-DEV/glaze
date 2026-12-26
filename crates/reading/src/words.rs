//! What a line says: from what the model gives for each step along it to words and their places.

/// The characters a model knows, by its numbers. 0 is nothing, the last one is a space.
pub struct Letters(Vec<String>);

impl Letters {
    /// Out of the model's own description: the list below `character_dict`.
    pub fn of(description: &str) -> Self {
        let mut letters = vec![String::new()];
        let list = description.lines().skip_while(|line| line.trim() != "character_dict:").skip(1);
        for line in list.map_while(|line| line.strip_prefix("  - ")) {
            // YAML quotes what would mean something else: '!', '''' for one of them.
            let quoted = line.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\''));
            letters.push(quoted.map_or_else(|| line.to_owned(), |inside| inside.replace("''", "'")));
        }
        letters.push(" ".to_owned());
        Self(letters)
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

/// A word of a line, with where it begins and ends along it, 0 to 1, and how sure it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub text: String,
    pub from: f32,
    pub to: f32,
    pub sure: f32,
}

impl Part {
    fn letters(&self) -> usize {
        self.text.chars().count()
    }
}

/// How sure words are together, each letter counting the same.
pub fn sure<'a>(parts: impl IntoIterator<Item = &'a Part>) -> f32 {
    let (sum, n) = parts.into_iter().fold((0.0, 0), |(sum, n), p| (sum + p.sure * p.letters() as f32, n + p.letters()));
    sum / n.max(1) as f32
}

/// A line as it was read.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Said {
    pub parts: Vec<Part>,
}

impl Said {
    pub fn right_to_left(&self) -> bool {
        self.parts.iter().any(|part| part.text.chars().any(leftward))
    }
    #[cfg(test)]
    pub fn text(&self) -> String {
        self.parts.iter().map(|part| part.text.as_str()).collect::<Vec<_>>().join(" ")
    }
}

/// Reads `steps`, each with how likely every letter is there (CTC: a letter goes on until
/// another or nothing comes).
pub fn said(steps: &[f32], letters: &Letters) -> Said {
    let kinds = letters.len();
    let count = steps.len() / kinds;
    // Each letter with the steps it is there for, and how sure it is.
    let (mut found, mut last) = (Vec::<(usize, usize, usize, f32)>::new(), 0);
    for (at, step) in steps.chunks_exact(kinds).enumerate() {
        let (best, likely) = step.iter().copied().enumerate().fold((0, f32::MIN), |b, s| if s.1 > b.1 { s } else { b });
        if best != 0 && best == last {
            if let Some(letter) = found.last_mut() {
                letter.2 = at + 1;
            }
        } else if best != 0 {
            found.push((best, at, at + 1, likely));
        }
        last = best;
    }
    let blank = |letter: &(usize, usize, usize, f32)| letters.0[letter.0].trim().is_empty();
    let place = |step: usize| step as f32 / count as f32;
    let mut parts = Vec::new();
    let mut i = 0;
    while i < found.len() {
        if blank(&found[i]) {
            i += 1;
            continue;
        }
        let first = i;
        while i < found.len() && !blank(&found[i]) {
            i += 1;
        }
        // A space is as wide as the steps between its neighbours; the word ends half way.
        let from = if first == 0 { found[first].1.saturating_sub(1) } else { (found[first - 1].2 + found[first].1).div_ceil(2) };
        let to = found.get(i).map_or(found[i - 1].2 + 1, |space| (found[i - 1].2 + space.1).div_ceil(2));
        parts.push(Part {
            text: found[first..i].iter().map(|letter| letters.0[letter.0].as_str()).collect(),
            from: place(from.min(count)),
            to: place(to.clamp(from + 1, count.max(from + 1))),
            sure: found[first..i].iter().map(|letter| letter.3).sum::<f32>() / (i - first) as f32,
        });
    }
    Said { parts }
}

/// One reading out of two of the same line: `first` knows Latin letters, `other` one more
/// script. Where both read something, the script's words are the other's, if it is at least as
/// sure, and all else is the first's.
pub fn both(first: Said, other: Said) -> Said {
    let meet = |a: &Part, b: &Part| a.to.min(b.to) - a.from.max(b.from) > 0.3 * (a.to - a.from).min(b.to - b.from);
    let (mut first, mut other) = (first.parts, other.parts);
    for part in &mut other {
        strokes(&mut part.text);
    }
    let mut parts = Vec::new();
    while !first.is_empty() || !other.is_empty() {
        // All words of either that hang together by the space they take.
        let (mut mine, mut theirs) = (Vec::new(), Vec::new());
        if first.is_empty() { theirs.push(other.remove(0)) } else { mine.push(first.remove(0)) }
        loop {
            let before = mine.len() + theirs.len();
            while let Some(at) = other.iter().position(|b| mine.iter().any(|a| meet(a, b))) {
                theirs.push(other.remove(at));
            }
            while let Some(at) = first.iter().position(|a| theirs.iter().any(|b| meet(a, b))) {
                mine.push(first.remove(at));
            }
            if before == mine.len() + theirs.len() {
                break;
            }
        }
        let own = theirs.iter().any(|part| part.text.chars().any(|c| c.is_alphabetic() && !latin(c)));
        let theirs_better = mine.is_empty() && sure(&theirs) > 0.8 || own && sure(&theirs) + 0.05 > sure(&mine);
        parts.append(if theirs_better { &mut theirs } else { &mut mine });
    }
    parts.sort_by(|a, b| a.from.total_cmp(&b.from));
    Said { parts }
}

/// A lone upright stroke is an alef in an Arabic word and an l in a Latin one, by the letters
/// beside it: the picture is the same.
fn strokes(word: &mut String) {
    const ALEF: char = '\u{627}';
    let arabic = word.chars().any(|c| leftward(c) && c.is_alphabetic() && c != ALEF);
    let other = word.chars().any(|c| latin(c) && !matches!(c, 'l' | 'I'));
    if arabic && !other {
        *word = word.chars().map(|c| if matches!(c, 'l' | 'I' | '|') { ALEF } else { c }).collect();
    } else if other && !arabic {
        *word = word.replace(ALEF, "l");
    }
}

fn latin(c: char) -> bool {
    matches!(c, 'a'..='z' | 'A'..='Z' | '\u{c0}'..='\u{24f}')
}

fn leftward(c: char) -> bool {
    matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}')
}

/// Text of a script written from the right is read off the picture from the left: puts its words
/// and their letters the way they are written. Numbers and Latin words among them keep theirs.
pub fn from_the_right(said: &mut Said) {
    if !said.right_to_left() {
        return;
    }
    let count = |is: fn(char) -> bool| said.parts.iter().flat_map(|part| part.text.chars()).filter(|c| is(*c)).count();
    // Mostly Latin, the line itself goes to the right, and only its words of the script turn.
    let whole = count(leftward) >= count(latin);
    for part in &mut said.parts {
        let number = !part.text.chars().any(latin);
        if part.text.chars().any(leftward) || whole && number {
            part.text = turned(&part.text.chars().collect::<Vec<_>>());
        }
    }
    let word = |part: &Part| part.text.chars().any(char::is_alphanumeric);
    let turns = |part: &Part| whole != (word(part) && !part.text.chars().any(leftward));
    if whole {
        said.parts.reverse();
        let stays = |part: &Part| !turns(part);
        for run in said.parts.chunk_by_mut(|a, b| stays(a) && stays(b)) {
            if stays(&run[0]) {
                run.reverse();
            }
        }
    } else {
        let own = |part: &Part| part.text.chars().any(leftward);
        for run in said.parts.chunk_by_mut(|a, b| own(a) && own(b)) {
            if own(&run[0]) {
                run.reverse();
            }
        }
    }
}

/// The letters from the last to the first, but runs of numbers and Latin ones as they are.
fn turned(letters: &[char]) -> String {
    let other = |c: char| c.is_alphanumeric() && !leftward(c);
    let mut out = Vec::with_capacity(letters.len());
    let mut end = letters.len();
    while end > 0 {
        let mut start = end - 1;
        if other(letters[start]) {
            while start > 0 && (other(letters[start - 1]) || start > 1 && matches!(letters[start - 1], '.' | ',' | ':' | '/' | '-') && other(letters[start - 2])) {
                start -= 1;
            }
            out.extend_from_slice(&letters[start..end]);
        } else {
            out.push(match letters[start] {
                '(' => ')',
                ')' => '(',
                '[' => ']',
                ']' => '[',
                c => c,
            });
        }
        end = start;
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn letters() -> Letters {
        Letters::of("PostProcess:\n  name: x\n  character_dict:\n  - a\n  - b\n  - ''''\n  - '-'\n")
    }

    /// Steps that say these letters, 0 being nothing.
    fn steps(of: &[usize], letters: &Letters) -> Vec<f32> {
        of.iter().flat_map(|n| (0..letters.len()).map(move |k| if k == *n { 0.9 } else { 0.0 })).collect()
    }

    #[test]
    fn letters_come_out_of_the_models_description() {
        assert_eq!(letters().0, ["", "a", "b", "'", "-", " "]);
    }

    #[test]
    fn a_letter_goes_on_until_another_and_spaces_part_words() {
        let letters = letters();
        let said = said(&steps(&[0, 1, 1, 0, 1, 2, 5, 5, 0, 2, 0, 0], &letters), &letters);
        assert_eq!(said.text(), "aab b");
        assert!((sure(&said.parts) - 0.9).abs() < 1e-4);
        let [first, second] = &said.parts[..] else { panic!() };
        assert!(first.from < 0.1 && (first.to - 0.5).abs() < 0.01, "{first:?}");
        assert!(second.from > first.to && second.to <= 1.0, "{second:?}");
    }

    /// Words beside each other, all this sure.
    fn row(sure: f32, texts: &[&str]) -> Said {
        let n = texts.len() as f32;
        let part = |(i, text): (usize, &&str)| Part { text: (*text).into(), from: i as f32 / n, to: (i + 1) as f32 / n, sure };
        Said { parts: texts.iter().enumerate().map(part).collect() }
    }
    /// A word as the eye goes over it from the left.
    fn seen(text: &str) -> String {
        text.chars().rev().collect()
    }

    #[test]
    fn arabic_is_put_the_way_it_is_written() {
        // As the eye goes over "نص عربي 2026 في Glaze Files (مهم)" from the left.
        let mut said = row(1.0, &["(مهم)", "Glaze", "Files", &seen("في"), "2026", &seen("عربي"), &seen("نص")]);
        from_the_right(&mut said);
        assert_eq!(said.text(), "نص عربي 2026 في Glaze Files (مهم)");
        let mut share = row(1.0, &["%25", &seen("الخصم"), &seen("نسبة")]);
        from_the_right(&mut share);
        assert_eq!(share.text(), "نسبة الخصم 25%");
        // Two Arabic words in an English line.
        let mut english = row(1.0, &["Press", &seen("الآن"), &seen("حفظ"), "to", "save"]);
        from_the_right(&mut english);
        assert_eq!(english.text(), "Press حفظ الآن to save");
        let mut plain = row(1.0, &["one", "two"]);
        from_the_right(&mut plain);
        assert_eq!(plain.text(), "one two");
    }

    #[test]
    fn a_line_in_two_scripts_takes_each_word_from_the_one_who_knows_it() {
        let mut first = row(0.97, &["Open", "llcI", "now"]);
        first.parts[1].sure = 0.6;
        let other = row(0.95, &["0pen", "تادادعإلا", "won"]);
        assert_eq!(both(first, other).text(), "Open تادادعإلا now");
        // An upright stroke is what the letters beside it make it.
        let other = row(0.95, &["Gاaze", "تlدlدعإلl"]);
        let first = row(0.9, &["Glaze", "sllc!"]);
        assert_eq!(both(first, other).text(), "Glaze تادادعإلا");
    }
}
