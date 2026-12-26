//! Keyboard layouts (docs/bars.md, "Flyouts" → "Language"): the installed ones
//! (`GetKeyboardLayoutList`), named from their locale and the registry's layout names, the one the
//! app in front uses, and switching it (`WM_INPUTLANGCHANGEREQUEST` posted to that window, the
//! documented request; the window's own default handling activates the layout).
//!
//! The `language` module follows the layout without polling: on foreground changes, and on the
//! shell's `HSHELL_LANGUAGE` notification (a shell hook window, `RegisterShellHookWindow`).

use std::cell::RefCell;
use std::collections::HashMap;

use serde::Serialize;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Globalization::{
    GetLocaleInfoEx, LCIDToLocaleName, LOCALE_SISO639LANGNAME, LOCALE_SISO639LANGNAME2,
    LOCALE_SISO3166CTRYNAME, LOCALE_SLOCALIZEDDISPLAYNAME, LOCALE_SNATIVELANGUAGENAME,
    LOCALE_SSCRIPTS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW,
    RegOpenKeyExW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, GetKeyboardLayoutList, HKL, ToUnicodeEx};
use windows::Win32::UI::Shell::SHLoadIndirectString;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DeregisterShellHookWindow, DestroyWindow,
    GetWindowThreadProcessId, HSHELL_LANGUAGE, PostMessageW, RegisterClassExW,
    RegisterShellHookWindow, RegisterWindowMessageW, WM_INPUTLANGCHANGEREQUEST, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::actions::{Direction, Topic};
use crate::flyouts::{Done, Watched};
use crate::wake::{Msg, Waker};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Layout {
    /// The `HKL`, as hex: what `setLayout` takes.
    pub id: String,
    /// "English (United States)".
    pub language: String,
    /// "US", "United Kingdom", "Microsoft IME".
    pub layout: String,
    /// "ENG".
    pub short: String,
    /// "US".
    pub region: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Languages {
    /// The id of the layout the app in front uses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    pub layouts: Vec<Layout>,
}

/// What the key `vk` types in the app `window`, and on a US keyboard where that is another
/// character: someone may look for "chrome" with an Arabic layout on.
pub fn characters(vk: u16, window: Option<isize>) -> [Option<char>; 2] {
    // SAFETY: read-only queries; a stale window has no thread, which asks for this one's layout.
    let own = unsafe {
        let window = window.map(|w| HWND(w as *mut _));
        let layout = GetKeyboardLayout(window.map_or(0, |w| GetWindowThreadProcessId(w, None)));
        let mut typed = [0_u16; 4];
        // 4: leave alone what a dead key before it does to the next one typed.
        let length = ToUnicodeEx(vk.into(), 0, &[0; 256], &mut typed, 4, Some(layout));
        let typed = &typed[..usize::try_from(length).unwrap_or(0).min(4)];
        char::decode_utf16(typed.iter().copied()).next().and_then(Result::ok).filter(|c| !c.is_control())
    };
    let latin = u8::try_from(vk).ok().filter(u8::is_ascii_alphanumeric).map(|c| char::from(c.to_ascii_lowercase()));
    [own.or(latin), latin.or(own)]
}

/// A layout's id for the page: the `HKL` in hex.
pub fn id_of(hkl: usize) -> String {
    format!("{:08x}", hkl as u32)
}

/// The registry's keyboard layout id (KLID) for an `HKL`. The high word picks it: none or the
/// language itself (`04090409`: `00000409`), a substitute layout (`08090409`: UK on English,
/// `00000809`), an IME (`E0010411`: the whole value), or `Fxxx`, an index the registry maps
/// through `Layout Id` (`by_layout_id`).
pub fn klid(hkl: u32, by_layout_id: impl Fn(u16) -> Option<String>) -> String {
    let language = hkl & 0xFFFF;
    let device = hkl >> 16;
    match device & 0xF000 {
        0xF000 => {
            by_layout_id((device & 0x0FFF) as u16).unwrap_or_else(|| format!("{language:08X}"))
        }
        0xE000 => format!("{hkl:08X}"),
        _ if device == 0 => format!("{language:08X}"),
        _ => format!("{device:08X}"),
    }
}

/// What the registry says about each layout: KLID → (display name, `Layout Id`).
struct Registry {
    names: HashMap<String, String>,
    ids: HashMap<u16, String>,
}

const LAYOUTS: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\Keyboard Layouts");

impl Registry {
    fn read() -> Self {
        let mut names = HashMap::new();
        let mut ids = HashMap::new();
        // SAFETY: registry reads into buffers that outlive each call; the key is closed below.
        unsafe {
            let mut key = HKEY::default();
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, LAYOUTS, None, KEY_READ, &mut key).is_ok() {
                for index in 0.. {
                    let mut name = [0u16; 16];
                    let mut len = name.len() as u32;
                    if RegEnumKeyExW(
                        key,
                        index,
                        Some(PWSTR(name.as_mut_ptr())),
                        &mut len,
                        None,
                        None,
                        None,
                        None,
                    )
                    .is_err()
                    {
                        break;
                    }
                    let klid = String::from_utf16_lossy(&name[..len as usize]).to_uppercase();
                    let sub = HSTRING::from(klid.as_str());
                    let display = string_value(key, &sub, w!("Layout Display Name"))
                        .and_then(|d| indirect(&d))
                        .or_else(|| string_value(key, &sub, w!("Layout Text")));
                    if let Some(display) = display {
                        names.insert(klid.clone(), display);
                    }
                    if let Some(id) = string_value(key, &sub, w!("Layout Id"))
                        .and_then(|id| u16::from_str_radix(id.trim(), 16).ok())
                    {
                        ids.insert(id, klid);
                    }
                }
                let _ = RegCloseKey(key);
            }
        }
        Self { names, ids }
    }
}

fn string_value(key: HKEY, sub: &HSTRING, name: PCWSTR) -> Option<String> {
    let mut buffer = [0u16; 512];
    let mut bytes = size_of_val(&buffer) as u32;
    // SAFETY: the buffer and its size outlive the call.
    unsafe {
        RegGetValueW(
            key,
            sub,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
        .ok()
        .ok()?;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

fn indirect(text: &str) -> Option<String> {
    if !text.starts_with('@') {
        return Some(text.to_owned());
    }
    let mut buffer = [0u16; 512];
    // SAFETY: valid strings; the buffer outlives the call.
    unsafe { SHLoadIndirectString(&HSTRING::from(text), &mut buffer, None).ok()? };
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(0);
    (len > 0).then(|| String::from_utf16_lossy(&buffer[..len]))
}

fn locale_info(locale: &str, kind: u32) -> Option<String> {
    let name = HSTRING::from(locale);
    let mut buffer = [0u16; 128];
    // SAFETY: valid strings; the buffer outlives the call.
    let len = unsafe { GetLocaleInfoEx(&name, kind, Some(&mut buffer)) };
    (len > 1).then(|| String::from_utf16_lossy(&buffer[..len as usize - 1]))
}

fn locale_name(language: u32) -> Option<String> {
    let mut buffer = [0u16; 85];
    // SAFETY: the buffer outlives the call.
    let len = unsafe { LCIDToLocaleName(language, Some(&mut buffer), 0) };
    (len > 1).then(|| String::from_utf16_lossy(&buffer[..len as usize - 1]))
}

/// The installed layouts, named.
pub fn layouts() -> Vec<Layout> {
    // SAFETY: two-call pattern; the buffer is as large as the first call reported.
    let hkls: Vec<HKL> = unsafe {
        let count = GetKeyboardLayoutList(None);
        let mut list = vec![HKL::default(); count.max(0) as usize];
        let got = GetKeyboardLayoutList(Some(&mut list));
        list.truncate(got.max(0) as usize);
        list
    };
    let registry = Registry::read();
    hkls.into_iter()
        .map(|hkl| {
            let raw = hkl.0 as usize as u32;
            let locale = locale_name(raw & 0xFFFF).unwrap_or_default();
            let klid = klid(raw, |id| registry.ids.get(&id).cloned());
            Layout {
                id: id_of(hkl.0 as usize),
                language: locale_info(&locale, LOCALE_SLOCALIZEDDISPLAYNAME)
                    .unwrap_or_else(|| locale.clone()),
                layout: registry.names.get(&klid).cloned().unwrap_or_default(),
                short: locale_info(&locale, LOCALE_SISO639LANGNAME2)
                    .unwrap_or_default()
                    .to_uppercase(),
                region: locale_info(&locale, LOCALE_SISO3166CTRYNAME).unwrap_or_default(),
            }
        })
        .collect()
}

/// A layout as one key of a row: what is on it and the name below.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// The layout's.
    pub id: String,
    /// A letter of its script; "EN" beside another language with the same letters.
    pub sign: String,
    /// The language in its own words; the layout's name where two are for one language.
    pub name: String,
}

pub fn keys(layouts: &[Layout]) -> Vec<Key> {
    let told: Vec<_> = layouts
        .iter()
        .map(|layout| {
            let language = u32::from_str_radix(&layout.id, 16).unwrap_or_default() & 0xFFFF;
            let of = |kind| locale_info(&locale_name(language)?, kind);
            let code = of(LOCALE_SISO639LANGNAME).unwrap_or_else(|| layout.short.clone()).to_uppercase();
            let name = of(LOCALE_SNATIVELANGUAGENAME).unwrap_or_else(|| layout.language.clone());
            let mut letters = name.chars();
            // "français" is written small, which looks like a mistake beside "English".
            let name = letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect());
            (letter(&of(LOCALE_SSCRIPTS).unwrap_or_default()), code, name)
        })
        .collect();
    layouts
        .iter()
        .zip(&told)
        .map(|(layout, (letter, code, name))| {
            let alone = told.iter().all(|other| other.0 != *letter || other.1 == *code);
            let once = told.iter().filter(|other| other.2 == *name).count() == 1;
            Key {
                id: layout.id.clone(),
                sign: if alone { (*letter).to_owned() } else { code.clone() },
                name: if once || layout.layout.is_empty() { name.clone() } else { layout.layout.clone() },
            }
        })
        .collect()
}

/// A letter that stands for a language's scripts, as Windows lists them ("Hani;Hira;Jpan;Kana;").
fn letter(scripts: &str) -> &'static str {
    const LETTERS: [(&str, &str); 24] = [
        ("Jpan", "あ"),
        ("Kore", "한"),
        ("Hani", "中"),
        ("Arab", "ع"),
        ("Hebr", "א"),
        ("Cyrl", "Я"),
        ("Grek", "Ω"),
        ("Thai", "ก"),
        ("Deva", "अ"),
        ("Beng", "অ"),
        ("Guru", "ਅ"),
        ("Gujr", "અ"),
        ("Orya", "ଅ"),
        ("Taml", "அ"),
        ("Telu", "అ"),
        ("Knda", "ಅ"),
        ("Mlym", "അ"),
        ("Sinh", "අ"),
        ("Geor", "ა"),
        ("Armn", "Ա"),
        ("Ethi", "አ"),
        ("Khmr", "ក"),
        ("Laoo", "ກ"),
        ("Mymr", "က"),
    ];
    LETTERS.iter().find(|(script, _)| scripts.contains(script)).map_or("A", |(_, letter)| letter)
}

/// A layout Windows can add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spare {
    /// `0401:00000401`: what [`install`] takes.
    pub id: String,
    /// "Arabic (Saudi Arabia), Arabic (101)".
    pub name: String,
}

/// Every layout the person doesn't have, by name.
pub fn spare(used: &[Layout]) -> Vec<Spare> {
    let mut spare: Vec<_> = Registry::read()
        .names
        .into_iter()
        .filter_map(|(klid, layout)| {
            let language = u32::from_str_radix(&klid, 16).ok()? & 0xFFFF;
            let name = locale_info(&locale_name(language)?, LOCALE_SLOCALIZEDDISPLAYNAME)?;
            let have = used.iter().any(|own| own.language == name && own.layout == layout);
            (!have).then(|| Spare {
                id: format!("{language:04X}:{klid}"),
                name: if name.contains(&layout) { name } else { format!("{name}, {layout}") },
            })
        })
        .collect();
    spare.sort_by(|a, b| a.name.cmp(&b.name));
    spare
}

/// Adds a layout to the person's own (`InstallLayoutOrTip`).
pub fn install(id: &str) -> Result<(), String> {
    change(id, 0).then_some(()).ok_or_else(|| "Windows did not add this keyboard.".into())
}

/// Takes one of the person's layouts away.
pub fn uninstall(layout: &Layout) -> Result<(), String> {
    const TAKE_AWAY: u32 = 1;
    let hkl = u32::from_str_radix(&layout.id, 16).map_err(|e| e.to_string())?;
    let klid = klid(hkl, |id| Registry::read().ids.get(&id).cloned());
    change(&format!("{:04X}:{klid}", hkl & 0xFFFF), TAKE_AWAY)
        .then_some(())
        .ok_or_else(|| "Windows did not remove this keyboard.".into())
}

fn change(id: &str, flags: u32) -> bool {
    windows::core::link!("input.dll" "system" fn InstallLayoutOrTip(layouts: PCWSTR, flags: u32) -> windows::core::BOOL);
    let id = HSTRING::from(id);
    // SAFETY: the documented export; the text outlives the call.
    unsafe { InstallLayoutOrTip(PCWSTR(id.as_ptr()), flags) }.as_bool()
}

/// The layout the window's thread uses.
pub fn current(window: Option<isize>) -> Option<String> {
    let window = HWND(window? as *mut _);
    // SAFETY: read-only queries; a stale window reads as thread 0, the caller's layout.
    let hkl = unsafe { GetKeyboardLayout(GetWindowThreadProcessId(window, None)) };
    (!hkl.is_invalid()).then(|| id_of(hkl.0 as usize))
}

/// Asks `window` to switch to the layout `id`.
pub fn switch(window: isize, id: &str) -> Result<(), String> {
    if !layouts().iter().any(|l| l.id == id) {
        return Err(format!("{id} isn't installed"));
    }
    ask(window, id)
}

fn ask(window: isize, id: &str) -> Result<(), String> {
    // HKLs are sign-extended on 64-bit (0xF0020409 is 0xFFFFFFFFF0020409).
    let hkl =
        u32::from_str_radix(id, 16).map_err(|_| format!("not a layout: {id}"))? as i32 as isize;
    // SAFETY: posting to a window; a stale one just fails.
    unsafe {
        PostMessageW(
            Some(HWND(window as *mut _)),
            WM_INPUTLANGCHANGEREQUEST,
            WPARAM(0),
            LPARAM(hkl),
        )
    }
    .map_err(|e| e.to_string())
}

/// A step from one of the installed layouts to another, as places in the list.
pub struct Step {
    pub all: Vec<Layout>,
    pub from: usize,
    pub to: usize,
}

/// Asks `window` for the layout after `now` (or before it), else after its own: an app that is
/// slow to change still has the old one. `None` with only one layout.
pub fn step(window: isize, side: Direction, now: Option<String>) -> Option<Step> {
    let all = layouts();
    let place = |id: String| all.iter().position(|l| l.id == id);
    let from = now.and_then(place).or_else(|| place(current(Some(window))?))?;
    let to = match side {
        Direction::Right => (from + 1) % all.len(),
        Direction::Left => (from + all.len() - 1) % all.len(),
    };
    ask(window, &all[to].id).ok().filter(|()| to != from)?;
    Some(Step { all, from, to })
}

thread_local! {
    static WATCH: RefCell<Option<(Waker, u32)>> = const { RefCell::new(None) };
}

/// The shell hook window that hears layout changes, while a `language` module is on screen.
pub struct LanguageWatch {
    window: HWND,
}

impl LanguageWatch {
    /// Call on the main thread.
    pub fn start(waker: Waker) -> Option<Self> {
        // SAFETY: plain registration and a never-shown window of ours, destroyed on drop.
        unsafe {
            let instance = GetModuleHandleW(None).ok()?;
            let class = w!("glaze.bars.language");
            let info = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(on_shell),
                hInstance: instance.into(),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassExW(&info); // a second start finds it registered
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class,
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
            .ok()?;
            let message = RegisterWindowMessageW(w!("SHELLHOOK"));
            WATCH.with(|w| *w.borrow_mut() = Some((waker, message)));
            if !RegisterShellHookWindow(window).as_bool() {
                log::info!("language: no shell hook; following foreground changes only");
            }
            Some(Self { window })
        }
    }
}

impl Drop for LanguageWatch {
    fn drop(&mut self) {
        // SAFETY: our window, on its thread.
        unsafe {
            let _ = DeregisterShellHookWindow(self.window);
            let _ = DestroyWindow(self.window);
        }
        WATCH.with(|w| *w.borrow_mut() = None);
    }
}

unsafe extern "system" fn on_shell(
    window: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    WATCH.with(|w| {
        if let Ok(watch) = w.try_borrow()
            && let Some((waker, message)) = watch.as_ref()
            && msg == *message
            && wparam.0 as u32 == HSHELL_LANGUAGE
        {
            waker.send(Msg::Flyout(Done::Changed(Watched::Core(Topic::Language))));
        }
    });
    // SAFETY: default handling of a message we were called with.
    unsafe { DefWindowProcW(window, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_ids_follow_the_hkl_rules() {
        let none = |_| None;
        assert_eq!(klid(0x0409_0409, none), "00000409", "US English");
        assert_eq!(klid(0x0809_0409, none), "00000809", "UK layout on English");
        assert_eq!(klid(0xE001_0411, none), "E0010411", "Japanese IME");
        assert_eq!(klid(0x0000_0407, none), "00000407");
        let by_id = |id: u16| (id == 0x0002).then(|| "00010409".to_owned());
        assert_eq!(
            klid(0xF002_0409, by_id),
            "00010409",
            "US-Dvorak through Layout Id"
        );
        assert_eq!(
            klid(0xF0FF_0409, none),
            "00000409",
            "unknown index: the language's own"
        );
    }

    #[test]
    fn ids_are_hex_hkls() {
        assert_eq!(id_of(0x0409_0409), "04090409");
        assert_eq!(id_of(0xFFFF_FFFF_E001_0411), "e0010411");
        assert_eq!(
            usize::from_str_radix(&id_of(0x0809_0409), 16),
            Ok(0x0809_0409)
        );
    }

    #[test]
    fn keys_tell_the_layouts_apart() {
        let layout = |id: &str, layout: &str| Layout {
            id: id.into(),
            language: String::new(),
            layout: layout.into(),
            short: String::new(),
            region: String::new(),
        };
        let told = |layouts: &[Layout]| -> Vec<(String, String)> {
            keys(layouts).into_iter().map(|key| (key.sign, key.name)).collect()
        };
        let pairs = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs.iter().map(|(sign, name)| ((*sign).into(), (*name).into())).collect()
        };
        let (us, uk) = (layout("04090409", "US"), layout("08090409", "United Kingdom"));
        let (arabic, french) = (layout("04010401", "Arabic (101)"), layout("040c040c", "French"));
        assert_eq!(told(&[us.clone(), arabic.clone()]), pairs(&[("A", "English"), ("ع", "العربية")]));
        assert_eq!(told(&[us.clone(), french, arabic]), pairs(&[("EN", "English"), ("FR", "Français"), ("ع", "العربية")]));
        assert_eq!(told(&[us, uk]), pairs(&[("A", "US"), ("A", "United Kingdom")]));
        assert_eq!(told(&[layout("e0010411", "Microsoft IME")]), pairs(&[("あ", "日本語")]));
    }

    #[test]
    fn the_installed_layouts_have_names() {
        // Every Windows install has at least one layout.
        let layouts = layouts();
        assert!(!layouts.is_empty());
        assert!(
            layouts
                .iter()
                .all(|l| !l.language.is_empty() && !l.short.is_empty()),
            "{layouts:?}"
        );
    }
}
