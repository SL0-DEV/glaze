//! The code in "Your sign-in code is 482 913", so that one click copies it.

/// What such messages say, in the languages they mostly come in.
const SAYS: &[&str] = &[
    "code", "codes", "otp", "pin", "passcode", "verification", "one-time", "2fa", "código", "codigo", "codice", "kode", "kod",
    "bestätigungscode", "sicherheitscode", "tan", "код", "رمز", "الرمز", "كود", "验证码", "認証コード", "인증번호",
];

/// The sign-in code in a message, as it is typed: `482913`.
pub fn find(title: &str, body: &str) -> Option<String> {
    // Chinese and Japanese put no space around it.
    let mut text = String::new();
    for c in format!("{title}\n{body}").chars() {
        let wide = |c: char| c >= '\u{3000}';
        if text.chars().next_back().is_some_and(|last| wide(last) != wide(c)) {
            text.push(' ');
        }
        text.push(c);
    }
    let words: Vec<&str> = text.split(|c: char| c.is_whitespace() || matches!(c, ':' | '：' | '=')).filter(|w| !w.is_empty()).collect();
    let bare = |word: &str| word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    let said: Vec<usize> = (0..words.len()).filter(|&at| {
        let word = bare(words[at]);
        SAYS.iter().any(|s| word == *s || (*s >= "\u{3000}" && word.contains(s)))
    }).collect();
    let near = |at: usize| said.iter().map(|&s| if at >= s { (at - s) * 2 } else { (s - at) * 2 + 1 }).min();
    (0..words.len()).filter_map(|at| Some((near(at)?, code(words[at], words.get(at + 1).copied())?))).min_by_key(|(far, _)| *far).filter(|(far, _)| *far <= 24).map(|(_, code)| code)
}

/// `word`, or it and the `next` one, as a code.
fn code(word: &str, next: Option<&str>) -> Option<String> {
    // A price, a share, a time and a version are none.
    if word.starts_with(['$', '€', '£', '+', '#']) || word.ends_with(['%', '€', '$']) {
        return None;
    }
    let trim = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric()).to_owned();
    let word = trim(word);
    let word = word.strip_prefix("G-").unwrap_or(&word);
    let digits = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit());
    if let Some(next) = next.map(trim)
        && digits(word)
        && digits(&next)
        && word.len() == next.len()
        && matches!(word.len(), 3 | 4)
    {
        return Some(format!("{word}{next}"));
    }
    if let Some((a, b)) = word.split_once('-')
        && digits(a)
        && digits(b)
        && a.len() == b.len()
        && matches!(a.len(), 3 | 4)
    {
        return Some(format!("{a}{b}"));
    }
    let year = word.len() == 4 && (word.starts_with("19") || word.starts_with("20"));
    let mixed = word.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_uppercase()) && word.bytes().any(|b| b.is_ascii_digit());
    let fits = if digits(word) { (4..=8).contains(&word.len()) && !year } else { mixed && (5..=8).contains(&word.len()) };
    fits.then(|| word.to_owned())
}

#[cfg(test)]
mod tests {
    use super::find;

    #[test]
    fn codes_are_found_and_other_numbers_are_not() {
        for (title, body, code) in [
            ("Mail", "Your verification code is 482913.", "482913"),
            ("Google", "G-482913 is your Google verification code.", "482913"),
            ("Bank", "Use code 482 913 to sign in. It ends in 10 minutes.", "482913"),
            ("Steam Guard", "Here is your code: R5K2P", "R5K2P"),
            ("Your login code: 7731", "Do not share it with anyone.", "7731"),
            ("Banco", "Tu código es 5512-9034", "55129034"),
            ("بنك", "رمز التحقق 482913", "482913"),
            ("微信", "【微信】验证码482913，请勿告诉他人", "482913"),
            ("Shop", "Your order 48291 has shipped", ""),
            ("Ada", "Did you see the code review from 2026?", ""),
            ("Ada", "The door code changed, ask Tom", ""),
            ("Sale", "Code SUMMER saves $4000", ""),
            ("Ada", "Lunch at 13:00?", ""),
        ] {
            assert_eq!(find(title, body).unwrap_or_default(), code, "{title}: {body}");
        }
    }
}
