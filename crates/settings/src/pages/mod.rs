//! The pages: what each is called, what is on it, and what it reads.
mod about;
mod access;
pub mod apps;
pub mod bluetooth;
mod display;
mod home;
mod keyboard;
mod mouse;
pub mod network;
mod notifications;
mod power;
mod privacy;
mod routes;
pub mod security;
pub mod sound;
mod storage;
mod time;
pub mod updates;
pub mod vpn;
pub mod windows_apps;

use crate::{app::{App, Subpage}, find::Place, setting::Group, ui};
use glaze_app::{
    glaze_ui::icons::{Icon, IconPath},
    when,
};
use glaze_bars::{flyouts::controls, system};
use glaze_config::programs::Program;
pub use glaze_config::programs::Page;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::SYSTEMTIME;

/// Lucide's hard drive.
pub const DISK: Icon = Icon::Path(&IconPath {
    name: "disk",
    d: "M22 12H2M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11ZM6 16h.01M10 16h.01",
});

/// What the pages have read. `None` until the first answer.
#[derive(Default)]
pub struct State {
    pub controls: Option<controls::State>,
    pub about: Option<about::Facts>,
    pub apps: apps::Apps,
    pub windows: windows_apps::State,
    pub bluetooth: bluetooth::State,
    pub display: display::State,
    pub drives: Option<Vec<storage::Drive>>,
    pub layouts: keyboard::Layouts,
    pub network: network::State,
    /// What is typed as this PC's new name.
    pub new_name: Option<String>,
    pub senders: Option<Vec<notifications::Sender>>,
    pub security: Option<[security::Check; 5]>,
    pub sound: sound::State,
    pub time: time::State,
    pub updates: updates::State,
    pub users: Option<[Vec<privacy::User>; 3]>,
}

pub fn name(page: Page) -> &'static str {
    match page {
        Page::Home => "Home",
        Page::Display => "Display",
        Page::Sound => "Sound",
        Page::Network => "Network",
        Page::Bluetooth => "Bluetooth",
        Page::Power => "Power",
        Page::Storage => "Storage",
        Page::Apps => "Apps",
        Page::Notifications => "Notifications",
        Page::Mouse => "Mouse",
        Page::Keyboard => "Keyboard",
        Page::Time => "Time and language",
        Page::Access => "Accessibility",
        Page::Privacy => "Privacy",
        Page::Updates => "Updates",
        Page::About => "About",
    }
}

pub fn glyph(page: Page) -> Icon {
    match page {
        Page::Home => Icon::Home,
        Page::Display => Icon::Desktop,
        Page::Sound => Icon::Volume(3),
        Page::Network => Icon::Globe,
        Page::Bluetooth => Icon::Bluetooth,
        Page::Power => Icon::Power,
        Page::Storage => DISK,
        Page::Apps => Icon::Apps,
        Page::Notifications => Icon::Bell,
        Page::Mouse => Icon::Pointer,
        Page::Keyboard => Icon::Keyboard,
        Page::Time => Icon::Clock,
        Page::Access => Icon::Accessibility,
        Page::Privacy => Icon::Lock,
        Page::Updates => Icon::Refresh,
        Page::About => Icon::Info,
    }
}

/// Other words that lead to a page.
pub fn words(page: Page) -> &'static str {
    match page {
        Page::Home => "start overview",
        Page::Display => "screen monitor resolution refresh rate scale hdr brightness multiple displays",
        Page::Sound => "audio volume speakers headphones microphone mixer routes per app devices",
        Page::Network => "wifi wi-fi internet ethernet ip dns airplane hotspot proxy vpn",
        Page::Bluetooth => "pair devices headset controller",
        Page::Power => "battery sleep energy screen timeout",
        Page::Storage => "disk drive space cleanup",
        Page::Apps => "programs uninstall remove installed default startup",
        Page::Notifications => "toasts alerts do not disturb focus",
        Page::Mouse => "pointer cursor touchpad scroll wheel",
        Page::Keyboard => "typing layout language input",
        Page::Time => "date clock zone region format hijri",
        Page::Access => "ease of access disability magnifier narrator",
        Page::Privacy => "permissions tracking telemetry ads camera microphone",
        Page::Updates => "windows update restart patches drivers",
        Page::About => "pc name version build processor memory specifications system info rename",
    }
}

/// Rows that are not a [`Setting`](crate::setting::Setting), for the search.
pub const ROWS: &[Place] = &[
    Place { page: Page::Display, row: "Resolution", words: "size pixels 1080p 1440p 4k" },
    Place { page: Page::Display, row: "Refresh rate", words: "hz hertz 144 240" },
    Place { page: Page::Display, row: "Scale", words: "zoom size text bigger dpi" },
    Place { page: Page::Display, row: "Turned", words: "rotate orientation portrait landscape" },
    Place { page: Page::Display, row: "HDR", words: "high dynamic range color" },
    Place { page: Page::Display, row: "Brightness", words: "dim bright backlight" },
    Place { page: Page::Display, row: "With more than one display", words: "extend duplicate mirror second screen project" },
    Place { page: Page::Sound, row: "Output", words: "speakers headphones device" },
    Place { page: Page::Sound, row: "Input", words: "microphone device" },
    Place { page: Page::Network, row: "Wi-Fi", words: "wireless wlan" },
    Place { page: Page::Network, row: "Airplane mode", words: "flight radios off" },
    Place { page: Page::Network, row: "Mobile hotspot", words: "tethering share internet" },
    Place { page: Page::Network, row: "DNS servers", words: "cloudflare google 1.1.1.1 8.8.8.8 resolver" },
    Place { page: Page::Network, row: "VPN", words: "virtual private network connect disconnect" },
    Place { page: Page::Network, row: "Proxy", words: "server" },
    Place { page: Page::Bluetooth, row: "Bluetooth", words: "radio on off" },
    Place { page: Page::Bluetooth, row: "Add a device", words: "pair new connect headphones" },
    Place { page: Page::Power, row: "Power mode", words: "performance balanced efficiency" },
    Place { page: Page::Apps, row: "Programs that start with Windows", words: "startup boot autostart" },
    Place { page: Page::Apps, row: windows_apps::TITLE, words: "windows own apps background memory startup phone link copilot widgets edge preload search highlights web results tips game bar services svchost processes" },
    Place { page: Page::Apps, row: windows_apps::REPLACED, words: "remove reinstall calculator photos notepad snipping tool media player clock clipchamp weather news solitaire help" },
    Place { page: Page::Apps, row: "Default apps", words: "browser open with file types" },
    Place { page: Page::Keyboard, row: "Add a keyboard", words: "language layout arabic" },
    Place { page: Page::Time, row: "Time zone", words: "utc" },
    Place { page: Page::Time, row: "Set the clock now", words: "sync time ntp server" },
    Place { page: Page::Time, row: "Country or region", words: "location" },
    Place { page: Page::Privacy, row: security::TITLE, words: "antivirus firewall disk encryption bitlocker secure boot windows update defender" },
    Place { page: Page::Updates, row: "Check for updates", words: "windows update" },
    Place { page: Page::Updates, row: "Pause updates", words: "stop delay" },
    Place { page: Page::About, row: "This PC’s name", words: "rename computer hostname" },
    Place { page: Page::About, row: "Windows", words: "version build edition activation" },
];

/// The settings on a page that are only a control and its value.
pub fn groups(page: Page) -> &'static [Group] {
    match page {
        Page::Display => display::GROUPS,
        Page::Sound => sound::GROUPS,
        Page::Power => power::GROUPS,
        Page::Storage => storage::GROUPS,
        Page::Notifications => notifications::GROUPS,
        Page::Mouse => mouse::GROUPS,
        Page::Keyboard => keyboard::GROUPS,
        Page::Time => time::GROUPS,
        Page::Access => access::GROUPS,
        Page::Privacy => privacy::GROUPS,
        Page::Updates => updates::GROUPS,
        Page::Home | Page::Network | Page::Bluetooth | Page::Apps | Page::About => &[],
    }
}

/// Reads what is on the page besides its [`groups`].
pub fn load(app: &mut App) {
    match app.page {
        Page::Home => home::load(app),
        Page::Display => display::load(app),
        Page::Sound => sound::load(app),
        Page::Network => network::load(app),
        Page::Bluetooth => bluetooth::load(app),
        Page::Power => power::load(app),
        Page::Storage => storage::load(app),
        Page::Apps if app.subpage == Some(Subpage::WindowsApps) => windows_apps::load(app),
        Page::Apps => apps::load(app),
        Page::Notifications => notifications::load(app),
        Page::Keyboard => keyboard::load(app),
        Page::Time => time::load(app),
        Page::Privacy if app.subpage == Some(Subpage::Security) => security::load(app),
        Page::Privacy => privacy::load(app),
        Page::Updates => updates::load(app),
        Page::About => about::load(app),
        Page::Mouse | Page::Access => {}
    }
}

pub fn view(app: &App) -> Vec<ui::V> {
    match app.page {
        Page::Home => home::view(app),
        Page::Display => display::view(app),
        Page::Sound => sound::view(app),
        Page::Network => network::view(app),
        Page::Bluetooth => bluetooth::view(app),
        Page::Power => power::view(app),
        Page::Storage => storage::view(app),
        Page::Apps if app.subpage == Some(Subpage::WindowsApps) => windows_apps::view(app),
        Page::Apps => apps::view(app),
        Page::Notifications => notifications::view(app),
        Page::Mouse => mouse::view(app),
        Page::Keyboard => keyboard::view(app),
        Page::Time => time::view(app),
        Page::Access => access::view(app),
        Page::Privacy if app.subpage == Some(Subpage::Security) => security::view(app),
        Page::Privacy => privacy::view(app),
        Page::Updates => updates::view(app),
        Page::About => about::view(app),
    }
}

/// What a page asks over itself while it waits for an answer.
pub fn dialogs(app: &App) -> impl Iterator<Item = ui::Dialog> {
    [display::dialog(app), bluetooth::dialog(app)].into_iter().flatten()
}

/// Ends what a page only does while it shows.
pub fn left(app: &mut App) {
    bluetooth::stop(app);
}

/// How the desktop looks is Studio's.
pub fn studio() {
    system::open_app(Program::Studio, &[]);
}

/// The place of the choice closest to a value Windows has, which may be none of ours.
pub fn nearest(choices: &[u32], value: u32) -> usize {
    choices.iter().enumerate().min_by_key(|(_, choice)| choice.abs_diff(value)).map_or(0, |(at, _)| at)
}

/// A moment on this PC's clock, from the way Windows counts time (FILETIME).
pub fn local(ticks: u64) -> SYSTEMTIME {
    const TO_1970: u64 = 116_444_736_000_000_000;
    when::local(UNIX_EPOCH + Duration::from_nanos(ticks.saturating_sub(TO_1970) * 100))
}

/// "today at 14:02", "23 December 2026", from a FILETIME.
pub fn moment(ticks: u64) -> String {
    let (at, now) = (local(ticks), when::local(SystemTime::now()));
    if (at.wYear, at.wMonth, at.wDay) == (now.wYear, now.wMonth, now.wDay) {
        format!("today at {}", when::time(&at))
    } else {
        when::date(&at)
    }
}

/// The text in a fixed buffer of Windows'.
pub fn wide(text: &[u16]) -> String {
    String::from_utf16_lossy(&text[..text.iter().position(|&c| c == 0).unwrap_or(text.len())])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_shows_as_the_closest_choice() {
        assert_eq!(nearest(&[1, 5, 10], 6), 1);
        assert_eq!(nearest(&[1, 2, u32::MAX], u32::MAX), 2);
    }
}
