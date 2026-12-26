//! Permanent safety shared by v2 ablations and v3. No correction cue lexicon,
//! seam repair, paired-filler guesses or punctuation rescue belongs here.
//! Only vetoes belong here: a word the model would delete stays when its
//! immediate context makes it the clause's own words, never a filler (the
//! quotative "like", and "I mean" right after a subordinator).
use super::Known;
use super::Action;
use super::numbers::norm;

/// Structured tokens must not be repunctuated. Plain integers may change
/// trailing clause punctuation, but remain deletion-protected and case-locked.
pub fn surface_locked(word: &str) -> bool {
    word.chars().any(super::atoms::cjk)
        || word.contains(['。', '、', '，', '！', '？', '：', '；'])
        || word.contains(['@', '/', '\\', '_', '`', '-'])
        || word.starts_with("--")
        || word.chars().any(char::is_numeric) && !norm(word).chars().all(|c| c.is_ascii_digit())
        || word
            .chars()
            .zip(word.chars().skip(1))
            .any(|(a, b)| a.is_lowercase() && b.is_uppercase())
        || word.contains('.')
            && word
                .split('.')
                .filter(|p| p.chars().any(char::is_alphanumeric))
                .count()
                > 1
}

pub fn case_locked(word: &str) -> bool {
    surface_locked(word) || word.chars().any(char::is_numeric)
}

fn is_vocal_backchannel(bare: &str) -> bool {
    matches!(bare, "uh-huh" | "mm-hmm" | "mm-hm" | "uh-uh")
}

fn is_negation(bare: &str) -> bool {
    matches!(
        bare,
        "no" | "not"
            | "never"
            | "none"
            | "nothing"
            | "nobody"
            | "cannot"
            | "neither"
            | "nor"
            | "without"
    ) || bare.ends_with("n't")
}

fn protected(word: &str, terms: &Known) -> bool {
    let bare = norm(word).replace('’', "'");
    if is_vocal_backchannel(&bare) {
        return terms.contains(word);
    }
    terms.contains(word)
        || case_locked(word)
        || word.chars().any(super::atoms::cjk)
        || word.contains('-')
        || is_negation(&bare)
}

fn ends_terminal(word: &str) -> bool {
    word.trim_end_matches(['"', '\'', '”', '’', ')', ']', '}', '\u{00bb}'])
        .ends_with(['.', '?', '!', '。', '？', '！'])
}

fn starts_uppercase_letter(word: &str) -> bool {
    word.trim_start_matches(['"', '\'', '(', '[', '{', '\u{201c}', '\u{2018}', '\u{00ab}'])
        .chars()
        .next()
        .is_some_and(char::is_uppercase)
}

/// I6: only the right-context quotative subset, never "was like super flaky".
fn quotative(words: &[&str], i: usize) -> bool {
    if i == 0 || i + 1 == words.len() || norm(words[i]) != "like" {
        return false;
    }
    let left = norm(words[i - 1]).replace('’', "'");
    let right = norm(words[i + 1]).replace('’', "'");
    matches!(
        left.as_str(),
        "am" | "is"
            | "are"
            | "was"
            | "were"
            | "be"
            | "been"
            | "i'm"
            | "he's"
            | "she's"
            | "it's"
            | "we're"
            | "they're"
            | "you're"
            | "say"
            | "says"
            | "said"
            | "go"
            | "goes"
            | "went"
    ) && (words[i + 1].starts_with(['"', '“', '‘'])
        || matches!(
            right.as_str(),
            "i" | "we"
                | "you"
                | "he"
                | "she"
                | "they"
                | "it"
                | "let's"
                | "wait"
                | "stop"
                | "hey"
                | "wow"
                | "oh"
                | "what"
                | "why"
                | "how"
        ))
}

/// The start of a filler-tagged "I mean" that is the subject and verb of a
/// subordinate clause ("when I mean best flight", "what I mean is"), never a
/// discourse filler. Any punctuation after the subordinator ("when, I mean,")
/// leaves it a filler.
fn subordinate_i_mean(words: &[&str], actions: &[Action], i: usize) -> bool {
    i > 0
        && i + 1 < words.len()
        && actions[i] == Action::DeleteFiller
        && actions[i + 1] == Action::DeleteFiller
        && norm(words[i]) == "i"
        && norm(words[i + 1]) == "mean"
        && words[i - 1].ends_with(char::is_alphanumeric)
        && matches!(
            norm(words[i - 1]).as_str(),
            "when" | "whenever" | "what" | "whatever" | "if"
        )
}

/// Emphatic auxiliary or transitive verb `"like"` (`"I do like the..."`,
/// `"I kind of do like being..."`, `"you actually like it"`), never filler `"like"`.
fn grammatical_verb_like(words: &[&str], i: usize) -> bool {
    if i == 0 || i + 1 >= words.len() || norm(words[i]) != "like" {
        return false;
    }
    let prev_raw = words[i - 1];
    if !prev_raw.ends_with(|c: char| c.is_alphanumeric() || c == '\'' || c == '’') {
        return false;
    }
    let left = norm(prev_raw).replace('’', "'");
    let right = norm(words[i + 1]).replace('’', "'");
    let is_gerund = right.len() >= 5
        && right.ends_with("ing")
        && !matches!(
            right.as_str(),
            "anything" | "everything" | "nothing" | "something"
        );
    let is_definite_obj_or_gerund = is_gerund
        || matches!(
            right.as_str(),
            "the"
                | "this"
                | "that"
                | "these"
                | "those"
                | "it"
                | "them"
                | "him"
                | "her"
                | "us"
                | "me"
                | "you"
                | "my"
                | "our"
                | "your"
                | "his"
                | "its"
                | "their"
        );
    let is_any_np_or_gerund = is_definite_obj_or_gerund || matches!(right.as_str(), "a" | "an");
    let prev2 = i
        .checked_sub(2)
        .filter(|&p| words[p].ends_with(|c: char| c.is_alphanumeric() || c == '\'' || c == '’'))
        .map(|p| norm(words[p]).replace('’', "'"));

    match left.as_str() {
        "don't" | "doesn't" | "didn't" => is_any_np_or_gerund,
        "do" | "does" | "did" => {
            is_definite_obj_or_gerund
                && prev2.as_deref().is_some_and(|p2| {
                    !matches!(
                        p2,
                        "to" | "let's"
                            | "lets"
                            | "can"
                            | "could"
                            | "will"
                            | "would"
                            | "shall"
                            | "should"
                            | "may"
                            | "might"
                            | "must"
                    )
                })
        }
        "actually" | "really" => {
            is_any_np_or_gerund
                && prev2
                    .as_deref()
                    .is_some_and(|p2| matches!(p2, "i" | "you" | "we" | "they" | "who"))
        }
        _ => false,
    }
}

fn idiomatic_la_la(words: &[&str], i: usize) -> bool {
    norm(words[i]) == "la"
        && (i + 1 < words.len() && norm(words[i + 1]) == "la"
            || i > 0 && norm(words[i - 1]) == "la")
}

/// Comma-separated `[object, subject]` pronoun boundary (`"Archive all that, that sounds good"`,
/// `"drop it, it works"`), never a subject or complementizer stutter.
fn clause_boundary_repeat(words: &[&str], start: usize, end: usize) -> bool {
    if end - start != 1 || start == 0 || end + 1 >= words.len() {
        return false;
    }
    let word = words[start];
    if !word.ends_with(',') {
        return false;
    }
    let bare = norm(word);
    if !matches!(bare.as_str(), "it" | "that" | "this") || norm(words[end]) != bare {
        return false;
    }
    let prev_raw = words[start - 1];
    if !prev_raw.ends_with(|c: char| c.is_alphanumeric()) {
        return false;
    }
    let prev = norm(prev_raw);
    if matches!(
        prev.as_str(),
        "and"
            | "but"
            | "or"
            | "nor"
            | "so"
            | "yet"
            | "if"
            | "when"
            | "whenever"
            | "while"
            | "because"
            | "since"
            | "although"
            | "though"
            | "unless"
            | "until"
            | "whereas"
            | "whether"
            | "where"
            | "i"
            | "you"
            | "he"
            | "she"
            | "we"
            | "they"
            | "who"
            | "the"
            | "a"
            | "an"
            | "am"
            | "is"
            | "are"
            | "was"
            | "were"
    ) {
        return false;
    }
    if start == 1
        && matches!(
            prev.as_str(),
            "at" | "by" | "for" | "from" | "in" | "of" | "on" | "to" | "with"
        )
    {
        return false;
    }
    let next2 = norm(words[end + 1]).replace('’', "'");
    !matches!(
        next2.as_str(),
        "i" | "you"
            | "he"
            | "she"
            | "we"
            | "they"
            | "the"
            | "a"
            | "an"
            | "my"
            | "our"
            | "your"
            | "his"
            | "her"
            | "their"
    )
}

fn clause_final_actually(words: &[&str], actions: &[Action], start: usize, end: usize) -> bool {
    end - start >= 2
        && (start..end).any(|i| actions[i] == Action::DeleteCorrection)
        && norm(words[end - 1]) == "actually"
        && (end == words.len()
            || ends_terminal(words[end - 1])
            || words[end - 1]
                .trim_end_matches(['"', '\'', '”', '’', ')', ']', '}'])
                .ends_with([';', ':']))
}

fn paired_replacement_allows(
    words: &[&str],
    start: usize,
    end: usize,
    i: usize,
    terms: &Known,
) -> bool {
    if end >= words.len() {
        return false;
    }
    let word = words[i];
    let bare = norm(word).replace('’', "'");
    let right = words[end];
    let right_bare = norm(right).replace('’', "'");
    if is_negation(&bare) {
        let cue_no = bare == "no"
            && !matches!(
                right_bare.as_str(),
                "what" | "why" | "how" | "where" | "who" | "when"
            )
            && (start..end).any(|j| {
                matches!(
                    norm(words[j]).as_str(),
                    "wait" | "sorry" | "mean" | "meant" | "instead" | "rather"
                )
            });
        if !cue_no && !is_negation(&right_bare) {
            return false;
        }
    }
    if word.chars().any(char::is_numeric)
        && !right.chars().any(char::is_numeric)
        && super::numbers::number(&[right]).is_none()
    {
        return false;
    }
    if word.chars().any(super::atoms::cjk) && !right.chars().any(super::atoms::cjk) {
        return false;
    }
    if (surface_locked(word) || word.contains('-'))
        && !surface_locked(right)
        && !right.contains('-')
        && !(starts_uppercase_letter(word) && starts_uppercase_letter(right))
    {
        return false;
    }
    if terms.contains(word)
        && !terms.contains(right)
        && !surface_locked(right)
        && !(starts_uppercase_letter(word) && starts_uppercase_letter(right))
    {
        return false;
    }
    true
}

/// Marks tokens in `start..end` covered by a stacked or suffix lexical repeat
/// of `words[end..]` (allowing model-tagged filler bridges, e.g.
/// `"can't we [uh] can't we"` and `"[I,] [I don't,] I don't"`).
fn repeated_mask(words: &[&str], actions: &[Action], start: usize, end: usize) -> Vec<bool> {
    let len = end - start;
    let mut valid_tail = vec![false; len + 1];
    let mut step_end = vec![None; len];
    valid_tail[len] = true;
    for off in (0..len).rev() {
        let idx = start + off;
        if actions[idx] == Action::DeleteFiller && valid_tail[off + 1] {
            valid_tail[off] = true;
            step_end[off] = Some((off + 1, false));
            continue;
        }
        for next_off in (off + 1..=len).rev() {
            if !valid_tail[next_off] {
                continue;
            }
            let n = next_off - off;
            if end + n <= words.len()
                && actions[end..end + n].iter().all(|a| !a.is_delete())
                && words[idx..start + next_off]
                    .iter()
                    .zip(&words[end..end + n])
                    .all(|(a, b)| !norm(a).is_empty() && norm(a) == norm(b))
                && !(n == 1 && matches!(norm(words[idx]).as_str(), "no" | "not" | "never"))
            {
                valid_tail[off] = true;
                step_end[off] = Some((next_off, true));
                break;
            }
        }
    }
    let mut mask = vec![false; len];
    if let Some(mut cur) = (0..len).find(|&off| valid_tail[off]) {
        while let Some((next_off, is_rep)) = step_end.get(cur).copied().flatten() {
            if is_rep {
                mask[cur..next_off].fill(true);
            }
            cur = next_off;
        }
    }
    mask
}

/// Revert a whole proposed gap if any protected atom would be lost.
/// `paired` is true only for a structurally valid reparandum+cue run, never
/// merely because the independent v2 head named DELETE_CORRECTION.
pub fn enforce(
    words: &[&str],
    actions: &mut [Action],
    paired: &[bool],
    terms: &Known,
) -> usize {
    let mut restored = 0;
    let mut start = 0;
    while start < actions.len() {
        if !actions[start].is_delete() {
            start += 1;
            continue;
        }
        // Evaluate leading fillers/openers separately from an adjacent restart
        // or correction so a protected token in one never vetoes the other.
        let end = if matches!(actions[start], Action::DeleteFiller | Action::DeleteOpener) {
            let kind = actions[start];
            (start..actions.len())
                .find(|&i| actions[i] != kind)
                .unwrap_or(actions.len())
        } else {
            (start..actions.len())
                .find(|&i| !actions[i].is_delete())
                .unwrap_or(actions.len())
        };
        let prev_kept = (0..start).rev().find(|&p| !actions[p].is_delete());
        if prev_kept.is_some_and(|p| !ends_terminal(words[p]))
            && let Some(term_idx) = (start..end).find(|&i| ends_terminal(words[i]))
            && !(start..=term_idx).all(|i| actions[i] == Action::DeleteFiller)
        {
            let n = term_idx + 1 - start;
            let exact_repeat = end + n <= words.len()
                && actions[end..end + n].iter().all(|a| !a.is_delete())
                && words[start..=term_idx]
                    .iter()
                    .zip(&words[end..end + n])
                    .all(|(a, b)| !norm(a).is_empty() && norm(a) == norm(b))
                && !(n == 1
                    && (matches!(norm(words[start]).as_str(), "no" | "not" | "never")
                        || !ends_terminal(words[end])));
            if !exact_repeat {
                actions[start..=term_idx].fill(Action::Keep);
                restored += n;
                start = term_idx + 1;
                continue;
            }
        }
        let len = end - start;
        let span_paired = start == 0 || !paired[start - 1] || actions[start - 1].is_delete();
        let repeated = repeated_mask(words, actions, start, end);
        let veto = clause_final_actually(words, actions, start, end)
            || clause_boundary_repeat(words, start, end)
            || (start..end).any(|i| {
                (quotative(words, i) || grammatical_verb_like(words, i)) && actions[i].is_delete()
                    || idiomatic_la_la(words, i)
                    || !repeated[i - start]
                        && protected(words[i], terms)
                        && !(span_paired
                            && paired[i]
                            && paired_replacement_allows(words, start, end, i, terms))
            });
        if veto {
            actions[start..end].fill(Action::Keep);
            restored += len;
        } else {
            // Only the two words return; other fillers in the run still go.
            for i in start..end {
                if subordinate_i_mean(words, actions, i) {
                    actions[i..i + 2].fill(Action::Keep);
                    restored += 2;
                }
            }
        }
        start = end;
    }
    if actions.iter().all(|a| a.is_delete()) {
        restored += actions.len();
        actions.fill(Action::Keep);
    }
    restored
}
