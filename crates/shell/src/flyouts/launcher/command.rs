//! What the launcher does by itself: power, sound, screen and window commands, and the lists
//! that open inside it.

use glaze_bars::actions::PowerAction;
use glaze_bars::arrange::{Place, next_display};
use glaze_bars::{layouts, system};
use glaze_ui::icons::Icon;
use windows::Win32::Foundation::HWND;

use super::Scope;
use super::item::{companion, launch};
use glaze_bars::flyouts::toggles::{Toggle, dnd, night_light};
use crate::flyouts::{Cx, Kind, Reply, folder};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Show(Scope),
    /// Another panel instead of the launcher.
    Open(Kind),
    /// The newest files of the Downloads folder.
    Downloads,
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
    /// Puts what Glaze moved last back where it was.
    PutBack,
    /// Keeps which windows are where under a name.
    SaveLayout,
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
    (Downloads, "downloads", "Newest downloads", "downloaded files browser latest recent folder", Icon::Download),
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
    (Capture("--dictate"), "dictate", "Dictate", "dictation speech voice typing speak microphone write transcribe", Icon::Mic),
    (Capture("--live"), "live-window", "Keep a window on top, live", "picture in picture pip piece crop part small always floating", Icon::Eye),
    (Capture("--board"), "transparency-board", "Transparency Board", "whiteboard draw annotate diagram overlay screen board", Icon::Edit),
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
    (SaveLayout, "save-layout", "Save the window layout", "workspace arrangement remember windows places setup", Icon::Add),
    (PutBack, "put-back", "Put windows back", "undo last move window layout place restore", Icon::Undo),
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

    /// The panel that is all of it.
    pub fn panel(self) -> Option<Kind> {
        match self {
            Open(kind) => Some(kind),
            Downloads => folder::downloads().map(|path| folder::kind(&path)),
            _ => None,
        }
    }

    pub fn verb(self) -> &'static str {
        match self {
            Show(_) | Open(_) | Downloads => "Show",
            Place(_) | NextDisplay => "Move window",
            PutBack => "Move back",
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
            Open(_) | Downloads => return self.panel().map_or(Done::Close, Done::Open),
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
            Place(place) => moving(window, move |window| place.put(window)),
            Minimize => system::minimize(system::hwnd(window)),
            NextDisplay => moving(window, next_display),
            PutBack if !layouts::any_moved() => return Done::Say("Glaze has moved no windows yet".into()),
            PutBack => windows_work(|| layouts::put_back(true).map(drop)),
            SaveLayout | NewSnippet | NewLink | ShowHidden | Forget => return Done::Mine,
        }
        Done::Close
    }
}

/// Light or dark for Glaze and the apps, noted as `who`'s doing.
pub fn set_dark(dark: bool, who: &str) {
    let tone = if dark { "dark" } else { "light" };
    launch("ctl", &["settings_change", &format!("appearance={tone}"), &format!("windows_apps={tone}"), "--as", who]);
}

/// Moves `window` with `how`, and keeps where it was for [`Command::PutBack`].
fn moving(window: isize, how: impl FnOnce(HWND) + Send + 'static) {
    windows_work(move || {
        layouts::remember(window);
        how(system::hwnd(window));
        Ok(())
    });
}

/// Work on other programs' windows, which can take a moment: not on the thread that draws.
pub fn windows_work(work: impl FnOnce() -> anyhow::Result<()> + Send + 'static) {
    let started = std::thread::Builder::new().name("window-places".into()).spawn(move || {
        if let Err(e) = work() {
            log::info!("window places: {e:#}");
        }
    });
    if let Err(e) = started {
        log::warn!("window places: {e}");
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
