//! What the launcher does by itself: power, sound, screen and window commands, and the lists
//! that open inside it.

use glaze_bars::actions::PowerAction;
use glaze_bars::system;
use glaze_ui::icons::Icon;
use windows::Win32::Foundation::{HWND, RECT};

use super::Scope;
use super::item::{companion, launch};
use glaze_bars::flyouts::toggles::{Toggle, dnd, night_light};
use crate::flyouts::{Cx, Kind, Reply};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Show(Scope),
    /// Another panel instead of the launcher.
    Open(Kind),
    Power(PowerAction),
    Mute,
    Volume(u8),
    Brightness(u8),
    DoNotDisturb,
    NightLight,
    /// Light or dark for Glaze and the apps.
    Dark(bool),
    /// Stops the PC from sleeping until it is turned off again.
    StayAwake,
    /// Glaze Capture, with this option.
    Capture(&'static str),
    EmptyBin,
    OpenBin,
    ShowDesktop,
    EditWidgets,
    Place(Place),
    Minimize,
    NextDisplay,
    NewSnippet,
    NewLink,
    ShowHidden,
    Forget,
}

/// What a command came to.
pub enum Done {
    Close,
    /// Stays open and says this.
    Say(String),
    Show(Scope),
    Open(Kind),
    /// Ask first: the question and what goes wrong otherwise.
    Confirm(&'static str, &'static str),
    /// The launcher itself has to do it.
    Mine,
}

use Command::*;

#[rustfmt::skip]
pub const TABLE: &[(Command, &str, &str, &str, Icon)] = &[
    (Open(Kind::Home), "today", "Today", "home agenda plans calendar events to do reminders", Icon::Home),
    (Open(Kind::Limits), "ai-limits", "AI limits", "claude codex cursor grok usage quota tokens left subscription", Icon::Sparkles),
    (Open(Kind::Shelf), "shelf", "Shelf", "dropped files drag hold keep tray put aside", crate::bars::modules::SHELF),
    (Show(Scope::Clipboard), "clipboard", "Clipboard history", "paste copied clips", Icon::Clipboard),
    (Show(Scope::Emoji), "emoji", "Emoji and symbols", "smiley emoticon face", Icon::Heart),
    (Show(Scope::Windows), "windows", "Switch between windows", "open running alt tab", Icon::Window),
    (Show(Scope::Files), "files", "Search files", "find documents folders", Icon::File),
    (Show(Scope::Apps), "apps", "All apps", "programs installed list", Icon::Apps),
    (Show(Scope::Themes), "themes", "Change the theme", "look colors scheme dark light", Icon::Palette),
    (Show(Scope::Commands), "commands", "All commands", "actions help list", Icon::Terminal),
    (Power(PowerAction::Lock), "lock", "Lock", "lock screen", Icon::Lock),
    (Power(PowerAction::Sleep), "sleep", "Sleep", "suspend standby", Icon::Moon),
    (Power(PowerAction::Signout), "sign-out", "Sign out", "log off logout", Icon::SignOut),
    (Power(PowerAction::Restart), "restart", "Restart", "reboot", Icon::Restart),
    (Power(PowerAction::Shutdown), "shut-down", "Shut down", "power off turn off shutdown", Icon::Power),
    (StayAwake, "stay-awake", "Keep the PC awake", "caffeine no sleep display on", Icon::Sun),
    (Mute, "mute", "Mute or unmute", "sound volume silence", Icon::Mute),
    (DoNotDisturb, "do-not-disturb", "Do not disturb on or off", "dnd focus quiet notifications silence", Icon::BellOff),
    (NightLight, "night-light", "Night light on or off", "blue light warm evening", Icon::NightLight),
    (Dark(true), "dark", "Dark mode", "appearance theme black night", Icon::Moon),
    (Dark(false), "light", "Light mode", "appearance theme white day", Icon::Sun),
    (Capture(""), "screenshot", "Take a screenshot", "capture snip screen region print", Icon::Camera),
    (Capture("--record"), "record", "Record the screen", "video capture gif", Icon::Video),
    (Capture("--text"), "copy-text", "Copy text from the screen", "ocr read recognize capture", Icon::Quote),
    (Capture("--color"), "pick-color", "Pick a color from the screen", "eyedropper hex rgb colour", Icon::Droplet),
    (Capture("--history"), "captures", "Recent captures", "screenshots history pictures", Icon::Images),
    (OpenBin, "open-bin", "Open the Recycle Bin", "trash deleted", Icon::Delete),
    (EmptyBin, "empty-bin", "Empty the Recycle Bin", "trash delete clean", Icon::Delete),
    (ShowDesktop, "desktop", "Show the desktop", "minimize all windows hide", Icon::Desktop),
    (EditWidgets, "edit-widgets", "Edit widgets", "move add desktop", Icon::Edit),
    (Place(Place::LeftHalf), "left-half", "Left half", "window snap tile move", Icon::Window),
    (Place(Place::RightHalf), "right-half", "Right half", "window snap tile move", Icon::Window),
    (Place(Place::TopHalf), "top-half", "Top half", "window snap tile move", Icon::Window),
    (Place(Place::BottomHalf), "bottom-half", "Bottom half", "window snap tile move", Icon::Window),
    (Place(Place::TopLeft), "top-left", "Top left quarter", "window snap tile move corner", Icon::Window),
    (Place(Place::TopRight), "top-right", "Top right quarter", "window snap tile move corner", Icon::Window),
    (Place(Place::BottomLeft), "bottom-left", "Bottom left quarter", "window snap tile move corner", Icon::Window),
    (Place(Place::BottomRight), "bottom-right", "Bottom right quarter", "window snap tile move corner", Icon::Window),
    (Place(Place::FirstThird), "first-third", "First third", "window snap tile move left", Icon::Window),
    (Place(Place::CenterThird), "center-third", "Center third", "window snap tile move middle", Icon::Window),
    (Place(Place::LastThird), "last-third", "Last third", "window snap tile move right", Icon::Window),
    (Place(Place::FirstTwoThirds), "first-two-thirds", "First two thirds", "window snap tile move left", Icon::Window),
    (Place(Place::LastTwoThirds), "last-two-thirds", "Last two thirds", "window snap tile move right", Icon::Window),
    (Place(Place::Full), "maximize", "Maximize", "window full screen fill", Icon::Window),
    (Place(Place::AlmostFull), "almost-maximize", "Almost maximize", "window large margin", Icon::Window),
    (Place(Place::Center), "center", "Center the window", "window middle", Icon::Window),
    (Minimize, "minimize", "Minimize the window", "window hide", Icon::Window),
    (NextDisplay, "next-display", "Move to the next display", "window monitor screen other", Icon::Desktop),
    (NewSnippet, "new-snippet", "New snippet from the clipboard", "text save create add", Icon::Add),
    (NewLink, "new-link", "New quick link", "web address search create add shortcut", Icon::Add),
    (ShowHidden, "show-hidden", "Bring back hidden results", "launcher search unhide", Icon::Eye),
    (Forget, "forget", "Forget what the launcher learned", "reset ranking history suggestions", Icon::Undo),
];

impl Command {
    /// Whether this PC has what it needs.
    pub fn available(self) -> bool {
        match self {
            Capture(_) => companion("capture").is_some(),
            Dark(_) | Show(Scope::Themes) => companion("ctl").is_some() && companion("studio").is_some(),
            _ => true,
        }
    }

    pub fn place(self) -> Option<Place> {
        match self {
            Place(place) => Some(place),
            _ => None,
        }
    }

    pub fn verb(self) -> &'static str {
        match self {
            Show(_) | Open(_) => "Show",
            Place(_) | NextDisplay => "Move window",
            _ => "Run",
        }
    }

    /// Whether it makes sense for `window`, the one in front before the launcher.
    pub fn applies(self, window: isize) -> bool {
        window != 0 || !matches!(self, Place(_) | Minimize | NextDisplay)
    }

    /// Carries it out for a click on the bar, unless it has something to show or to ask: then it
    /// does nothing yet and says `false`.
    pub fn runs_alone(self, window: isize, cx: &mut Cx) -> bool {
        !self.applies(window) || matches!(self.run(window, false, cx), Done::Close | Done::Say(_))
    }

    /// Carries it out. `window` was in front before the launcher; `sure` is the answer to
    /// [`Done::Confirm`].
    pub fn run(self, window: isize, sure: bool, cx: &mut Cx) -> Done {
        match self {
            Show(scope) => return Done::Show(scope),
            Open(kind) => return Done::Open(kind),
            Power(action) => {
                if !sure && crate::flyouts::power::Power::confirms(action) {
                    return Done::Confirm(
                        match action {
                            PowerAction::Signout => "Sign out now?",
                            PowerAction::Restart => "Restart now?",
                            _ => "Shut down now?",
                        },
                        "Apps that are open may lose unsaved work.",
                    );
                }
                system::power(action);
            }
            Mute => {
                if let Some(audio) = cx.lanes.audio() {
                    let muted = audio.read().is_some_and(|v| v.muted);
                    audio.change(None, Some(!muted), None);
                    return Done::Say(if muted { "Sound is on" } else { "Sound is muted" }.into());
                }
            }
            Volume(level) => {
                if let Some(audio) = cx.lanes.audio() {
                    audio.set_level(f32::from(level) / 100.0, true);
                }
            }
            Brightness(level) => cx.lanes.quick(move |lane| said(lane.set_brightness(level.into()))),
            DoNotDisturb => cx.lanes.quick(|_| said(Toggle::Dnd.set(!dnd::read().unwrap_or(false)))),
            NightLight => cx.lanes.quick(|_| said(Toggle::NightLight.set(!night_light::read().unwrap_or(false)))),
            Dark(dark) => set_dark(dark, "The launcher"),
            StayAwake => {
                return Done::Say(if crate::awake::toggle() { "The PC stays awake until you run this again" } else { "The PC may sleep again" }.into());
            }
            Capture(option) => {
                launch("capture", if option.is_empty() { &[] } else { std::slice::from_ref(&option) });
            }
            EmptyBin => glaze_bars::trash::empty(),
            OpenBin => system::open("shell:RecycleBinFolder".into()),
            ShowDesktop => system::show_desktop(),
            EditWidgets => crate::apps::toggle_widget_edit_mode(),
            Place(place) => place.put(system::hwnd(window)),
            Minimize => system::minimize(system::hwnd(window)),
            NextDisplay => next_display(system::hwnd(window)),
            NewSnippet | NewLink | ShowHidden | Forget => return Done::Mine,
        }
        Done::Close
    }
}

/// Light or dark for Glaze and the apps, noted as `who`'s doing.
pub fn set_dark(dark: bool, who: &str) {
    let tone = if dark { "dark" } else { "light" };
    launch("ctl", &["settings_change", &format!("appearance={tone}"), &format!("windows_apps={tone}"), "--as", who]);
}

fn said(result: Result<(), String>) -> Reply {
    result.map_or_else(Reply::Failed, |()| Reply::Done)
}

/// "volume 40", "brightness 60%".
pub fn with_number(query: &str) -> Option<(Command, String)> {
    let (word, number) = query.trim().split_once(char::is_whitespace)?;
    let level: u8 = number.trim().trim_end_matches('%').parse().ok().filter(|n| *n <= 100)?;
    match word.to_lowercase().as_str() {
        "volume" | "vol" | "sound" => Some((Volume(level), format!("Set the volume to {level}%"))),
        "brightness" | "bright" | "screen" => Some((Brightness(level), format!("Set the brightness to {level}%"))),
        _ => None,
    }
}

// ---- Windows on the screen ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    FirstThird,
    CenterThird,
    LastThird,
    FirstTwoThirds,
    LastTwoThirds,
    Full,
    AlmostFull,
    Center,
}

impl Place {
    /// Left, top, width and height, in fractions of the screen.
    pub fn area(self) -> [f32; 4] {
        const THIRD: f32 = 1.0 / 3.0;
        match self {
            Self::LeftHalf => [0.0, 0.0, 0.5, 1.0],
            Self::RightHalf => [0.5, 0.0, 0.5, 1.0],
            Self::TopHalf => [0.0, 0.0, 1.0, 0.5],
            Self::BottomHalf => [0.0, 0.5, 1.0, 0.5],
            Self::TopLeft => [0.0, 0.0, 0.5, 0.5],
            Self::TopRight => [0.5, 0.0, 0.5, 0.5],
            Self::BottomLeft => [0.0, 0.5, 0.5, 0.5],
            Self::BottomRight => [0.5, 0.5, 0.5, 0.5],
            Self::FirstThird => [0.0, 0.0, THIRD, 1.0],
            Self::CenterThird => [THIRD, 0.0, THIRD, 1.0],
            Self::LastThird => [2.0 * THIRD, 0.0, THIRD, 1.0],
            Self::FirstTwoThirds => [0.0, 0.0, 2.0 * THIRD, 1.0],
            Self::LastTwoThirds => [THIRD, 0.0, 2.0 * THIRD, 1.0],
            Self::Full => [0.0, 0.0, 1.0, 1.0],
            Self::AlmostFull => [0.05, 0.05, 0.9, 0.9],
            Self::Center => [0.2, 0.15, 0.6, 0.7],
        }
    }

    /// Where a window that is `size` large goes in `work`. Only its place changes for Center.
    fn target(self, work: RECT, size: (i32, i32)) -> RECT {
        let (w, h) = (work.right - work.left, work.bottom - work.top);
        if self == Self::Center {
            let size = (size.0.min(w), size.1.min(h));
            let (left, top) = (work.left + (w - size.0) / 2, work.top + (h - size.1) / 2);
            return RECT { left, top, right: left + size.0, bottom: top + size.1 };
        }
        let [x, y, width, height] = self.area();
        let at = |start: i32, span: i32, part: f32| start + (span as f32 * part).round() as i32;
        RECT {
            left: at(work.left, w, x),
            top: at(work.top, h, y),
            right: at(work.left, w, x + width),
            bottom: at(work.top, h, y + height),
        }
    }

    fn put(self, window: HWND) {
        use windows::Win32::UI::WindowsAndMessaging::{SW_MAXIMIZE, ShowWindowAsync};
        if self == Self::Full {
            // SAFETY: asks another window's thread; a stale handle just fails.
            let _ = unsafe { ShowWindowAsync(window, SW_MAXIMIZE) };
            return;
        }
        if let Some((_, work)) = display_of(window) {
            place(window, |size| self.target(work, size));
        }
    }
}

/// The whole and the work area of the display `window` is on.
fn display_of(window: HWND) -> Option<(RECT, RECT)> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
    let monitor = HMONITOR(glaze_bars::apps::window_monitor(window) as *mut _);
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: `info` has its size set and outlives the call.
    unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool().then_some((info.rcMonitor, info.rcWork))
}

/// Puts what is seen of `window` at `target`, which is told its size. Windows adds an invisible
/// border for resizing, which must stay outside.
fn place(window: HWND, target: impl FnOnce((i32, i32)) -> RECT) {
    use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, IsIconic, IsZoomed, SW_RESTORE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindowAsync,
    };
    // SAFETY: queries and moves of another window by its handle; a stale one just fails. The
    // move is asynchronous, so an app that hangs cannot hold up the shell.
    unsafe {
        if IsZoomed(window).as_bool() || IsIconic(window).as_bool() {
            let _ = ShowWindowAsync(window, SW_RESTORE);
        }
        let (mut outer, mut seen) = (RECT::default(), RECT::default());
        if GetWindowRect(window, &mut outer).is_err() {
            return;
        }
        let size = size_of::<RECT>() as u32;
        if DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut seen).cast(), size).is_err() {
            seen = outer;
        }
        let to = target((seen.right - seen.left, seen.bottom - seen.top));
        let (left, top) = (to.left - (seen.left - outer.left), to.top - (seen.top - outer.top));
        let (right, bottom) = (to.right + (outer.right - seen.right), to.bottom + (outer.bottom - seen.bottom));
        let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        if let Err(e) = SetWindowPos(window, None, left, top, right - left, bottom - top, flags) {
            log::info!("the window could not be moved: {e}");
        }
    }
}

/// Moves `window` to the display after its own, to the same part of it.
fn next_display(window: HWND) {
    let monitors = glaze_desktop::monitor_infos();
    let Some((here, work)) = display_of(window) else { return };
    let Some(at) = monitors.iter().position(|m| m.rect.x == here.left && m.rect.y == here.top) else { return };
    let next = &monitors[(at + 1) % monitors.len()];
    if monitors.len() < 2 {
        return;
    }
    let to = RECT {
        left: next.work.x,
        top: next.work.y,
        right: next.work.x + next.work.width,
        bottom: next.work.y + next.work.height,
    };
    let mut from = RECT::default();
    // SAFETY: a read-only query into a local.
    if unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(window, &mut from) }.is_err() {
        return;
    }
    place(window, |size| moved(from, work, to, size));
}

/// Where a window `size` large at `from` in `work` goes in `to`: the same way in, whole on it.
fn moved(from: RECT, work: RECT, to: RECT, size: (i32, i32)) -> RECT {
    let along = |start: i32, near: i32, far: i32, new: i32, end: i32, size: i32| {
        let share = f64::from(start - near) / f64::from((far - near).max(1));
        (new + (f64::from(end - new) * share).round() as i32).clamp(new, (end - size).max(new))
    };
    let size = (size.0.min(to.right - to.left), size.1.min(to.bottom - to.top));
    let left = along(from.left, work.left, work.right, to.left, to.right, size.0);
    let top = along(from.top, work.top, work.bottom, to.top, to.bottom, size.1);
    RECT { left, top, right: left + size.0, bottom: top + size.1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: RECT = RECT { left: 0, top: 40, right: 1920, bottom: 1080 };

    #[test]
    fn the_parts_of_a_screen_cover_it_without_gaps() {
        let at = |place: Place| place.target(WORK, (800, 600));
        assert_eq!(at(Place::LeftHalf).right, at(Place::RightHalf).left);
        assert_eq!(at(Place::FirstThird).right, at(Place::CenterThird).left);
        assert_eq!(at(Place::CenterThird).right, at(Place::LastThird).left);
        assert_eq!(at(Place::LastThird).right, WORK.right);
        assert_eq!(at(Place::TopLeft).bottom, at(Place::BottomLeft).top);
        assert_eq!(at(Place::Center), RECT { left: 560, top: 260, right: 1360, bottom: 860 });
    }

    #[test]
    fn a_window_stays_whole_on_the_next_display() {
        let to = RECT { left: 1920, top: 0, right: 3200, bottom: 720 };
        let at = moved(RECT { left: 1200, top: 500, right: 2000, bottom: 1100 }, WORK, to, (800, 600));
        assert_eq!(at, RECT { left: 2400, top: 120, right: 3200, bottom: 720 });
    }

    #[test]
    fn every_command_has_its_own_id_and_name() {
        let unique = |of: fn(&(Command, &'static str, &'static str, &'static str, Icon)) -> &'static str| {
            let mut all: Vec<_> = TABLE.iter().map(of).collect();
            all.sort_unstable();
            all.windows(2).all(|w| w[0] != w[1])
        };
        assert!(unique(|e| e.1) && unique(|e| e.2));
        assert_eq!(with_number("volume 40%").unwrap().0, Volume(40));
        assert!(with_number("volume 140").is_none() && with_number("volume").is_none());
    }
}
