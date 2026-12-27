//! The Windows key opens the launcher (docs/bars.md, "Launcher"), and Win+N, Win+A and Win+B open the
//! notifications, quick settings and tray flyouts, through a low-level keyboard hook (`WH_KEYBOARD_LL`)
//! in our own process: Windows calls it on our thread, nothing is loaded into anyone else's. It's
//! only installed while one of its keys is wanted ([`Wants`]), on a thread of its own (a hook that
//! answers late is dropped by Windows), and it decides with a few comparisons and atomic loads per
//! key.
//!
//! Only a lone press and release replaces Start, and only Win+N, Win+A and Win+B (with nothing else
//! held) replace the action center and the taskbar's icons, all while `launcher.winKey` is on and the native taskbar is
//! hidden. The shortcuts of Windows' own tools are each a choice of the person (`config.json`,
//! `replace`): Win+E, Win+I, Win+R, Win+S, Win+Q, Win+V and Win+. for the launcher, Ctrl+Shift+Esc,
//! Win+Shift+S and Print Screen, Alt+Tab, and the volume keys with Win+Space. Win and a number are the dock's
//! where it replaces the taskbar. Where Explorer doesn't run at all (docs/no-explorer.md), Win+Tab,
//! the media keys and the shortcuts that were the taskbar's (Win+D, Win+M, Win+Home, Win+X,
//! Win+Pause) are Glaze's too; the virtual desktops still are Windows' own, and so are Win
//! and an arrow unless `arrange.keys` is on. Ctrl and the Windows key held together write what is
//! said once that is set up (`dictation.shortcut`, [`Talk`]). While windows arrange themselves
//! (`tiling`), its keys come before all others. With `arrange.drag` the mouse is followed for as long
//! as the Windows key is held ([`crate::drag`]). Every other key passes through.
//! - The release of a lone press is replayed as the unassigned key `vkE8`, then the release, and
//!   swallowed only once the replay is in. Explorer sees a Windows key combination, so Start
//!   stays closed (AutoHotkey's "menu mask key"), and the launcher opens.
//! - For Win+N, Win+A and Win+B the letter is swallowed (its press, repeats and release) after the mask
//!   key went in, so Explorer sees a combination and opens neither Start nor its own panel. The
//!   flyout opens on Win's release, replayed exactly like a lone press's: our injected input is
//!   then the last input, which is what lets the bar take the foreground (opening at the letter,
//!   with the user's own Win key still down, Windows refused it: measured). Win+Shift+S is the same.
//! - Print Screen and Ctrl+Shift+Esc are swallowed whole and open their app at once; the mask key
//!   is the last input then.
//! - Win+D and the like need no right to the foreground: they act at once as well, and again with
//!   every press while the Windows key stays down. Win and an arrow only show where the window
//!   goes; the release of the Windows key puts it there, and Escape before that doesn't.
//! - Ctrl and the Windows key are also how Windows' own shortcuts begin (Ctrl+Win+D and the like), so
//!   both go through, and only once they have been down for [`HOLD`] with nothing else does
//!   anybody listen. With Space it is said at once that it goes on without the keys.
//! - Alt+Tab, and Alt with the key above Tab for one app's windows, open the window switcher, which
//!   never has the keyboard: the hook keeps every key while it is open, and Alt's release, replayed like the Windows key's, takes the window. After
//!   Win+Tab and Ctrl+Alt+Tab it stays until Enter, Esc or a click ([`WinKey::reset`]).
//!
//! Everything goes through and Explorer acts as usual when a fullscreen app is in front (but for
//! Ctrl+Shift+Esc, which is how one gets out of a stuck game, and the keys of a capture), no bar can
//! open the flyout, the main loop is hung, or the replay failed (so a key never stays down).
//!
//! Windows shows the hook no key while an administrator's window is in front, and goes on without
//! it when the PC is too busy for an answer. The capture's keys are therefore also registered with
//! Windows ([`CaptureKeys`]), which works where Explorer hasn't taken them.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use glaze_config::tiling::{Binding, Command, Settings as Tiling};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, SendInput,
    UnregisterHotKey, VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_LCONTROL,
    VK_LBUTTON, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MBUTTON, VK_MENU, VK_RBUTTON, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_SNAPSHOT,
    VK_BACK, VK_DELETE, VK_DOWN, VK_HOME, VK_LEFT, VK_PAUSE, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, VK_OEM_1,
    VK_OEM_PERIOD, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP, VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, IsHungAppWindow, KBDLLHOOKSTRUCT, KillTimer,
    LLKHF_EXTENDED, MSG, PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WM_APP, WM_HOTKEY, WM_KEYDOWN, WM_SYSKEYDOWN, WM_TIMER,
};

use crate::actions::{Direction, MediaAction};
use crate::arrange::Arrow;
use crate::drag;
use crate::flyouts::{Done, unfold};
use crate::system::Desk;
use crate::wake::{Msg, Waker};

/// Unassigned virtual key: pressed between the Windows key's press and release, it makes them a
/// combination, so Start doesn't open.
const MASK: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

/// Ctrl and the Windows key are held this long before somebody listens: Windows' own shortcuts with
/// both are pressed faster.
const HOLD: Duration = Duration::from_millis(300);

pub use glaze_desktop::typing::OURS;

/// What a Windows key shortcut opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The Windows key alone, and Win+R, Win+S and Win+Q.
    Launcher,
    /// Win+N.
    Notifications,
    /// Win+A.
    Quick,
    /// Win+B: the notification area's icons.
    Tray,
    /// Win+V: the launcher's clipboard history.
    Clipboard,
    /// Win+E.
    Files,
    /// Win+I.
    Settings,
    /// Ctrl+Shift+Esc.
    Tasks,
    /// Print Screen or Win+Shift+S.
    Capture,
    /// Print Screen or Win+Shift+S observed while Windows' own capture engine handles them
    /// (never swallowed): shows the Transparency Board extension or hides an open board's toolbar.
    WindowsCapture,
    /// Win+. and Win+;: the launcher's emoji.
    Emoji,
    /// Alt+Tab, Win+Tab, and every key while the window switcher is open.
    Switch(Switch),
    Sound(Sound),
    /// The volume keys with Ctrl: the program in front.
    ProgramSound(Sound),
    Media(MediaAction),
    /// Win and a number: the dock's app at this place, from 0.
    App(u8),
    /// Win+D, Win+M and Win+Home: all windows.
    Desk(Desk),
    /// Win+Space: the next keyboard layout, with Shift the one before.
    Layout(Direction),
    /// Win and an arrow, and what comes of it.
    Arrange(Step),
    /// Win+X.
    Power,
    /// Win+Pause.
    About,
    /// Ctrl and the Windows key: write what is said.
    Dictate(Talk),
    /// For the windows that arrange themselves.
    Tile(Command),
}

/// What Ctrl and the Windows key together say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Talk {
    /// They are held: listen until they come up.
    Held,
    /// Space with them: listen without them.
    Free,
    /// One of them came up.
    Up,
    /// Another key while they are held: it may be a shortcut that was pressed slowly.
    Other,
}

/// What a key means to the window switcher. The first of `Next`, `Back`, `Same`, `SameBack` and
/// `Stay` opens it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    Next,
    Back,
    Left,
    Right,
    Up,
    Down,
    /// The next window of the same app, and the one before.
    Same,
    SameBack,
    /// Only the chosen window's app, or everything again.
    Only,
    /// A key with a character ([`crate::flyouts::language::characters`]): what is typed narrows
    /// the windows down.
    Letter(u16),
    /// Take the last character back.
    Erase,
    /// Open it, and leave it open.
    Stay,
    /// Close the chosen window.
    End,
    /// Go to the chosen window.
    Take,
    Cancel,
}

/// Choosing where the window in front goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Go(Arrow),
    /// With Shift: the same place on the display beside this one.
    Display(Direction),
    /// The Windows key came up: put it there.
    Put,
    /// Escape: leave it.
    Leave,
}

/// The keyboard's volume keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    Louder,
    Quieter,
    Mute,
}

/// Which keys are ours at the moment, as one bit each.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Wants(u32);

impl Wants {
    /// The Windows key alone, Win+N, Win+A and Win+B.
    pub const PANELS: Self = Self(1);
    pub const FILES: Self = Self(1 << 1);
    pub const CAPTURE: Self = Self(1 << 2);
    pub const TASKS: Self = Self(1 << 3);
    pub const SETTINGS: Self = Self(1 << 4);
    /// Win+R, Win+S, Win+Q, Win+V and Win+.
    pub const SEARCH: Self = Self(1 << 5);
    /// Alt+Tab.
    pub const SWITCHER: Self = Self(1 << 6);
    /// What shows a small panel over the dock: the volume keys, and Win+Space for the keyboard's language.
    pub const SOUND: Self = Self(1 << 7);
    /// Explorer doesn't run: its taskbar's shortcuts and the media keys too, and the volume keys
    /// also in a fullscreen app, as nobody else answers them.
    pub const ALONE: Self = Self(1 << 8);
    /// Win and a number.
    pub const DOCK: Self = Self(1 << 9);
    /// Win and an arrow.
    pub const ARROWS: Self = Self(1 << 10);
    /// Win and the mouse buttons.
    pub const DRAG: Self = Self(1 << 11);
    /// What is typed: a snippet unfolds from it ([`unfold`]).
    pub const TYPING: Self = Self(1 << 12);
    /// Ctrl and the Windows key, held.
    pub const SPEECH: Self = Self(1 << 13);
    /// What `tiling.keybindings` has.
    pub const TILING: Self = Self(1 << 14);
    /// Non-swallowing observer for Windows' Print Screen / Win+Shift+S so Transparency Board
    /// works as an extension alongside Windows Snipping Tool without replacing it.
    pub const BOARD_EXT: Self = Self(1 << 15);
    /// What needs a bar that can open flyouts.
    const FLYOUTS: Self = Self(Self::PANELS.0 | Self::SEARCH.0);

    /// These, and `more` if `on`.
    pub const fn with(self, more: Self, on: bool) -> Self {
        Self(if on { self.0 | more.0 } else { self.0 })
    }

    pub const fn any(self) -> bool {
        self.0 != 0
    }

    const fn has(self, one: Self) -> bool {
        self.0 & one.0 != 0
    }
}

/// The modifiers held besides the Windows key of a combination.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Held {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// The other Windows key.
    pub win: bool,
}

const CTRL: Held = Held { shift: false, ctrl: true, alt: false, win: false };

impl Held {
    fn any(self) -> bool {
        self != Self::default()
    }
}

impl Target {
    /// The key after the Windows key, if it is one of `wants`.
    fn of_letter(vk: u16, wants: Wants) -> Option<Self> {
        const TAB: u8 = VK_TAB.0 as u8;
        const PERIOD: u8 = VK_OEM_PERIOD.0 as u8;
        const SEMICOLON: u8 = VK_OEM_1.0 as u8;
        const PAUSE: u8 = VK_PAUSE.0 as u8;
        let (target, needs) = match u8::try_from(vk).ok()? {
            b'N' => (Self::Notifications, Wants::PANELS),
            b'A' => (Self::Quick, Wants::PANELS),
            b'B' => (Self::Tray, Wants::PANELS),
            b'E' => (Self::Files, Wants::FILES),
            b'I' => (Self::Settings, Wants::SETTINGS),
            b'Q'..=b'S' => (Self::Launcher, Wants::SEARCH),
            b'V' => (Self::Clipboard, Wants::SEARCH),
            PERIOD | SEMICOLON => (Self::Emoji, Wants::SEARCH),
            TAB => (Self::Switch(Switch::Stay), Wants::ALONE),
            b'X' => (Self::Power, Wants::ALONE),
            PAUSE => (Self::About, Wants::ALONE),
            number @ b'1'..=b'9' => (Self::App(number - b'1'), Wants::DOCK),
            b'0' => (Self::App(9), Wants::DOCK),
            _ => return None,
        };
        wants.has(needs).then_some(target)
    }

    /// A key with the Windows key that acts at once: none of these needs the foreground.
    fn of_window_key(vk: u16, mods: Held, wants: Wants) -> Option<Self> {
        const D: VIRTUAL_KEY = VIRTUAL_KEY(b'D' as u16);
        const M: VIRTUAL_KEY = VIRTUAL_KEY(b'M' as u16);
        if wants.has(Wants::TILING)
            && !mods.win
            && let Ok(keys) = TILING.try_read()
            && let Some(command) = Tiling::command(&keys, vk, mods.ctrl, mods.shift, mods.alt)
        {
            return Some(Self::Tile(command));
        }
        if vk == VK_SPACE.0 && mods == CTRL && wants.has(Wants::SPEECH) {
            return Some(Self::Dictate(Talk::Free));
        }
        if mods.ctrl || mods.alt || mods.win {
            return None;
        }
        if wants.has(Wants::ARROWS)
            && let Some(step) = Step::of(VIRTUAL_KEY(vk), mods.shift)
        {
            return Some(Self::Arrange(step));
        }
        if vk == VK_SPACE.0 && wants.has(Wants::SOUND) {
            return Some(Self::Layout(if mods.shift { Direction::Left } else { Direction::Right }));
        }
        if !wants.has(Wants::ALONE) {
            return None;
        }
        Some(match (VIRTUAL_KEY(vk), mods.shift) {
            (D, false) => Self::Desk(Desk::Toggle),
            (M, false) => Self::Desk(Desk::Clear),
            (M, true) => Self::Desk(Desk::Back),
            (VK_HOME, false) => Self::Desk(Desk::Others),
            _ => return None,
        })
    }

    /// A key of its own that has nothing to do with the others held.
    /// With Ctrl the volume keys are for the program in front.
    fn of_media_key(vk: u16, wants: Wants, mods: Held) -> Option<Self> {
        let sound = |key| (if mods.ctrl { Self::ProgramSound(key) } else { Self::Sound(key) }, Wants::SOUND);
        let (target, needs) = match VIRTUAL_KEY(vk) {
            VK_VOLUME_UP => sound(Sound::Louder),
            VK_VOLUME_DOWN => sound(Sound::Quieter),
            VK_VOLUME_MUTE => sound(Sound::Mute),
            VK_MEDIA_PLAY_PAUSE => (Self::Media(MediaAction::Toggle), Wants::ALONE),
            VK_MEDIA_NEXT_TRACK => (Self::Media(MediaAction::Next), Wants::ALONE),
            VK_MEDIA_PREV_TRACK => (Self::Media(MediaAction::Previous), Wants::ALONE),
            _ => return None,
        };
        wants.has(needs).then_some(target)
    }
}

impl Step {
    fn of(key: VIRTUAL_KEY, shift: bool) -> Option<Self> {
        Some(match (key, shift) {
            (VK_LEFT, false) => Self::Go(Arrow::Left),
            (VK_RIGHT, false) => Self::Go(Arrow::Right),
            (VK_UP, false) => Self::Go(Arrow::Up),
            (VK_DOWN, false) => Self::Go(Arrow::Down),
            (VK_LEFT, true) => Self::Display(Direction::Left),
            (VK_RIGHT, true) => Self::Display(Direction::Right),
            _ => return None,
        })
    }
}

impl Switch {
    fn of(vk: u16, shift: bool) -> Option<Self> {
        Some(match VIRTUAL_KEY(vk) {
            VK_TAB if shift => Self::Back,
            VK_TAB => Self::Next,
            VK_LEFT => Self::Left,
            VK_RIGHT => Self::Right,
            VK_UP => Self::Up,
            VK_DOWN => Self::Down,
            ABOVE_TAB if shift => Self::SameBack,
            ABOVE_TAB => Self::Same,
            VK_SPACE => Self::Only,
            VK_BACK => Self::Erase,
            VK_DELETE => Self::End,
            VK_RETURN => Self::Take,
            VK_ESCAPE => Self::Cancel,
            _ if is_letter(vk) => Self::Letter(vk),
            _ => return None,
        })
    }
}

/// What the hook does with one key event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Pass,
    /// The release of the Windows key, alone or after Win+N / Win+A: swallow it, replay it
    /// masked and open the flyout.
    Open(Target),
    /// The letter of Win+N, Win+A and the like: mask the combination and swallow the letter (the flyout
    /// opens on Win's release). If the hook can't, [`Machine::cancel_swallow`] lets the letter
    /// through.
    Panel(Target),
    /// A key that is no Windows key combination (Print Screen, Ctrl+Shift+Esc, Alt+Tab), or one
    /// that needs no right to the foreground: swallow it and do its thing now.
    Now(Target),
    /// The rest of a swallowed letter (its repeats and its release).
    Swallow,
}

/// Follows the Windows key: pressed, then whether anything else happened before its release.
#[derive(Debug, Default)]
pub struct Machine {
    /// The Windows key being held (`VK_LWIN` or `VK_RWIN`).
    held: Option<u16>,
    /// Something else was pressed while it was held.
    combo: bool,
    /// The letter of Win+N / Win+A being swallowed, until its release.
    swallowing: Option<u16>,
    /// Ctrl and the Windows key are down and nothing else was pressed since.
    pair: Pair,
    /// The swallowed key goes along a row of windows for as long as it is held.
    going: Option<Target>,
    /// The flyout that letter asked for, opened when Win comes up.
    panel: Option<Target>,
    /// The window switcher is open: every key is its own, until Alt comes up or it is left.
    switching: Option<Until>,
    /// The epoch this state belongs to (see [`Machine::sync`]).
    epoch: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Pair {
    #[default]
    No,
    /// For less than [`HOLD`].
    New,
    /// Somebody listens for as long as they are.
    Held,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Until {
    AltComesUp,
    Left,
}

/// The key above Tab, ` on a US keyboard. Its own code depends on the layout, so it gets one that
/// Windows has for no key.
const ABOVE_TAB: VIRTUAL_KEY = VIRTUAL_KEY(0x100);

/// `vk` as the switcher knows it: `scan` tells the key above Tab, unless an input method has it.
fn by_place(vk: u16, scan: u32) -> u16 {
    if scan == 0x29 && is_letter(vk) { ABOVE_TAB.0 } else { vk }
}

/// A key that types a character: a letter, a digit or one of the layout's own.
fn is_letter(vk: u16) -> bool {
    matches!(vk, 0x30..=0x39 | 0x41..=0x5A | 0xBA..=0xC0 | 0xDB..=0xDF | 0xE2)
}

fn is_win(vk: u16) -> bool {
    vk == VK_LWIN.0 || vk == VK_RWIN.0
}

/// The Windows key that is down.
fn win_down() -> Option<u16> {
    // SAFETY: read-only queries of the keyboard's state.
    [VK_LWIN.0, VK_RWIN.0].into_iter().find(|vk| unsafe { GetAsyncKeyState(i32::from(*vk)) < 0 })
}

fn is_alt(vk: u16) -> bool {
    [VK_MENU.0, VK_LMENU.0, VK_RMENU.0].contains(&vk)
}

fn is_ctrl(vk: u16) -> bool {
    [VK_CONTROL.0, VK_LCONTROL.0, VK_RCONTROL.0].contains(&vk)
}

fn is_shift_or_ctrl(vk: u16) -> bool {
    is_ctrl(vk) || [VK_SHIFT.0, VK_LSHIFT.0, VK_RSHIFT.0].contains(&vk)
}

impl Machine {
    /// What a key event means to Ctrl and the Windows key held together, asked before
    /// [`Self::on_key`]: `Held` once they have to stay down for [`HOLD`] from now on
    /// ([`Self::hold`]). The key itself goes its own way.
    fn pair(&mut self, vk: u16, down: bool, wants: Wants, mods: Held) -> Option<Talk> {
        let one_of_them = is_ctrl(vk) || is_win(vk);
        match (self.pair, down) {
            (Pair::No, true) if wants.has(Wants::SPEECH) && self.switching.is_none() => {
                let second = if is_win(vk) {
                    self.held.is_none() && mods == CTRL
                } else {
                    is_ctrl(vk) && self.held.is_some() && !self.combo && !mods.any()
                };
                if second {
                    self.pair = Pair::New;
                    return Some(Talk::Held);
                }
                None
            }
            (Pair::No, _) => None,
            // The repeats of a key that stays down.
            (_, true) if one_of_them => None,
            (_, true) if vk == VK_SPACE.0 && mods == CTRL => {
                self.pair = Pair::No;
                None
            }
            (Pair::New, true) => {
                self.pair = Pair::No;
                None
            }
            (Pair::Held, true) => Some(Talk::Other),
            (pair, false) if one_of_them => {
                self.pair = Pair::No;
                (pair == Pair::Held).then_some(Talk::Up)
            }
            (_, false) => None,
        }
    }

    /// The Windows key was for something else, which isn't a key.
    fn used(&mut self) {
        self.combo = true;
        if self.pair == Pair::New {
            self.pair = Pair::No;
        }
    }

    /// [`HOLD`] is over: whether the two are still down with nothing else.
    fn hold(&mut self) -> bool {
        let new = self.pair == Pair::New;
        if new {
            self.pair = Pair::Held;
        }
        new
    }

    /// One key event. `ours` is input the bars injected themselves (the replay below, the native
    /// Start fallback, desktop switching): it passes and changes nothing, so the fallback can't
    /// loop back here. Everyone else's input counts, injected or not (on-screen keyboards,
    /// remote desktop, key remappers).
    ///
    /// `mods` are the other modifiers held right now. A Windows key pressed or released while one
    /// is held, or overlapping with another key's release, is a chord and never opens the
    /// launcher or a single-letter shortcut.
    pub fn on_key(&mut self, vk: u16, down: bool, ours: bool, wants: Wants, mods: Held) -> Action {
        if ours {
            return Action::Pass;
        }
        let modifiers_down = mods.any();
        if let Some(target) = Target::of_media_key(vk, wants, mods) {
            // Its repeats count too.
            return if down { Action::Now(target) } else { Action::Swallow };
        }
        if self.swallowing == Some(vk) {
            if let Some(target) = self.going.filter(|_| down) {
                return Action::Now(target);
            }
            if !down {
                (self.swallowing, self.going) = (None, None);
            }
            return Action::Swallow;
        }
        if let Some(until) = self.switching {
            return self.switch(until, vk, down, mods);
        }
        if down && mods.alt && !mods.win && self.held.is_none() && wants.has(Wants::SWITCHER) {
            let opens = match (VIRTUAL_KEY(vk), mods.ctrl) {
                (VK_TAB, true) => Some((Until::Left, Switch::Stay)),
                // With Ctrl it is AltGr, which types.
                (VK_TAB | ABOVE_TAB, false) => Switch::of(vk, mods.shift).map(|key| (Until::AltComesUp, key)),
                _ => None,
            };
            if let Some((until, key)) = opens {
                self.switching = Some(until);
                return Action::Now(Target::Switch(key));
            }
        }
        if down && self.held.is_none() {
            const CTRL_SHIFT: Held = Held { shift: true, ctrl: true, alt: false, win: false };
            let now = if vk == VK_SNAPSHOT.0 && !modifiers_down && wants.has(Wants::CAPTURE) {
                Some(Target::Capture)
            } else if vk == VK_ESCAPE.0 && mods == CTRL_SHIFT && wants.has(Wants::TASKS) {
                Some(Target::Tasks)
            } else {
                None
            };
            if let Some(target) = now {
                self.swallowing = Some(vk);
                return Action::Now(target);
            }
        }
        match (self.held, down) {
            (Some(held), true) if vk == held => {
                if modifiers_down {
                    self.combo = true;
                }
                Action::Pass
            }
            (Some(_), true) => {
                const PUT: Option<Target> = Some(Target::Arrange(Step::Put));
                if vk == VK_ESCAPE.0 && self.panel == PUT {
                    self.panel = None;
                    self.swallowing = Some(vk);
                    return Action::Now(Target::Arrange(Step::Leave));
                }
                if let Some(target) = Target::of_window_key(vk, mods, wants) {
                    self.combo = true;
                    self.swallowing = Some(vk);
                    if matches!(target, Target::Arrange(_)) {
                        self.panel = PUT;
                    }
                    self.going = matches!(target, Target::Tile(Command::Focus(_))).then_some(target);
                    return Action::Now(target);
                }
                // The first key after the Windows key, if it's a wanted one: only when no modifier
                // was held before or during the Windows key press.
                // Win+Shift+S has Shift, whichever of the two went down first.
                const SHIFT: Held = Held { shift: true, ctrl: false, alt: false, win: false };
                let panel = if wants.has(Wants::CAPTURE) && vk == u16::from(b'S') && mods == SHIFT {
                    Some(Target::Capture)
                } else if self.combo || modifiers_down {
                    None
                } else {
                    Target::of_letter(vk, wants)
                };
                self.combo = true;
                match panel {
                    Some(target) => {
                        self.swallowing = Some(vk);
                        self.panel = Some(target);
                        Action::Panel(target)
                    }
                    None => Action::Pass,
                }
            }
            (Some(held), false) if vk == held => {
                let lone = !self.combo && !modifiers_down;
                let panel = self.panel.take();
                self.held = None;
                self.combo = false;
                if panel == Some(Target::Switch(Switch::Stay)) {
                    self.switching = Some(Until::Left);
                }
                match (lone, panel) {
                    (true, _) if wants.has(Wants::PANELS) => Action::Open(Target::Launcher),
                    (false, Some(target)) => Action::Open(target),
                    _ => Action::Pass,
                }
            }
            (Some(_), false) => {
                // Another key came up while Win was held (e.g. Ctrl+Win where Ctrl went down
                // first and came up before Win): treat the overlap as a chord, not a lone press.
                self.combo = true;
                Action::Pass
            }
            (None, true) if is_win(vk) => {
                self.held = Some(vk);
                self.combo = modifiers_down;
                Action::Pass
            }
            _ => Action::Pass,
        }
    }

    /// A key while the switcher is open.
    fn switch(&mut self, until: Until, vk: u16, down: bool, mods: Held) -> Action {
        if is_alt(vk) && !down && until == Until::AltComesUp {
            self.switching = None;
            return Action::Open(Target::Switch(Switch::Take));
        }
        if is_alt(vk) || is_shift_or_ctrl(vk) || is_win(vk) {
            return Action::Pass;
        }
        // What isn't the switcher's reaches no app behind it either.
        let Some(key) = Switch::of(vk, mods.shift).filter(|_| down) else {
            return Action::Swallow;
        };
        if matches!(key, Switch::Take | Switch::Cancel) {
            self.switching = None;
            self.swallowing = Some(vk);
        }
        Action::Now(Target::Switch(key))
    }

    /// Non-swallowing detection of Windows' own capture keys (`Print Screen` alone or
    /// `Win+Shift+S`) when Glaze is not replacing Windows' capture engine.
    fn observed_windows_capture(
        &self,
        vk: u16,
        down: bool,
        ours: bool,
        wants: Wants,
        mods: Held,
    ) -> bool {
        if !down || ours || !wants.has(Wants::BOARD_EXT) || wants.has(Wants::CAPTURE) {
            return false;
        }
        const SHIFT: Held = Held {
            shift: true,
            ctrl: false,
            alt: false,
            win: false,
        };
        if vk == VK_SNAPSHOT.0 && !mods.any() && self.held.is_none() {
            return true;
        }
        vk == u16::from(b'S') && mods == SHIFT && self.held.is_some()
    }

    /// The hook couldn't open the flyout for the [`Action::Panel`] it was just given: the letter
    /// goes through to Explorer after all, with its repeats and release.
    pub fn cancel_swallow(&mut self) {
        self.swallowing = None;
        self.panel = None;
        self.switching = None;
    }

    /// This Windows key is down though nobody saw it go down (an administrator's window was in
    /// front, or the state was just forgotten).
    fn missed_win(&mut self, vk: u16) {
        if self.held.is_none() {
            (self.held, self.combo) = (Some(vk), true);
        }
    }

    /// Forgets what was seen in an earlier epoch: a press that went down before the session
    /// locked may never come up here, and would make the next lone press look like a repeat.
    pub fn sync(&mut self, epoch: u32) {
        if epoch != self.epoch {
            *self = Self {
                epoch,
                ..Self::default()
            };
        }
    }
}

// What the hook reads per key, kept current by the main loop (the hook must never wait on it).
/// The keys that are ours ([`Wants`]).
static WANTS: AtomicU32 = AtomicU32::new(0);
/// A bar can show a flyout right now; until then the flyouts' keys stay with Explorer.
static ENABLED: AtomicBool = AtomicBool::new(false);
/// A fullscreen app is in front: Start keeps the key.
static FULLSCREEN: AtomicBool = AtomicBool::new(false);
/// Bumped when the session locks or unlocks, and while the hook is disabled.
static EPOCH: AtomicU32 = AtomicU32::new(0);
/// A window of the main loop: while it's hung, Start keeps the key (no launcher would open).
static MAIN: AtomicIsize = AtomicIsize::new(0);
/// The keys of [`Wants::TILING`].
static TILING: RwLock<Vec<Binding>> = RwLock::new(Vec::new());
/// All the arranged windows are shown at once: Escape closes that.
static OVERVIEW: AtomicBool = AtomicBool::new(false);
/// The hook's thread, for [`WANTS_CHANGED`].
static THREAD: AtomicU32 = AtomicU32::new(0);
/// To the hook's thread: look at [`WANTS`] again.
const WANTS_CHANGED: u32 = WM_APP + 1;

thread_local! {
    static HOOK: RefCell<(Machine, Option<Waker>)> = RefCell::new((Machine::default(), None));
    /// The timer of [`HOLD`] that counts, and none that was set before it.
    static HOLDING: Cell<usize> = const { Cell::new(0) };
    /// When the last capture was asked for.
    static CAPTURED: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Win+Shift+S and Print Screen, registered with Windows for the times the hook doesn't get them.
/// It swallows them otherwise, so these stay silent. Belongs to the hook's thread.
#[derive(Default)]
struct CaptureKeys([bool; 2]);

impl CaptureKeys {
    const KEYS: [(HOT_KEY_MODIFIERS, u16); 2] =
        [(HOT_KEY_MODIFIERS(MOD_WIN.0 | MOD_SHIFT.0), b'S' as u16), (HOT_KEY_MODIFIERS(0), VK_SNAPSHOT.0)];

    /// Registers what is wanted and free: Explorer has them while it runs.
    fn follow(&mut self) {
        let wanted = Wants(WANTS.load(Ordering::Relaxed)).has(Wants::CAPTURE);
        for (id, ((mods, vk), on)) in Self::KEYS.into_iter().zip(&mut self.0).enumerate() {
            // SAFETY: hotkeys of this thread, without a window.
            unsafe {
                if *on && !wanted {
                    let _ = UnregisterHotKey(None, id as i32);
                    *on = false;
                } else if !*on && wanted {
                    *on = RegisterHotKey(None, id as i32, mods | MOD_NOREPEAT, vk.into()).is_ok();
                }
            }
        }
    }

    /// Windows says one was pressed, so the hook hasn't kept it.
    fn pressed() {
        HOOK.with(|hook| hook.borrow_mut().0.cancel_swallow());
        send_mask();
        open(Target::Capture);
    }
}

impl Drop for CaptureKeys {
    fn drop(&mut self) {
        for id in (0..).zip(self.0).filter(|(_, on)| *on).map(|(id, _)| id) {
            // SAFETY: registered above, on this thread.
            let _ = unsafe { UnregisterHotKey(None, id) };
        }
    }
}

/// The hook's thread, while installed.
pub struct WinKey {
    thread: u32,
    handle: Option<JoinHandle<()>>,
}

impl WinKey {
    /// Installs the hook. `main` is a window of the main loop, watched for hangs.
    pub fn start(waker: Waker, main: HWND) -> Option<Self> {
        MAIN.store(main.0 as isize, Ordering::Relaxed);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let handle = std::thread::Builder::new()
            .name("winkey".into())
            .spawn(move || {
                HOOK.with(|hook| hook.borrow_mut().1 = Some(waker));
                // Every key waits for this thread, and Windows goes on without it when it is late.
                // SAFETY: this thread's own handle.
                let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
                // SAFETY: a low-level hook with a 'static procedure, on this thread, removed below.
                let hook = unsafe {
                    let module = GetModuleHandleW(None).ok();
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), module.map(Into::into), 0)
                };
                // Before saying it's ready: a quit posted from now on is kept.
                crate::wake::make_queue();
                // SAFETY: no preconditions.
                let _ = ready_tx.send((unsafe { GetCurrentThreadId() }, hook.is_ok()));
                let Ok(hook) = hook else { return };
                let mut keys = CaptureKeys::default();
                keys.follow();
                let mut msg = MSG::default();
                // SAFETY: this thread's own message loop; the hook is called from it.
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                        match msg.message {
                            WANTS_CHANGED => keys.follow(),
                            WM_TIMER => held_long(msg.wParam.0),
                            WM_HOTKEY => CaptureKeys::pressed(),
                            _ => {
                                DispatchMessageW(&msg);
                            }
                        }
                    }
                    let _ = UnhookWindowsHookEx(hook);
                }
            })
            .ok()?;
        let (thread, installed) = ready_rx.recv().ok()?;
        if !installed {
            log::warn!("couldn't install the Windows key hook");
            let _ = handle.join();
            return None;
        }
        THREAD.store(thread, Ordering::Relaxed);
        log::info!("Windows key hook installed");
        Some(Self {
            thread,
            handle: Some(handle),
        })
    }

    /// Whether a bar can open a flyout.
    pub fn set_enabled(on: bool) {
        if ENABLED.swap(on, Ordering::Relaxed) && !on {
            Self::reset();
        }
    }

    pub fn set_fullscreen(on: bool) {
        FULLSCREEN.store(on, Ordering::Relaxed);
    }

    /// Updated by config reload, never by doing I/O inside the keyboard callback.
    pub fn set_wants(wants: Wants) {
        if WANTS.swap(wants.0, Ordering::Relaxed) != wants.0 {
            Self::reset();
            let thread = THREAD.load(Ordering::Relaxed);
            if thread != 0 {
                // SAFETY: a message without pointers; one to a thread that ended is refused.
                let _ = unsafe { PostThreadMessageW(thread, WANTS_CHANGED, WPARAM(0), LPARAM(0)) };
            }
        }
    }

    pub fn set_tiling(keys: Vec<Binding>) {
        *TILING.write().unwrap() = keys;
    }

    /// The overview of the workspaces is on the screen.
    pub fn set_overview(open: bool) {
        OVERVIEW.store(open, Ordering::Relaxed);
    }

    /// Whether the Windows key is down.
    pub fn held() -> bool {
        win_down().is_some()
    }

    /// The hook starts over with the next key (the session locked or unlocked, or the window
    /// switcher closed by itself).
    pub fn reset() {
        EPOCH.fetch_add(1, Ordering::Relaxed);
    }
}

impl Drop for WinKey {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            THREAD.store(0, Ordering::Relaxed);
            // The thread unhooks and exits on WM_QUIT.
            crate::wake::quit_thread(self.thread, handle);
        }
        log::info!("Windows key hook removed");
    }
}

/// Whether `target` can open now: no fullscreen app in front (a capture is wanted of those too),
/// and a main loop that answers (it does the opening).
fn can_open(target: Target) -> bool {
    let main = HWND(MAIN.load(Ordering::Relaxed) as *mut c_void);
    let over_fullscreen = match target {
        Target::Tasks | Target::Capture | Target::WindowsCapture => true,
        Target::Sound(_)
        | Target::Media(_)
        | Target::App(_)
        | Target::Desk(_)
        | Target::Layout(_) => Wants(WANTS.load(Ordering::Relaxed)).has(Wants::ALONE),
        _ => false,
    };
    // SAFETY: a read-only query; a stale handle reads as not hung.
    (over_fullscreen || !FULLSCREEN.load(Ordering::Relaxed)) && !unsafe { IsHungAppWindow(main) }.as_bool()
}

unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for WH_KEYBOARD_LL with HC_ACTION, lParam is a KBDLLHOOKSTRUCT.
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let ours = key.dwExtraInfo == OURS;
        let vk = by_place(key.vkCode as u16, key.scanCode);
        if vk == VK_ESCAPE.0 && drag::take_back() {
            return LRESULT(1);
        }
        let mut mods = modifiers_held();
        mods.win = is_win(vk) && other_win_held(vk);
        if down && !ours && OVERVIEW.load(Ordering::Relaxed) && in_overview(vk, mods) {
            return LRESULT(1);
        }
        let (action, talk, observed_capture) = HOOK.with(|hook| {
            let Ok(mut hook) = hook.try_borrow_mut() else {
                return (Action::Pass, None, false);
            };
            hook.0.sync(EPOCH.load(Ordering::Relaxed));
            let mut wants = Wants(WANTS.load(Ordering::Relaxed));
            if !ENABLED.load(Ordering::Relaxed) {
                wants.0 &= !Wants::FLYOUTS.0;
            }
            if !wants.any() {
                return (Action::Pass, None, false);
            }
            if down && !ours && vk == u16::from(b'S') && mods.shift
                && let Some(win) = win_down()
            {
                hook.0.missed_win(win);
            }
            let observed_capture = hook.0.observed_windows_capture(vk, down, ours, wants, mods);
            let talk = if ours { None } else { hook.0.pair(vk, down, wants, mods) };
            (hook.0.on_key(vk, down, ours, wants, mods), talk, observed_capture)
        });
        if observed_capture && action == Action::Pass && can_open(Target::WindowsCapture) {
            open(Target::WindowsCapture);
        }
        match talk {
            // SAFETY: a timer of this thread, whose messages come to its loop.
            Some(Talk::Held) => HOLDING.set(unsafe { SetTimer(None, 0, HOLD.as_millis() as u32, None) }),
            Some(talk) => open(Target::Dictate(talk)),
            None => {}
        }
        if is_win(vk) && !ours {
            follow_mouse(down);
        }
        if down && !ours && action == Action::Pass {
            type_on(key, mods);
        }
        if action != Action::Pass || is_win(vk) {
            log::debug!(
                "Windows key hook: vk {:#x} down={down} ours={ours} {mods:?}: {action:?}",
                key.vkCode
            );
        }
        match action {
            // The switcher closes whatever becomes of the key.
            Action::Open(target @ Target::Switch(Switch::Take)) => {
                let replayed = replay_masked(key);
                open(target);
                if replayed {
                    return LRESULT(1);
                }
            }
            // Needs no right to the foreground, so no input of ours.
            Action::Now(target @ (Target::Sound(_) | Target::Media(_))) => {
                if can_open(target) {
                    open(target);
                    return LRESULT(1);
                }
            }
            // Swallowed; the replay carries the release.
            Action::Open(target)
                if can_open(target)
                    && (target != Target::Launcher || !mods.any())
                    && replay_masked(key) =>
            {
                open(target);
                return LRESULT(1);
            }
            Action::Now(target) if can_open(target) && send_mask() => {
                open(target);
                return LRESULT(1);
            }
            Action::Panel(target) if can_open(target) && send_mask() => return LRESULT(1),
            Action::Panel(_) | Action::Now(_) | Action::Open(Target::Switch(_)) => {
                HOOK.with(|hook| {
                    if let Ok(mut hook) = hook.try_borrow_mut() {
                        hook.0.cancel_swallow();
                    }
                });
            }
            Action::Swallow => return LRESULT(1),
            Action::Open(_) | Action::Pass => {}
        }
    }
    // SAFETY: passes the event on, as every hook must.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// `timer` ran out: when Ctrl and the Windows key are still down with nothing else, somebody
/// listens from now on.
fn held_long(timer: usize) {
    const TARGET: Target = Target::Dictate(Talk::Held);
    // SAFETY: a timer of this thread, and read-only queries of keys and mouse buttons.
    let down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0;
    let _ = unsafe { KillTimer(None, timer) };
    if timer != HOLDING.get() || !HOOK.with(|hook| hook.borrow_mut().0.hold()) {
        return;
    }
    let alone = down(VK_CONTROL) && win_down().is_some() && ![VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].into_iter().any(down);
    if alone && can_open(TARGET) && send_mask() {
        open(TARGET);
    } else {
        HOOK.with(|hook| hook.borrow_mut().0.pair = Pair::No);
    }
}

/// A key goes through to the program in front: with it, what was typed may be what a snippet
/// unfolds from.
fn type_on(key: &KBDLLHOOKSTRUCT, held: Held) {
    if !Wants(WANTS.load(Ordering::Relaxed)).has(Wants::TYPING) || FULLSCREEN.load(Ordering::Relaxed) {
        return;
    }
    if let Some(hit) = unfold::on_key(key.vkCode as u16, key.scanCode, held) {
        HOOK.with(|hook| {
            if let Ok(hook) = hook.try_borrow()
                && let Some(waker) = &hook.1
            {
                waker.send(Msg::Flyout(Done::Unfold(hit)));
            }
        });
    }
}

/// The Windows key went down or up: the mouse is followed in between, where that is wanted.
fn follow_mouse(down: bool) {
    if !down {
        return drag::leave();
    }
    if !Wants(WANTS.load(Ordering::Relaxed)).has(Wants::DRAG) || FULLSCREEN.load(Ordering::Relaxed) {
        return;
    }
    if let Some(waker) = HOOK.with(|hook| hook.try_borrow().ok().and_then(|hook| hook.1.clone())) {
        drag::listen(&waker);
    }
}

/// The Windows key that is held was for something else: neither Start nor the launcher opens
/// when it comes up. On the hook's thread; false if that can't be promised.
pub(crate) fn used() -> bool {
    let told = HOOK.with(|hook| hook.try_borrow_mut().map(|mut hook| hook.0.used()).is_ok());
    told && send_mask()
}

/// Tells the main loop to open `target`'s flyout.
fn open(target: Target) {
    // The hook and the registered key may both have seen one press.
    if matches!(target, Target::Capture | Target::WindowsCapture) {
        let now = Instant::now();
        let before = CAPTURED.replace(Some(now));
        if before.is_some_and(|then| now - then < Duration::from_millis(600)) {
            return;
        }
    }
    HOOK.with(|hook| {
        if let Ok(hook) = hook.try_borrow()
            && let Some(waker) = &hook.1
        {
            waker.send(Msg::Flyout(Done::WinKey(Instant::now(), target)));
        }
    });
}

/// Whether a key that went down is for the overview of the workspaces: the keys of windows that
/// arrange themselves work in it without the Windows key too, and nothing is typed behind it.
fn in_overview(vk: u16, mods: Held) -> bool {
    let modifier = is_win(vk) || matches!(VIRTUAL_KEY(vk), VK_SHIFT | VK_LSHIFT | VK_RSHIFT | VK_CONTROL | VK_LCONTROL | VK_RCONTROL | VK_MENU | VK_LMENU | VK_RMENU);
    if modifier || mods.ctrl || mods.alt || mods.win || WinKey::held() {
        return false;
    }
    let command = if [VK_ESCAPE.0, VK_RETURN.0, VK_SPACE.0].contains(&vk) {
        Some(Command::Overview)
    } else {
        TILING.read().ok().and_then(|keys| Tiling::command(&keys, vk, false, mods.shift, false))
    };
    if let Some(command) = command {
        // For the right to bring the chosen window to the front.
        send_mask();
        open(Target::Tile(command));
    }
    true
}

/// Is Shift, Ctrl or Alt (generic or left/right) physically down?
fn modifiers_held() -> Held {
    let any = |keys: &[VIRTUAL_KEY]| {
        keys.iter().any(|vk| {
            // SAFETY: read-only query of the async keyboard state.
            unsafe { GetAsyncKeyState(i32::from(vk.0)) < 0 }
        })
    };
    Held {
        shift: any(&[VK_SHIFT, VK_LSHIFT, VK_RSHIFT]),
        ctrl: any(&[VK_CONTROL, VK_LCONTROL, VK_RCONTROL]),
        alt: any(&[VK_MENU, VK_LMENU, VK_RMENU]),
        win: false,
    }
}

/// Is the *other* Windows key physically down alongside `vk`?
fn other_win_held(vk: u16) -> bool {
    let other = if vk == VK_LWIN.0 {
        VK_RWIN
    } else if vk == VK_RWIN.0 {
        VK_LWIN
    } else {
        return false;
    };
    // SAFETY: read-only query of the async keyboard state.
    unsafe { GetAsyncKeyState(i32::from(other.0)) < 0 }
}

/// A key press or release of ours (`OURS` in its extra info).
fn key_input(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                dwExtraInfo: OURS,
                ..Default::default()
            },
        },
    }
}

/// Whether all of `inputs` went in.
fn send(inputs: &[INPUT]) -> bool {
    // SAFETY: a valid input array and its element size.
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    sent as usize == inputs.len()
}

/// The mask key's press and release: Explorer sees the Windows key held with another key.
fn send_mask() -> bool {
    send(&[
        key_input(MASK, 0, KEYBD_EVENT_FLAGS(0)),
        key_input(MASK, 0, KEYEVENTF_KEYUP),
    ])
}

/// The mask key's press and release, then the Windows key's release as it came (its scan code
/// and extended flag). Whether all three went in: if not, the real release must pass.
fn replay_masked(release: &KBDLLHOOKSTRUCT) -> bool {
    let extended = if release.flags.0 & LLKHF_EXTENDED.0 != 0 {
        KEYEVENTF_EXTENDEDKEY
    } else {
        KEYBD_EVENT_FLAGS(0)
    };
    send(&[
        key_input(MASK, 0, KEYBD_EVENT_FLAGS(0)),
        key_input(MASK, 0, KEYEVENTF_KEYUP),
        key_input(
            VIRTUAL_KEY(release.vkCode as u16),
            release.scanCode as u16,
            KEYEVENTF_KEYUP | extended,
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    const LWIN: u16 = VK_LWIN.0;
    const RWIN: u16 = VK_RWIN.0;
    const E: u16 = 0x45;
    const SHIFT: u16 = 0x10;
    const OPEN: Action = Action::Open(Target::Launcher);
    const NONE: Held = Held { shift: false, ctrl: false, alt: false, win: false };
    const ALT: Held = Held { alt: true, ..NONE };
    const CTRL: Held = Held { ctrl: true, ..NONE };
    const PANELS: Wants = Wants::PANELS;
    const FILES: Wants = PANELS.with(Wants::FILES, true);

    #[test]
    fn files_is_opt_in_and_cancellable() {
        let mut machine = Machine::default();
        assert_eq!(machine.on_key(LWIN, true, false, FILES, NONE), Action::Pass);
        assert_eq!(machine.on_key(E, true, false, FILES, NONE), Action::Panel(Target::Files));
        assert_eq!(machine.on_key(E, true, false, FILES, NONE), Action::Swallow);
        assert_eq!(machine.on_key(E, false, false, FILES, NONE), Action::Swallow);
        assert_eq!(machine.on_key(LWIN, false, false, FILES, NONE), Action::Open(Target::Files));
        machine.on_key(LWIN, true, false, FILES, NONE);
        machine.on_key(E, true, false, FILES, NONE);
        machine.cancel_swallow();
        assert_eq!(machine.on_key(E, false, false, FILES, NONE), Action::Pass);
        assert_eq!(machine.on_key(LWIN, false, false, FILES, NONE), Action::Pass);
        for (vk, down) in [(LWIN, true), (E, true), (E, false), (LWIN, false)] {
            assert_eq!(machine.on_key(vk, down, false, PANELS, NONE), Action::Pass);
        }
    }

    fn run(events: &[(u16, bool, bool)]) -> Vec<Action> {
        let mut machine = Machine::default();
        events
            .iter()
            .map(|&(vk, down, ours)| machine.on_key(vk, down, ours, PANELS, NONE))
            .collect()
    }

    #[test]
    fn window_shortcuts_act_with_every_press_while_the_windows_key_is_down() {
        const D: u16 = b'D' as u16;
        let alone = PANELS.with(Wants::ALONE, true);
        let mut machine = Machine::default();
        machine.on_key(LWIN, true, false, alone, NONE);
        for _ in 0..2 {
            assert_eq!(machine.on_key(D, true, false, alone, NONE), Action::Now(Target::Desk(Desk::Toggle)));
            assert_eq!(machine.on_key(D, true, false, alone, NONE), Action::Swallow);
            assert_eq!(machine.on_key(D, false, false, alone, NONE), Action::Swallow);
        }
        assert_eq!(machine.on_key(D, true, false, alone, CTRL), Action::Pass, "a virtual desktop, Windows' own");
        assert_eq!(machine.on_key(LWIN, false, false, alone, NONE), Action::Pass, "no launcher after it");
        machine.on_key(LWIN, true, false, PANELS, NONE);
        assert_eq!(machine.on_key(D, true, false, PANELS, NONE), Action::Pass, "Explorer's own");
    }

    #[test]
    fn the_keys_of_windows_that_arrange_themselves_come_first_and_going_along_repeats() {
        const RIGHT: u16 = VK_RIGHT.0;
        const T: u16 = b'T' as u16;
        let wants = PANELS.with(Wants::TILING, true).with(Wants::ARROWS, true);
        WinKey::set_tiling(Tiling::default().keybindings);
        let mut machine = Machine::default();
        machine.on_key(LWIN, true, false, wants, NONE);
        let next = Action::Now(Target::Tile(Command::Focus(glaze_config::tiling::Direction::Right)));
        assert_eq!(machine.on_key(RIGHT, true, false, wants, NONE), next);
        assert_eq!(machine.on_key(RIGHT, true, false, wants, NONE), next, "held");
        assert_eq!(machine.on_key(RIGHT, false, false, wants, NONE), Action::Swallow);
        let shift = Held { shift: true, ..NONE };
        let along = Action::Now(Target::Tile(Command::Move(glaze_config::tiling::Direction::Right)));
        assert_eq!(machine.on_key(RIGHT, true, false, wants, shift), along);
        assert_eq!(machine.on_key(RIGHT, true, false, wants, shift), Action::Swallow, "a window goes one place at a time");
        assert_eq!(machine.on_key(RIGHT, false, false, wants, shift), Action::Swallow);
        assert_eq!(machine.on_key(T, true, false, wants, NONE), Action::Now(Target::Tile(Command::Tabbed)));
        machine.on_key(T, false, false, wants, NONE);
        assert_eq!(machine.on_key(LWIN, false, false, wants, NONE), Action::Pass, "no launcher after it");
        machine.on_key(LWIN, true, false, PANELS, NONE);
        assert_eq!(machine.on_key(RIGHT, true, false, PANELS, NONE), Action::Pass, "Windows' own");
    }

    #[test]
    fn ctrl_and_the_windows_key_are_held_to_speak() {
        const CONTROL: u16 = VK_LCONTROL.0;
        const D: u16 = b'D' as u16;
        let speech = PANELS.with(Wants::SPEECH, true);
        /// What a key means to the two, and what becomes of it.
        fn key(machine: &mut Machine, vk: u16, down: bool, wants: Wants, mods: Held) -> (Option<Talk>, Action) {
            (machine.pair(vk, down, wants, mods), machine.on_key(vk, down, false, wants, mods))
        }
        for windows_key_first in [true, false] {
            let press = |machine: &mut Machine| {
                let (first, second) = if windows_key_first { (LWIN, CONTROL) } else { (CONTROL, LWIN) };
                assert_eq!(key(machine, first, true, speech, NONE), (None, Action::Pass));
                let mods = if windows_key_first { NONE } else { CTRL };
                assert_eq!(key(machine, second, true, speech, mods), (Some(Talk::Held), Action::Pass));
                assert_eq!(key(machine, second, true, speech, CTRL), (None, Action::Pass), "its repeats");
            };
            // Held: from the hold until the first of the two comes up, with no launcher after it.
            let mut machine = Machine::default();
            press(&mut machine);
            assert!(machine.hold());
            assert_eq!(key(&mut machine, CONTROL, false, speech, CTRL), (Some(Talk::Up), Action::Pass));
            assert_eq!(key(&mut machine, LWIN, false, speech, NONE), (None, Action::Pass));
            // Let go before that, it was nothing.
            press(&mut machine);
            assert_eq!(key(&mut machine, LWIN, false, speech, CTRL), (None, Action::Pass));
            key(&mut machine, CONTROL, false, speech, CTRL);
            assert!(!machine.hold());
            // Windows' own shortcuts with both, pressed fast and slowly.
            press(&mut machine);
            assert_eq!(key(&mut machine, D, true, speech, CTRL), (None, Action::Pass));
            assert!(!machine.hold());
            key(&mut machine, LWIN, false, speech, CTRL);
            key(&mut machine, CONTROL, false, speech, CTRL);
            press(&mut machine);
            assert!(machine.hold());
            assert_eq!(key(&mut machine, D, true, speech, CTRL), (Some(Talk::Other), Action::Pass));
            key(&mut machine, LWIN, false, speech, CTRL);
            key(&mut machine, CONTROL, false, speech, CTRL);
            // With Space it goes on without them, before and after the hold.
            for held in [false, true] {
                press(&mut machine);
                assert!(!held || machine.hold());
                assert_eq!(key(&mut machine, VK_SPACE.0, true, speech, CTRL), (None, Action::Now(Target::Dictate(Talk::Free))));
                assert_eq!(key(&mut machine, VK_SPACE.0, false, speech, CTRL), (None, Action::Swallow));
                assert_eq!(key(&mut machine, LWIN, false, speech, CTRL), (None, Action::Pass));
                assert_eq!(key(&mut machine, CONTROL, false, speech, CTRL), (None, Action::Pass));
            }
        }
        // Not with Shift as well, not after another key, and not unless it is wanted.
        let mut machine = Machine::default();
        key(&mut machine, LWIN, true, speech, NONE);
        assert_eq!(key(&mut machine, CONTROL, true, speech, Held { shift: true, ..NONE }).0, None);
        let mut machine = Machine::default();
        key(&mut machine, LWIN, true, speech, NONE);
        key(&mut machine, D, true, speech, NONE);
        assert_eq!(key(&mut machine, CONTROL, true, speech, NONE).0, None);
        let mut machine = Machine::default();
        key(&mut machine, LWIN, true, PANELS, NONE);
        assert_eq!(key(&mut machine, CONTROL, true, PANELS, NONE).0, None);
    }

    #[test]
    fn numbers_are_the_docks_apps_and_open_with_the_release() {
        let dock = PANELS.with(Wants::DOCK, true);
        let mut machine = Machine::default();
        for (key, place) in [(b'1', 0), (b'9', 8), (b'0', 9)] {
            machine.on_key(LWIN, true, false, dock, NONE);
            assert_eq!(machine.on_key(key.into(), true, false, dock, NONE), Action::Panel(Target::App(place)));
            machine.on_key(key.into(), false, false, dock, NONE);
            assert_eq!(machine.on_key(LWIN, false, false, dock, NONE), Action::Open(Target::App(place)));
        }
    }

    #[test]
    fn a_lone_press_opens_the_launcher() {
        assert_eq!(
            run(&[(LWIN, true, false), (LWIN, false, false)]),
            [Action::Pass, OPEN]
        );
        assert_eq!(
            run(&[
                (RWIN, true, false),
                (RWIN, true, false),
                (RWIN, false, false)
            ]),
            [Action::Pass, Action::Pass, OPEN],
            "auto-repeat is still a lone press"
        );
    }

    const N: u16 = 0x4E;
    const A: u16 = 0x41;

    #[test]
    fn win_n_and_win_a_swallow_the_letter_and_open_their_flyouts_on_the_release() {
        use Action::{Open, Panel, Pass, Swallow};
        assert_eq!(
            run(&[
                (LWIN, true, false),
                (N, true, false),
                (N, true, false), // auto-repeat
                (N, false, false),
                (LWIN, false, false)
            ]),
            [
                Pass,
                Panel(Target::Notifications),
                Swallow,
                Swallow,
                Open(Target::Notifications)
            ],
            "the letter goes; Win's release opens the flyout, not the launcher"
        );
        assert_eq!(
            run(&[
                (RWIN, true, false),
                (A, true, false),
                (A, false, false),
                (RWIN, false, false)
            ]),
            [Pass, Panel(Target::Quick), Swallow, Open(Target::Quick)]
        );
        // Win let go before the letter: the letter's release is still swallowed.
        assert_eq!(
            run(&[
                (LWIN, true, false),
                (A, true, false),
                (LWIN, false, false),
                (A, false, false)
            ]),
            [Pass, Panel(Target::Quick), Open(Target::Quick), Swallow]
        );
        // The next lone press is the launcher again.
        assert_eq!(
            run(&[
                (LWIN, true, false),
                (N, true, false),
                (N, false, false),
                (LWIN, false, false),
                (LWIN, true, false),
                (LWIN, false, false)
            ])[5],
            OPEN
        );
    }

    #[test]
    fn only_the_first_key_after_the_windows_key_can_be_a_panel() {
        // Another key first (Win+E+N), or Win+Shift+N: Explorer's.
        assert_eq!(
            run(&[(LWIN, true, false), (E, true, false), (N, true, false)])[2],
            Action::Pass
        );
        assert_eq!(
            run(&[(LWIN, true, false), (SHIFT, true, false), (N, true, false)])[2],
            Action::Pass
        );
        // N alone, or our own N, is nobody's business.
        assert_eq!(
            run(&[(N, true, false), (N, false, false)]),
            [Action::Pass; 2]
        );
        assert_eq!(
            run(&[(LWIN, true, false), (N, true, true), (N, false, true)])[1..],
            [Action::Pass; 2]
        );
    }

    #[test]
    fn a_panel_that_cannot_open_lets_the_letter_through() {
        let mut machine = Machine::default();
        machine.on_key(LWIN, true, false, PANELS, NONE);
        assert_eq!(machine.on_key(A, true, false, PANELS, NONE), Action::Panel(Target::Quick));
        machine.cancel_swallow();
        assert_eq!(machine.on_key(A, false, false, PANELS, NONE), Action::Pass);
        assert_eq!(
            machine.on_key(LWIN, false, false, PANELS, NONE),
            Action::Pass,
            "no flyout was asked for, and it isn't a lone press"
        );
    }

    #[test]
    fn combinations_pass_through() {
        assert_eq!(
            run(&[
                (LWIN, true, false),
                (E, true, false),
                (E, false, false),
                (LWIN, false, false)
            ]),
            [Action::Pass; 4]
        );
        // Shift pressed and released inside the press: Win+Shift is a combination too.
        assert_eq!(
            run(&[
                (LWIN, true, false),
                (SHIFT, true, false),
                (SHIFT, false, false),
                (LWIN, false, false)
            ])[3],
            Action::Pass
        );
        // Both Windows keys.
        assert_eq!(
            run(&[
                (LWIN, true, false),
                (RWIN, true, false),
                (LWIN, false, false)
            ])[2],
            Action::Pass
        );
        // Our own keys during the press (desktop switching) don't count either way.
        assert_eq!(
            run(&[(LWIN, true, false), (E, true, true), (LWIN, false, false)])[2],
            OPEN
        );
    }

    #[test]
    fn a_new_epoch_forgets_a_press_that_never_came_up() {
        let mut machine = Machine::default();
        // Win went down, then the session locked (its release went to the secure desktop).
        assert_eq!(machine.on_key(LWIN, true, false, PANELS, NONE), Action::Pass);
        machine.sync(1);
        assert_eq!(machine.on_key(E, true, false, PANELS, NONE), Action::Pass);
        assert_eq!(machine.on_key(LWIN, true, false, PANELS, NONE), Action::Pass);
        assert_eq!(
            machine.on_key(LWIN, false, false, PANELS, NONE),
            OPEN,
            "E came before this press, so it isn't a combination"
        );
        // The same epoch again changes nothing.
        machine.on_key(LWIN, true, false, PANELS, NONE);
        machine.sync(1);
        assert_eq!(machine.on_key(LWIN, false, false, PANELS, NONE), OPEN);
    }

    #[test]
    fn our_own_input_and_strays_never_open_it() {
        assert_eq!(
            run(&[(LWIN, true, true), (LWIN, false, true)]),
            [Action::Pass; 2]
        );
        // A release without its press (the hook came in the middle), then a real lone press.
        assert_eq!(
            run(&[
                (LWIN, false, false),
                (LWIN, true, false),
                (LWIN, false, false)
            ]),
            [Action::Pass, Action::Pass, OPEN]
        );
        // After a combination, the next lone press counts again.
        assert_eq!(
            run(&[
                (LWIN, true, false),
                (E, true, false),
                (LWIN, false, false),
                (LWIN, true, false),
                (LWIN, false, false)
            ])[4],
            OPEN
        );
    }

    #[test]
    fn modifiers_held_before_win_never_trigger_launcher_or_panels() {
        const LCTRL: u16 = VK_LCONTROL.0;
        // Ctrl down -> Win down -> Win up -> Ctrl up (Ctrl still held at Win down and Win up).
        let mut machine = Machine::default();
        assert_eq!(machine.on_key(LCTRL, true, false, FILES, CTRL), Action::Pass);
        assert_eq!(machine.on_key(LWIN, true, false, FILES, CTRL), Action::Pass);
        assert_eq!(machine.on_key(LWIN, false, false, FILES, CTRL), Action::Pass);
        assert_eq!(machine.on_key(LCTRL, false, false, FILES, NONE), Action::Pass);

        // Ctrl down -> Win down -> Ctrl up -> Win up (Ctrl released before Win).
        assert_eq!(machine.on_key(LCTRL, true, false, FILES, CTRL), Action::Pass);
        assert_eq!(machine.on_key(LWIN, true, false, FILES, CTRL), Action::Pass);
        assert_eq!(machine.on_key(LCTRL, false, false, FILES, NONE), Action::Pass);
        assert_eq!(machine.on_key(LWIN, false, false, FILES, NONE), Action::Pass);

        // Even if modifiers_down was false on Win down, releasing another key while Win is held
        // marks the press as a chord so Win up does not trigger the launcher.
        assert_eq!(machine.on_key(LWIN, true, false, FILES, NONE), Action::Pass);
        assert_eq!(machine.on_key(LCTRL, false, false, FILES, NONE), Action::Pass);
        assert_eq!(machine.on_key(LWIN, false, false, FILES, NONE), Action::Pass);

        // Ctrl+Win+N / Ctrl+Win+A / Ctrl+Win+E never swallow the letter or open a panel.
        for letter in [N, A, E] {
            assert_eq!(machine.on_key(LCTRL, true, false, FILES, CTRL), Action::Pass);
            assert_eq!(machine.on_key(LWIN, true, false, FILES, CTRL), Action::Pass);
            assert_eq!(machine.on_key(letter, true, false, FILES, CTRL), Action::Pass);
            assert_eq!(machine.on_key(letter, false, false, FILES, CTRL), Action::Pass);
            assert_eq!(machine.on_key(LWIN, false, false, FILES, CTRL), Action::Pass);
            assert_eq!(machine.on_key(LCTRL, false, false, FILES, NONE), Action::Pass);
        }

        // The next genuine lone Windows press still opens the launcher.
        assert_eq!(machine.on_key(LWIN, true, false, FILES, NONE), Action::Pass);
        assert_eq!(machine.on_key(LWIN, false, false, FILES, NONE), OPEN);
    }

    #[test]
    fn capture_takes_print_screen_alone_and_win_shift_s_and_nothing_else() {
        const S: u16 = 0x53;
        const PRINT: u16 = VK_SNAPSHOT.0;
        let shifted = Held { shift: true, ..NONE };
        // Capture works without the launcher, which then leaves the Windows key alone.
        for wants in [FILES.with(Wants::CAPTURE, true), Wants::CAPTURE] {
            let mut machine = Machine::default();
            assert_eq!(machine.on_key(PRINT, true, false, wants, NONE), Action::Now(Target::Capture));
            assert_eq!(machine.on_key(PRINT, true, false, wants, NONE), Action::Swallow, "it repeats while held");
            assert_eq!(machine.on_key(PRINT, false, false, wants, NONE), Action::Swallow);
            // Alt+Print Screen copies the window in front, and Win+Print Screen saves the screen.
            assert_eq!(machine.on_key(PRINT, true, false, wants, CTRL), Action::Pass);
            assert_eq!(machine.on_key(PRINT, false, false, wants, CTRL), Action::Pass);
            machine.on_key(LWIN, true, false, wants, NONE);
            assert_eq!(machine.on_key(PRINT, true, false, wants, NONE), Action::Pass);
            assert_eq!(machine.on_key(LWIN, false, false, wants, NONE), Action::Pass);

            for shift_first in [true, false] {
                let win = if shift_first { shifted } else { NONE };
                machine.on_key(LWIN, true, false, wants, win);
                machine.on_key(SHIFT, true, false, wants, shifted);
                assert_eq!(machine.on_key(S, true, false, wants, shifted), Action::Panel(Target::Capture));
                assert_eq!(machine.on_key(S, false, false, wants, shifted), Action::Swallow);
                assert_eq!(machine.on_key(LWIN, false, false, wants, shifted), Action::Open(Target::Capture));
            }
            machine.on_key(LWIN, true, false, wants, NONE);
            let ctrl_too = Held { ctrl: true, ..shifted };
            assert_eq!(machine.on_key(S, true, false, wants, ctrl_too), Action::Pass);
            machine.on_key(LWIN, false, false, wants, NONE);
            machine.on_key(LWIN, true, false, wants, NONE);
            let lone = machine.on_key(LWIN, false, false, wants, NONE);
            assert_eq!(lone, if wants.has(Wants::PANELS) { OPEN } else { Action::Pass });

            // The Windows key went down while an administrator's window was in front.
            machine.missed_win(VK_RWIN.0);
            assert_eq!(machine.on_key(S, true, false, wants, shifted), Action::Panel(Target::Capture));
            machine.on_key(S, false, false, wants, shifted);
            assert_eq!(machine.on_key(VK_RWIN.0, false, false, wants, NONE), Action::Open(Target::Capture));
        }
        let mut machine = Machine::default();
        assert_eq!(machine.on_key(PRINT, true, false, FILES, NONE), Action::Pass, "off unless asked for");
    }

    #[test]
    fn windows_capture_extension_observes_print_screen_and_win_shift_s_without_swallowing() {
        const S: u16 = 0x53;
        const PRINT: u16 = VK_SNAPSHOT.0;
        let shifted = Held { shift: true, ..NONE };
        let wants = FILES.with(Wants::BOARD_EXT, true);
        let mut machine = Machine::default();

        // Plain Print Screen is observed and passed straight through to Windows.
        assert!(machine.observed_windows_capture(PRINT, true, false, wants, NONE));
        assert_eq!(machine.on_key(PRINT, true, false, wants, NONE), Action::Pass);
        assert!(!machine.observed_windows_capture(PRINT, false, false, wants, NONE));
        assert_eq!(machine.on_key(PRINT, false, false, wants, NONE), Action::Pass);

        // Alt+Print Screen and Win+Print Screen are left alone.
        assert!(!machine.observed_windows_capture(PRINT, true, false, wants, ALT));
        machine.on_key(LWIN, true, false, wants, NONE);
        assert!(!machine.observed_windows_capture(PRINT, true, false, wants, NONE));
        machine.on_key(LWIN, false, false, wants, NONE);

        // Win+Shift+S is observed and passed straight through to Windows Snipping Tool.
        machine.on_key(LWIN, true, false, wants, NONE);
        machine.on_key(SHIFT, true, false, wants, shifted);
        assert!(machine.observed_windows_capture(S, true, false, wants, shifted));
        assert_eq!(machine.on_key(S, true, false, wants, shifted), Action::Pass);
        assert_eq!(machine.on_key(S, false, false, wants, shifted), Action::Pass);
        assert_eq!(machine.on_key(LWIN, false, false, wants, shifted), Action::Pass);

        // When Glaze Capture replacement is active, BOARD_EXT stays silent.
        let replacing = wants.with(Wants::CAPTURE, true);
        assert!(!machine.observed_windows_capture(PRINT, true, false, replacing, NONE));
    }

    #[test]
    fn each_tool_of_windows_is_replaced_only_by_choice() {
        for (letter, wants, target) in [
            (b'I', Wants::SETTINGS, Target::Settings),
            (b'R', Wants::SEARCH, Target::Launcher),
            (b'S', Wants::SEARCH, Target::Launcher),
            (b'Q', Wants::SEARCH, Target::Launcher),
            (b'V', Wants::SEARCH, Target::Clipboard),
        ] {
            let mut machine = Machine::default();
            machine.on_key(LWIN, true, false, wants, NONE);
            assert_eq!(machine.on_key(letter.into(), true, false, wants, NONE), Action::Panel(target));
            assert_eq!(machine.on_key(letter.into(), false, false, wants, NONE), Action::Swallow);
            assert_eq!(machine.on_key(LWIN, false, false, wants, NONE), Action::Open(target));
            machine.on_key(LWIN, true, false, FILES, NONE);
            assert_eq!(machine.on_key(letter.into(), true, false, FILES, NONE), Action::Pass);
        }
    }

    #[test]
    fn task_manager_takes_ctrl_shift_esc_and_no_other_escape() {
        const ESC: u16 = VK_ESCAPE.0;
        let both = Held { shift: true, ..CTRL };
        let mut machine = Machine::default();
        assert_eq!(machine.on_key(ESC, true, false, Wants::TASKS, both), Action::Now(Target::Tasks));
        assert_eq!(machine.on_key(ESC, true, false, Wants::TASKS, both), Action::Swallow, "it repeats while held");
        assert_eq!(machine.on_key(ESC, false, false, Wants::TASKS, NONE), Action::Swallow);
        for held in [NONE, CTRL, Held { shift: true, ..NONE }, Held { alt: true, ..both }] {
            assert_eq!(machine.on_key(ESC, true, false, Wants::TASKS, held), Action::Pass);
        }
        assert_eq!(machine.on_key(ESC, true, false, FILES, both), Action::Pass);
    }

    #[test]
    fn alt_tab_keeps_every_key_until_alt_comes_up() {
        const TAB: u16 = VK_TAB.0;
        const ALT_KEY: u16 = VK_LMENU.0;
        let wants = Wants::SWITCHER;
        let now = |key| Action::Now(Target::Switch(key));
        let mut machine = Machine::default();
        assert_eq!(machine.on_key(TAB, true, false, FILES, ALT), Action::Pass, "Windows' own");
        assert_eq!(machine.on_key(TAB, true, false, wants, NONE), Action::Pass);
        assert_eq!(machine.on_key(TAB, true, false, wants, ALT), now(Switch::Next));
        assert_eq!(machine.on_key(TAB, false, false, wants, ALT), Action::Swallow);
        assert_eq!(machine.on_key(TAB, true, false, wants, Held { shift: true, ..ALT }), now(Switch::Back));
        assert_eq!(machine.on_key(VK_LEFT.0, true, false, wants, ALT), now(Switch::Left));
        assert_eq!(machine.on_key(E, true, false, wants, ALT), now(Switch::Letter(E)));
        assert_eq!(machine.on_key(E, false, false, wants, ALT), Action::Swallow);
        assert_eq!(machine.on_key(VK_BACK.0, true, false, wants, ALT), now(Switch::Erase));
        assert_eq!(machine.on_key(0x70, true, false, wants, ALT), Action::Swallow, "nothing opens behind it");
        assert_eq!(machine.on_key(ALT_KEY, false, false, wants, ALT), Action::Open(Target::Switch(Switch::Take)));
        assert_eq!(machine.on_key(E, true, false, wants, NONE), Action::Pass);

        // Esc leaves the window in front, and the rest of the keys to it.
        machine.on_key(TAB, true, false, wants, ALT);
        assert_eq!(machine.on_key(VK_ESCAPE.0, true, false, wants, ALT), now(Switch::Cancel));
        assert_eq!(machine.on_key(VK_ESCAPE.0, false, false, wants, ALT), Action::Swallow);
        assert_eq!(machine.on_key(ALT_KEY, false, false, wants, ALT), Action::Pass);
    }

    #[test]
    fn arrows_choose_a_place_until_the_windows_key_comes_up() {
        const LEFT: u16 = VK_LEFT.0;
        let wants = Wants::ARROWS;
        let step = |step| Target::Arrange(step);
        let mut machine = Machine::default();
        machine.on_key(LWIN, true, false, wants, NONE);
        assert_eq!(machine.on_key(LEFT, true, false, PANELS, NONE), Action::Pass, "Windows' own");
        let mut machine = Machine::default();
        machine.on_key(LWIN, true, false, wants, NONE);
        for _ in 0..2 {
            assert_eq!(machine.on_key(LEFT, true, false, wants, NONE), Action::Now(step(Step::Go(Arrow::Left))));
            // Held down it goes on by one only.
            assert_eq!(machine.on_key(LEFT, true, false, wants, NONE), Action::Swallow);
            assert_eq!(machine.on_key(LEFT, false, false, wants, NONE), Action::Swallow);
        }
        let shift = Held { shift: true, ..NONE };
        assert_eq!(machine.on_key(LEFT, true, false, wants, shift), Action::Now(step(Step::Display(Direction::Left))));
        machine.on_key(LEFT, false, false, wants, shift);
        assert_eq!(machine.on_key(LWIN, false, false, wants, NONE), Action::Open(step(Step::Put)));

        // Escape leaves the window, and the Windows key opens nothing then.
        machine.on_key(LWIN, true, false, wants, NONE);
        machine.on_key(LEFT, true, false, wants, NONE);
        machine.on_key(LEFT, false, false, wants, NONE);
        assert_eq!(machine.on_key(VK_ESCAPE.0, true, false, wants, NONE), Action::Now(step(Step::Leave)));
        assert_eq!(machine.on_key(VK_ESCAPE.0, false, false, wants, NONE), Action::Swallow);
        assert_eq!(machine.on_key(LWIN, false, false, wants, NONE), Action::Pass);
        // The virtual desktops stay Windows' own.
        machine.on_key(LWIN, true, false, wants, CTRL);
        assert_eq!(machine.on_key(LEFT, true, false, wants, CTRL), Action::Pass);
    }

    #[test]
    fn alt_and_the_key_above_tab_are_for_one_apps_windows() {
        let wants = Wants::SWITCHER;
        let grave = ABOVE_TAB.0;
        // ` in the US; ^ in Germany, where ` is the code of the ö elsewhere; Japan's input method.
        assert_eq!([(0xC0, 0x29), (0xDC, 0x29), (0xC0, 0x27), (0x19, 0x29)].map(|(vk, scan)| by_place(vk, scan)), [grave, grave, 0xC0, 0x19]);
        let mut machine = Machine::default();
        assert_eq!(machine.on_key(grave, true, false, FILES, ALT), Action::Pass);
        assert_eq!(machine.on_key(grave, true, false, wants, Held { ctrl: true, ..ALT }), Action::Pass, "AltGr types");
        assert_eq!(machine.on_key(grave, true, false, wants, ALT), Action::Now(Target::Switch(Switch::Same)));
        let back = machine.on_key(grave, true, false, wants, Held { shift: true, ..ALT });
        assert_eq!(back, Action::Now(Target::Switch(Switch::SameBack)));
        assert_eq!(machine.on_key(VK_LMENU.0, false, false, wants, ALT), Action::Open(Target::Switch(Switch::Take)));
    }

    #[test]
    fn win_tab_stays_open_until_a_window_is_taken() {
        const TAB: u16 = VK_TAB.0;
        let wants = Wants::SWITCHER.with(Wants::ALONE, true);
        let mut machine = Machine::default();
        for vk in [LWIN, TAB] {
            assert_eq!(machine.on_key(vk, true, false, Wants::SWITCHER, NONE), Action::Pass, "Explorer's");
        }
        let mut machine = Machine::default();
        machine.on_key(LWIN, true, false, wants, NONE);
        assert_eq!(machine.on_key(TAB, true, false, wants, NONE), Action::Panel(Target::Switch(Switch::Stay)));
        machine.on_key(TAB, false, false, wants, NONE);
        assert_eq!(machine.on_key(LWIN, false, false, wants, NONE), Action::Open(Target::Switch(Switch::Stay)));
        assert_eq!(machine.on_key(VK_RIGHT.0, true, false, wants, NONE), Action::Now(Target::Switch(Switch::Right)));
        assert_eq!(machine.on_key(VK_RETURN.0, true, false, wants, NONE), Action::Now(Target::Switch(Switch::Take)));
        assert_eq!(machine.on_key(VK_RETURN.0, false, false, wants, NONE), Action::Swallow);
        assert_eq!(machine.on_key(E, true, false, wants, NONE), Action::Pass);
    }

    #[test]
    fn the_language_keys_work_beside_explorer_with_the_volume_keys_panel() {
        const SPACE: u16 = VK_SPACE.0;
        let wants = PANELS.with(Wants::SOUND, true);
        let mut machine = Machine::default();
        machine.on_key(LWIN, true, false, wants, NONE);
        assert_eq!(machine.on_key(SPACE, true, false, wants, NONE), Action::Now(Target::Layout(Direction::Right)));
        assert_eq!(machine.on_key(SPACE, false, false, wants, NONE), Action::Swallow);
        let shift = Held { shift: true, ..NONE };
        assert_eq!(machine.on_key(SPACE, true, false, wants, shift), Action::Now(Target::Layout(Direction::Left)));
        machine.on_key(SPACE, false, false, wants, shift);
        assert_eq!(machine.on_key(LWIN, false, false, wants, NONE), Action::Pass, "no launcher after it");
        machine.on_key(LWIN, true, false, PANELS, NONE);
        assert_eq!(machine.on_key(SPACE, true, false, PANELS, NONE), Action::Pass, "Windows' own");
    }

    #[test]
    fn volume_keys_repeat_and_media_keys_stay_with_explorer() {
        let mut machine = Machine::default();
        let louder = Action::Now(Target::Sound(Sound::Louder));
        for _ in 0..3 {
            assert_eq!(machine.on_key(VK_VOLUME_UP.0, true, false, Wants::SOUND, ALT), louder);
        }
        assert_eq!(machine.on_key(VK_VOLUME_UP.0, false, false, Wants::SOUND, ALT), Action::Swallow);
        let ctrl = Held { ctrl: true, ..NONE };
        assert_eq!(
            machine.on_key(VK_VOLUME_MUTE.0, true, false, Wants::SOUND, ctrl),
            Action::Now(Target::ProgramSound(Sound::Mute))
        );
        assert_eq!(machine.on_key(VK_VOLUME_UP.0, true, false, FILES, NONE), Action::Pass);
        assert_eq!(machine.on_key(VK_MEDIA_PLAY_PAUSE.0, true, false, Wants::SOUND, NONE), Action::Pass);
        assert_eq!(
            machine.on_key(VK_MEDIA_PLAY_PAUSE.0, true, false, Wants::ALONE, NONE),
            Action::Now(Target::Media(MediaAction::Toggle))
        );
    }
}
