//! Snippets that unfold while typing (docs/launcher.md, "Links and snippets"): `;addr` typed in any
//! program turns into the address. The keyboard hook looks on ([`super::winkey`]) only while a
//! snippet has such a short, and never in a full-screen program. Of what is typed only the last few
//! characters are kept, in memory, and they are forgotten with every click, shortcut, arrow and
//! change of window.

use std::cell::RefCell;
use std::sync::RwLock;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, GetKeyboardLayout, ToUnicodeEx, VK_BACK, VK_CAPITAL, VK_CONTROL, VK_LBUTTON,
    VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_RBUTTON, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId};

use super::winkey::Held;

/// The longest short, in characters.
pub const LONGEST: usize = 32;

/// A short was typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// Which of [`set`]'s.
    pub at: usize,
    /// How many characters before the cursor go.
    pub erase: usize,
    /// What was typed after it and stays.
    pub then: Option<char>,
    /// It was typed with a capital, so the text begins with one.
    pub capital: bool,
}

static SHORTS: RwLock<Vec<Vec<char>>> = RwLock::new(Vec::new());

/// Watches for these from now on; an empty one is never found.
pub fn set(shorts: impl Iterator<Item = String>) {
    let shorts = shorts.map(|s| s.to_lowercase().chars().take(LONGEST).collect()).collect();
    *SHORTS.write().unwrap_or_else(std::sync::PoisonError::into_inner) = shorts;
}

/// The last characters typed.
#[derive(Debug, Default)]
struct Typed {
    tail: Vec<char>,
    window: isize,
}

impl Typed {
    fn push(&mut self, c: char, shorts: &[Vec<char>]) -> Option<Hit> {
        if self.tail.len() > LONGEST + 1 {
            self.tail.remove(0);
        }
        self.tail.push(c);
        let ends = |tail: &[char], short: &[char]| {
            let Some(from) = tail.len().checked_sub(short.len()) else { return false };
            let same = tail[from..].iter().zip(short).all(|(a, b)| a.to_lowercase().eq([*b]));
            // Not within a word.
            same && (from == 0 || !tail[from - 1].is_alphanumeric())
        };
        let hit = shorts
            .iter()
            .enumerate()
            .filter_map(|(at, short)| {
                // One that starts with a mark can't be the beginning of a word: it unfolds at once.
                // The others wait for what ends the word.
                let after = short.first()?.is_alphanumeric();
                let tail = if after && !c.is_alphanumeric() { &self.tail[..self.tail.len() - 1] } else { &self.tail };
                (after != c.is_alphanumeric() || !after).then_some(())?;
                ends(tail, short).then(|| Hit {
                    at,
                    erase: short.len() + usize::from(after),
                    then: after.then_some(c),
                    capital: tail[tail.len() - short.len()].is_uppercase(),
                })
            })
            .max_by_key(|hit| hit.erase);
        if hit.is_some() {
            self.tail.clear();
        }
        hit
    }
}

/// A key goes down in the program in front. On the hook's thread, which must not wait.
pub(super) fn on_key(vk: u16, scan: u32, held: Held) -> Option<Hit> {
    thread_local! {
        static TYPED: RefCell<Typed> = RefCell::default();
    }
    TYPED.with(|typed| {
        let mut typed = typed.try_borrow_mut().ok()?;
        // SAFETY: read-only queries; the low bit says whether it was pressed since the last one.
        let (window, clicked) = unsafe {
            (GetForegroundWindow(), [VK_LBUTTON, VK_RBUTTON].iter().any(|key| GetAsyncKeyState(i32::from(key.0)) & 1 != 0))
        };
        if clicked || typed.window != window.0 as isize {
            typed.tail.clear();
            typed.window = window.0 as isize;
        }
        let alone = [VK_SHIFT, VK_LSHIFT, VK_RSHIFT, VK_CONTROL, VK_LCONTROL, VK_RCONTROL, VK_MENU, VK_LMENU, VK_RMENU, VK_CAPITAL];
        if alone.iter().any(|key| key.0 == vk) {
            return None;
        }
        // Ctrl and Alt together are AltGr, which types.
        let shortcut = held.win || held.ctrl != held.alt;
        if vk == VK_BACK.0 && !shortcut {
            typed.tail.pop();
            return None;
        }
        let Some(c) = (!shortcut).then(|| character(vk, scan, held, window)).flatten() else {
            typed.tail.clear();
            return None;
        };
        let shorts = SHORTS.try_read().ok()?;
        let hit = typed.push(c, &shorts)?;
        (!asks_for_shorts(window)).then_some(hit)
    })
}

/// The launcher and Studio, where a short is typed to change it.
fn asks_for_shorts(window: HWND) -> bool {
    let mut process = 0;
    let mut title = [0; 16];
    // SAFETY: a stale window has no process, which isn't this one; the buffer outlives the call,
    // which reads another program's title without asking the program.
    let length = unsafe {
        GetWindowThreadProcessId(window, Some(&mut process));
        GetWindowTextW(window, &mut title)
    };
    let studio = String::from_utf16_lossy(&title[..length.max(0) as usize]).starts_with("Glaze Studio");
    process == std::process::id() || studio && crate::apps::class_name(window) == "glaze.ui.app"
}

/// What the key types in `window`, with the keys held.
fn character(vk: u16, scan: u32, held: Held, window: HWND) -> Option<char> {
    let mut keys = [0_u8; 256];
    for (key, down) in [(VK_SHIFT, held.shift), (VK_CONTROL, held.ctrl), (VK_MENU, held.alt)] {
        keys[usize::from(key.0)] = if down { 0x80 } else { 0 };
    }
    let mut typed = [0_u16; 4];
    // SAFETY: read-only queries into a buffer of the length passed.
    let length = unsafe {
        keys[usize::from(VK_CAPITAL.0)] = (GetKeyState(i32::from(VK_CAPITAL.0)) & 1) as u8;
        let layout = GetKeyboardLayout(GetWindowThreadProcessId(window, None));
        // 4: leave alone what a dead key before it does to the next one typed.
        ToUnicodeEx(vk.into(), scan, &keys, &mut typed, 4, Some(layout))
    };
    let typed = &typed[..usize::try_from(length).unwrap_or(0).min(4)];
    let mut typed = char::decode_utf16(typed.iter().copied()).filter_map(Result::ok);
    typed.next().filter(|c| !c.is_control() && typed.next().is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What unfolds while `text` is typed: which one, and how much of it goes.
    fn typed(text: &str, shorts: &[&str]) -> Vec<(usize, usize, Option<char>)> {
        let shorts: Vec<Vec<char>> = shorts.iter().map(|s| s.chars().collect()).collect();
        let mut typed = Typed::default();
        text.chars().filter_map(|c| typed.push(c, &shorts)).map(|hit| (hit.at, hit.erase, hit.then)).collect()
    }

    #[test]
    fn a_short_with_a_mark_unfolds_at_once_and_a_word_with_what_ends_it() {
        let shorts = [";addr", "omw", ""];
        assert_eq!(typed("send to ;addr", &shorts), [(0, 5, None)]);
        assert_eq!(typed("omw ", &shorts), [(1, 4, Some(' '))]);
        assert_eq!(typed("omw", &shorts), []);
        assert_eq!(typed("so, OMW! omw.", &shorts), [(1, 4, Some('!')), (1, 4, Some('.'))]);
        assert_eq!(typed("omws tomw omw2 a;addr", &shorts), [], "not within a word");
        assert_eq!(typed(";addr;addr", &shorts).len(), 2);
    }

    #[test]
    fn the_longest_counts_and_a_capital_is_noticed() {
        assert_eq!(typed("x :hi", &["hi", ":hi"]), [(1, 3, None)]);
        let mut state = Typed::default();
        let shorts = vec![vec!['o', 'k']];
        assert!("Ok ".chars().filter_map(|c| state.push(c, &shorts)).all(|hit| hit.capital));
        assert!("ok ".chars().filter_map(|c| state.push(c, &shorts)).all(|hit| !hit.capital));
        assert!(("a".repeat(500) + " ok ").chars().filter_map(|c| state.push(c, &shorts)).count() == 1);
        assert!(state.tail.len() <= LONGEST + 2);
    }
}
