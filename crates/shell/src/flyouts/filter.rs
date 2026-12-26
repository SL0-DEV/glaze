//! Lightweight type-to-filter for long flyout lists (Wi-Fi networks, audio mixer apps,
//! keyboard layouts). Requires no Win32 text control: printable keys build a transient filter
//! bar, Backspace edits it, and Escape clears it before closing the flyout.

use glaze_ui::icons::Icon;
use glaze_ui::layout::{Align, Stack};
use glaze_ui::{Frame, HitId, Rect, TextRole};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_BACK, VK_CONTROL, VK_ESCAPE, VK_MENU, VK_OEM_MINUS, VK_OEM_PERIOD, VK_SPACE,
};

const MAX_LEN: usize = 32;

/// Transient keyboard filter state for a list flyout.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TypeFilter {
    query: String,
}

impl TypeFilter {
    /// Current lowercase filter text.
    #[cfg(test)]
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Whether any filter is active.
    pub fn active(&self) -> bool {
        !self.query.is_empty()
    }

    /// Clears the filter; returns whether anything changed.
    pub fn clear(&mut self) -> bool {
        if self.query.is_empty() {
            false
        } else {
            self.query.clear();
            true
        }
    }

    /// Whether `haystack` matches the active filter (case-insensitive substring).
    pub fn matches(&self, haystack: &str) -> bool {
        self.query.is_empty() || haystack.to_lowercase().contains(&self.query)
    }

    /// Whether a word of `haystack` begins with it: the better match of two.
    pub fn begins(&self, haystack: &str) -> bool {
        let text = haystack.to_lowercase();
        let mut words = text.match_indices(&self.query).map(|(at, _)| text[..at].chars().next_back());
        words.any(|before| before.is_none_or(|c| !c.is_alphanumeric()))
    }

    /// Handles a virtual-key press. Returns `true` when the key was consumed by the filter.
    pub fn on_key(&mut self, vk: u16) -> bool {
        // Never intercept Ctrl/Alt shortcuts.
        // SAFETY: read-only queries of this thread's keyboard modifier state.
        let modified = unsafe {
            GetKeyState(i32::from(VK_CONTROL.0)) < 0 || GetKeyState(i32::from(VK_MENU.0)) < 0
        };
        if modified {
            return false;
        }
        self.on_key_plain(vk)
    }

    /// Pure key handler (for tests and calls after modifier checks).
    pub fn on_key_plain(&mut self, vk: u16) -> bool {
        match vk {
            k if k == VK_ESCAPE.0 => self.clear(),
            k if k == VK_BACK.0 => self.query.pop().is_some(),
            k if k == VK_SPACE.0 => {
                if !self.query.is_empty() && self.query.len() < MAX_LEN {
                    self.query.push(' ');
                    true
                } else {
                    false
                }
            }
            0x30..=0x39 => self.push(vk as u8 as char),
            0x41..=0x5A => self.push((vk as u8 as char).to_ascii_lowercase()),
            k if k == VK_OEM_MINUS.0 && !self.query.is_empty() => self.push('-'),
            k if k == VK_OEM_PERIOD.0 && !self.query.is_empty() => self.push('.'),
            _ => false,
        }
    }

    fn push(&mut self, ch: char) -> bool {
        if self.query.len() >= MAX_LEN {
            return false;
        }
        self.query.push(ch);
        true
    }

    /// Draws the compact filter pill at the top of `column` when active.
    pub fn view(&self, f: &mut Frame, column: &mut Stack, clear_id: HitId) {
        if self.query.is_empty() {
            return;
        }
        let c = f.theme.color;
        let rect = column.next(f.px(f.theme.metrics.control));
        let radius = f.control_radius(rect.height());
        f.fill(rect, radius, c.well);
        let inner = Rect {
            left: rect.left + f.px(10.0),
            right: rect.right - f.px(4.0),
            ..rect
        };
        let (glyph, rest) = inner.take_left(f.px(16.0), f.px(6.0));
        f.icon(glyph, Icon::Search, 14.0, c.tertiary);
        let (clear, text_rect) = rest.take_right(f.px(24.0), f.px(4.0));
        f.text_in(text_rect, &self.query, TextRole::Callout, c.label, Align::Start);
        f.icon_button(clear_id, clear, Icon::Close, 22.0, "Clear filter", false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_accumulates_edits_matches_and_clears_on_escape() {
        let mut f = TypeFilter::default();
        assert!(!f.active());
        assert!(!f.on_key_plain(VK_SPACE.0), "space does not start filtering");
        assert!(f.on_key_plain(b'S' as u16));
        assert!(f.on_key_plain(b'P' as u16));
        assert!(f.on_key_plain(b'O' as u16));
        assert_eq!(f.query(), "spo");
        assert!(f.matches("Spotify"));
        assert!(!f.matches("Discord"));
        assert!(f.begins("Play Spotify") && f.begins("spotify.exe") && !f.begins("Hotspot") && f.matches("Hotspot"));
        assert!(f.on_key_plain(VK_BACK.0));
        assert_eq!(f.query(), "sp");
        assert!(f.on_key_plain(VK_ESCAPE.0));
        assert!(!f.active());
        assert!(!f.on_key_plain(VK_ESCAPE.0), "second escape bubbles up to close flyout");
    }
}
