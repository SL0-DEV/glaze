//! The flyouts drawn headless through the same software target the screen gets ([`build`]),
//! with fixed data: golden PNGs (`tests/golden/flyouts`, `GLAZE_BLESS=1` rewrites them),
//! click coverage of every body and control, placement, and the panels' pure logic.

use glaze_bars::audio::Volume;
use glaze_bars::flyouts::bluetooth::Device as Paired;
use glaze_bars::flyouts::clipboard::{Entry as ClipEntry, History as ClipHistory, Kind as ClipKind};
use glaze_bars::flyouts::controls;
use glaze_bars::flyouts::index::App;
use glaze_bars::flyouts::language::Layout;
use glaze_bars::flyouts::lights::Light;
use glaze_bars::flyouts::mixer::{Device, MixerState, Session};
use glaze_bars::flyouts::notifications::{Notification, NotificationList};
use glaze_bars::flyouts::quick::{PowerMode, RadioInfo, RadioKind};
use glaze_bars::flyouts::vpn::Profile;
use glaze_bars::flyouts::wifi::{Network, Security, WifiError, WifiState};
use glaze_bars::style::{Look as BarLook, NativeStyle, Scheme};
use glaze_bars::system::Battery;
use glaze_bars::tray_data::TrayItem;
use glaze_desktop::{Monitor, Rect as Screen};
use glaze_ui::calendar::Date;
use glaze_ui::icons::Icon;
use glaze_ui::{Kind as SurfaceKind, Point, Role, Surface, TextField, Ui, render};
use std::time::Instant;
use windows::Win32::Foundation::SYSTEMTIME;

use super::bluetooth::Bluetooth;
use super::calendar::Calendar;
use super::energy::Energy;
use super::language::Language;
use super::ask::Asked;
use super::launcher::{self, Launcher, Scope};
use super::look::Look;
use super::mixer::Mixer;
use super::notifications::{self, Center};
use super::power::Power;
use super::player;
use super::quick::Quick;
use super::tray::Overflow;
use super::wifi::{self, Join, Wifi};
use super::{Kind, Panel, build, place};

const QUESTION: &str = "Why is the sky blue?";

/// Wednesday 4 November 2026, 09:41.
fn now() -> SYSTEMTIME {
    SYSTEMTIME {
        wYear: 2026,
        wMonth: 11,
        wDayOfWeek: 3,
        wDay: 4,
        wHour: 9,
        wMinute: 41,
        ..Default::default()
    }
}

/// 09:41 that day, ms since the epoch (UTC; only differences matter).
const NOW_MS: u64 = 1_793_785_260_000;

fn note(
    id: u32,
    app: &str,
    aumid: Option<&str>,
    title: &str,
    body: &str,
    minutes_ago: u64,
) -> Notification {
    Notification {
        id,
        app: app.into(),
        aumid: aumid.map(Into::into),
        package_family_name: None,
        icon: None,
        title: title.into(),
        body: body.into(),
        at: NOW_MS - minutes_ago * 60_000,
        offer: None,
    }
}

fn notifications() -> NotificationList {
    NotificationList {
        notifications: vec![
            note(
                1,
                "Mail",
                Some("mail"),
                "Ada Lovelace",
                "The engine notes are ready for review.",
                4,
            ),
            note(
                2,
                "Mail",
                Some("mail"),
                "Charles Babbage",
                "Lunch on Thursday?",
                52,
            ),
            note(
                3,
                "Calendar",
                None,
                "Standup in 15 minutes",
                "Room 4 and on Teams",
                120,
            ),
        ],
        error: None,
    }
}

fn clip(kind: ClipKind, text: &str) -> ClipEntry {
    ClipEntry { kind, text: text.into(), image: None, styled: false, at: None }
}

/// Two days of changing weather and four calmer ones.
fn forecast() -> crate::bars::readings::Weather {
    let hour = |i: u32| {
        let code = [2, 2, 3, 61, 61, 95, 3, 1, 0, 0, 0, 0][i as usize];
        serde_json::json!({ "time": format!("2026-11-04T{:02}:00", 13 + i.min(10)), "temperature": 18.0 - f64::from(i) * 0.7,
            "code": code, "is_day": i < 6, "precipitation_probability": if code >= 61 { 70.0 } else { 0.0 } })
    };
    let day = |(i, (code, min, max, rain)): (usize, (u32, f64, f64, f64))| {
        serde_json::json!({ "date": format!("2026-11-{:02}", 4 + i), "code": code, "min": min, "max": max, "precipitation_probability": rain })
    };
    let days = [(2, 12.0, 21.0, 30.0), (61, 11.0, 16.0, 80.0), (3, 9.0, 15.0, 5.0), (0, 8.0, 17.0, 0.0), (0, 10.0, 20.0, 0.0), (71, -1.0, 4.0, 60.0)];
    crate::bars::readings::Weather {
        temperature: 18.4,
        feels: 17.0,
        rain: Some(30.0),
        humidity: 62.0,
        wind: "14 km/h".into(),
        sky: "Partly cloudy".into(),
        place: "Lisbon".into(),
        now: serde_json::json!({ "code": 2, "is_day": true }),
        forecast: serde_json::json!({
            "hourly": (0..12).map(hour).collect::<Vec<_>>(),
            "days": days.into_iter().enumerate().map(day).collect::<Vec<_>>(),
        }),
        ..Default::default()
    }
}

fn no_wifi() -> WifiState {
    WifiState { networks: vec![], error: Some(WifiError::NoAdapter), failed: None }
}

/// Fills the shared list, which tests keep in memory.
fn plan_the_day() {
    if crate::agenda::with(|a| !a.events.is_empty()) {
        return;
    }
    crate::agenda::change(|a| {
        a.add_event("Standup", "2026-11-04", "10:00")?;
        a.add_event("Dentist", "2026-11-04", "15:30")?;
        a.add_event("Mum's birthday", "2026-11-04", "")?;
        a.add_event("Review", "2026-11-06", "09:00")?;
        a.add_event("Dinner", "2026-11-06", "19:30")?;
        let milk = a.add_todo("Buy milk")?;
        a.add_todo("Send the photos to everyone who was there last weekend")?;
        a.add_todo("Water the plants")?;
        a.tick(milk, "2026-11-04")
    })
    .unwrap();
}

fn song() -> Option<player::Card> {
    Some(player::Card {
        title: "Kiptime".into(),
        artist: "brillion.".into(),
        playing: true,
        progress: Some(0.58),
        artwork_src: None,
    })
}

fn home(song: Option<player::Card>, typed: &str) -> super::home::Home {
    let at = crate::widgets::time::Stamp {
        date: Date { year: 2026, month: 11, day: 4 },
        hour: 9,
        minute: 41,
        second: 0,
        ms: NOW_MS as i64,
    };
    let start = Instant::now() - std::time::Duration::from_secs(150);
    let timer = crate::bars::Timer::start("Tea", std::time::Duration::from_secs(600), start);
    let messages = notifications().notifications.into_iter().take(2).collect();
    let running = song.is_some().then_some(&timer);
    super::home::Home::with(at, player::Player::showing(song), running, messages, typed)
}

fn ai_limits() -> super::limits::Limits {
    use glaze_config::limits::{Account, Limit};
    let at = |day: u32, hour: u32, minute: u32| {
        crate::widgets::time::local_epoch(Date { year: 2026, month: 11, day }, hour, minute).unwrap() / 1000
    };
    let limit = |name: &str, used: f64, resets: i64, hours: i64| Limit { name: name.into(), used, resets: Some(resets), lasts: Some(hours * 3600) };
    let account = |id: &str, name: &str, checked: i64, limits: Vec<Limit>| Account { id: id.into(), name: name.into(), checked, limits };
    let now = at(4, 9, 41);
    let accounts = vec![
        account("claude", "Claude", now, vec![limit("5 hours", 62.0, at(4, 12, 0), 5), limit("Week", 25.0, at(8, 15, 0), 168)]),
        account("codex", "Codex", at(4, 8, 5), vec![limit("Week", 96.0, at(6, 3, 0), 168)]),
        account("cursor", "Cursor", now, vec![limit("Month", 4.0, at(30, 20, 0), 720)]),
    ];
    super::limits::Limits::with(accounts, now)
}

/// The first two have a picture, the last of several is gone.
fn shelf(names: &[&str], chosen: Vec<u64>) -> super::shelf::Shelf {
    let picture = |width: u32, height: u32| {
        let pixels = (0..height).flat_map(|y| (0..width).flat_map(move |x| [200 - (y * 120 / height) as u8, 130, (90 + x * 100 / width) as u8, 255]));
        Some(std::sync::Arc::new(glaze_ui::Image { width, height, pixels: pixels.collect() }))
    };
    let items = names.iter().enumerate().map(|(i, name)| glaze_config::shelf::Item { id: i as u64 + 1, path: format!(r"C:\Work\{name}").into() });
    let pictures = [picture(68, 96), picture(144, 90)];
    let gone: Vec<u64> = (names.len() > 1).then_some(names.len() as u64).into_iter().collect();
    super::shelf::Shelf::with(items.collect(), true, chosen, &gone, &pictures)
}

const DOWNLOADED: [&str; 11] = [
    "coast at dusk, the long way round.png",
    "Ticket 2026-05-14.pdf",
    "Trip",
    "setup-x64-2.18.4.exe",
    "Notes.txt",
    "Budget 2026 final.xlsx",
    "font.zip",
    "talk.mp4",
    "song.flac",
    "a.txt",
    "b.txt",
];

/// Files that came one after the other, the first two with a picture.
fn downloads(rows: bool, names: &[&str], count: usize) -> super::folder::Folder {
    use super::folder::{Folder, Found, Thing};
    let picture = |width: u32, height: u32| {
        let pixels = (0..height).flat_map(|y| (0..width).flat_map(move |x| [90, (100 + y * 100 / height) as u8, 200 - (x * 90 / width) as u8, 255]));
        Some(std::sync::Arc::new(glaze_ui::Image { width, height, pixels: pixels.collect() }))
    };
    let path = r"C:\Users\Ada\Downloads";
    let day = |i: usize| glaze_ui::calendar::Date { year: 2024, month: 5, day: 14 - i as u32 };
    let ms = |i: usize| crate::widgets::time::local_epoch(day(i), 20 - i as u32, 5).unwrap();
    let at = |i: usize| std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_millis(ms(i) as u64);
    let thing = |(i, name): (usize, &&str)| Thing {
        path: format!("{path}\\{name}").into(),
        folder: !name.contains('.'),
        size: 1 << (12 + 3 * i),
        at: at(i),
    };
    let things = names.iter().enumerate().map(thing).collect();
    Folder::with(path, rows, Ok(Found { changed: None, things, count }), &[picture(144, 90), picture(68, 96)])
}

fn panels(ui: &mut Ui, surface: &Surface) -> Vec<(&'static str, Box<dyn Panel>)> {
    let quick = controls::State {
        radios: vec![
            RadioInfo {
                kind: RadioKind::Wifi,
                name: "Wi-Fi".into(),
                on: true,
            },
            RadioInfo {
                kind: RadioKind::Bluetooth,
                name: "Bluetooth".into(),
                on: false,
            },
        ],
        power: Some(PowerMode::Balanced),
        hotspot: None,
        dnd: Some(true),
        night_light: Some(false),
        airplane: Some(false),
    };
    let wifi = WifiState {
        networks: vec![
            Network::new("Home", 92, Security::Wpa2, true, true),
            Network::new("Café Libre", 61, Security::Open, false, false),
            Network::new("Neighbour 5G", 28, Security::Wpa3, false, false),
        ],
        error: None,
        failed: None,
    };
    let vpn = |id: &str, name: &str, connected| Profile {
        id: id.into(),
        name: name.into(),
        shared: false,
        connected,
        can_change: true,
    };
    let paired = |id: &str, icon, connected, battery| Paired {
        id: id.into(),
        name: id.into(),
        icon,
        connected,
        battery,
        sound: icon == Icon::Headphones,
        container: None,
    };
    let mixer = MixerState {
        devices: vec![
            Device {
                id: "a".into(),
                name: "Speakers (Realtek Audio)".into(),
                default: true,
            },
            Device {
                id: "b".into(),
                name: "Headphones".into(),
                default: false,
            },
        ],
        inputs: vec![
            Device { id: "m".into(), name: "Microphone (USB Audio)".into(), default: true },
            Device { id: "n".into(), name: "Headset".into(), default: false },
        ],
        sessions: vec![
            Session {
                id: "s".into(),
                name: "System sounds".into(),
                icon: None,
                level: 1.0,
                muted: false,
                system: true,
                active: false,
            },
            Session {
                id: "p".into(),
                name: "Spotify".into(),
                icon: None,
                level: 0.7,
                muted: false,
                system: false,
                active: true,
            },
        ],
    };
    let layout = |id: &str, language: &str, layout: &str| Layout {
        id: id.into(),
        language: language.into(),
        layout: layout.into(),
        short: String::new(),
        region: String::new(),
    };
    let light = |name: &str, level| Light { id: name.into(), device: String::new(), name: name.into(), level };
    let tray = |id: &str, name: &str| TrayItem {
        id: id.into(),
        name: name.into(),
        ..Default::default()
    };
    let s = 1.0;
    let field = TextField::new(
        surface.hwnd(),
        Launcher::field_rect(s),
        false,
        Launcher::field_text(s),
        Look::default().theme().color.label,
    )
    .unwrap();
    let app = |name: &str| App {
        id: name.to_lowercase(),
        name: name.into(),
        path: format!("shell:AppsFolder\\{name}"),
        icon: None,
        keywords: vec![],
        packaged: false,
    };
    let apps = [
        "Calculator",
        "Code",
        "Edge",
        "Files",
        "Mail",
        "Photos",
        "Spotify",
        "Terminal",
    ]
    .map(app)
    .to_vec();
    let _ = ui;
    plan_the_day();
    vec![
        (
            "calendar",
            Box::new(Calendar::at(now(), Some(1))) as Box<dyn Panel>,
        ),
        (
            "quick",
            Box::new(Quick::with_media(
                quick.clone(),
                vec![light("DELL U2720Q", 60)],
                Some(Volume {
                    level: 0.4,
                    muted: false,
                }),
                Some(Battery {
                    percent: 82,
                    charging: true,
                }),
                song(),
                Some("Speakers (Realtek Audio)"),
            )),
        ),
        (
            "quick-screens",
            Box::new(Quick::with(
                quick,
                vec![light("DELL U2720Q", 80), light("LG ULTRAGEAR 27GP850-B 165 Hz", 45)],
                Some(Volume { level: 0.4, muted: false }),
                None,
            )),
        ),
        (
            "wifi",
            Box::new(Wifi::with(wifi.clone(), Some(true), Some("Café Libre"))),
        ),
        (
            "wifi-password",
            Box::new(Wifi::with(wifi, Some(true), None).asking("Neighbour 5G", None)),
        ),
        (
            "network",
            Box::new(
                Wifi::with(no_wifi(), None, None)
                    .wired("Home", vec![vpn("a", "Office", true), vpn("b", "Travel", false)]),
            ),
        ),
        (
            "bluetooth",
            Box::new(Bluetooth::with(
                Some(true),
                vec![
                    paired("Studio Headphones", Icon::Headphones, true, Some(80)),
                    paired("Travel Buds", Icon::Headphones, false, None),
                    paired("Keyboard", Icon::Keyboard, true, None),
                ],
            )),
        ),
        (
            "energy",
            Box::new(Energy::with(
                PowerMode::Balanced,
                Some(Battery { percent: 64, charging: false }),
                Some(std::time::Duration::from_secs(200 * 60)),
            )),
        ),
        (
            "mixer",
            Box::new(Mixer::with(
                mixer,
                Some(Volume {
                    level: 0.5,
                    muted: false,
                }),
            )),
        ),
        (
            "notifications",
            Box::new(Center::with(
                notifications(),
                Calendar::at(now(), Some(1)),
                NOW_MS,
            )),
        ),
        (
            "calendar-zones",
            Box::new(Calendar::with_zones(
                now(),
                NOW_MS as i64,
                vec![
                    glaze_bars::config::Zone {
                        zone: "America/New_York".into(),
                        label: Some("New York".into()),
                    },
                    glaze_bars::config::Zone {
                        zone: "Asia/Kathmandu".into(),
                        label: None,
                    },
                ],
            )),
        ),
        ("power", Box::new(Power::default())),
        ("weather", Box::new(super::weather::Weather::with(Some(forecast())))),
        ("weather-none", Box::new(super::weather::Weather::with(None))),
        ("power-confirm", Box::new(Power::asking(4))),
        (
            "language",
            Box::new(Language::with(
                vec![
                    layout("4090409", "English (United States)", "US"),
                    layout(
                        "40c040c",
                        "Français (France)",
                        "French",
                    ),
                    layout("e0010411", "日本語", "Microsoft IME"),
                ],
                Some("4090409".into()),
                0,
            )),
        ),
        (
            "tray",
            Box::new(Overflow::with(vec![
                tray("1", "OneDrive"),
                tray("2", "Steam"),
                tray("3", "Security"),
                tray("4", "Bluetooth devices"),
                tray("5", "Discord"),
            ])),
        ),
        ("launcher-calc", Box::new(Launcher::with(apps.clone(), "100 km to mi"))),
        ("launcher-money", Box::new(Launcher::with(apps.clone(), "100 usd to eur"))),
        ("launcher-search", Box::new(Launcher::with(apps.clone(), "ti").windows(&[("Quarterly times - Excel", "Excel")]))),
        ("launcher-ask", Box::new(Launcher::with(apps.clone(), QUESTION).asking(None))),
        (
            "launcher-answer",
            Box::new(Launcher::with(apps.clone(), QUESTION).asking(Some(Asked::with(
                QUESTION,
                Some(Ok(
                    "Air scatters blue light far more than red, because blue has a shorter wavelength. Blue reaches your eyes from every part of the sky, so the whole sky looks blue.\n\nAt sunset the light crosses much more air. Most of the blue is scattered away before it reaches you, and the reds and oranges are left.",
                )),
            )))),
        ),
        (
            "launcher-clipboard-several",
            Box::new(
                Launcher::with(vec![], "").typed_in(field.clone()).clips(
                    ClipHistory {
                        enabled: true,
                        entries: vec![
                            clip(ClipKind::Link, "https://www.example.com/tickets?day=2&utm_source=mail&fbclid=9"),
                            clip(ClipKind::Text, "Order 4711"),
                            clip(ClipKind::Text, "12 Harbour Street"),
                            clip(ClipKind::Text, "Alex Morgan"),
                        ],
                    },
                    launcher::Details {
                        text: Some("https://www.example.com/tickets?day=2&utm_source=mail&fbclid=9".into()),
                        facts: vec![("Copied", "Today at 14:05".into()), ("Trackers", "utm_source, fbclid".into())],
                        ..Default::default()
                    },
                ).marked(&[3, 2, 1]),
            ),
        ),
        ("launcher-emoji", Box::new(Launcher::with(vec![], "").in_scope(Scope::Emoji))),
        ("launcher-themes", Box::new(Launcher::with(vec![], "").in_scope(Scope::Themes))),
        (
            "launcher-windows",
            Box::new(
                Launcher::with(vec![], "")
                    .windows(&[("Quarterly times - Excel", "Excel"), ("Inbox - Mail", "Mail")])
                    .layouts(&[("Work", &["Excel", "Mail", "Visual Studio Code", "Excel"]), ("Evening", &["Glaze Media", "Google Chrome"])]),
            ),
        ),
        ("launcher-commands", Box::new(Launcher::with(vec![], "window").in_scope(Scope::Commands))),
        (
            "launcher-clipboard",
            Box::new(
                Launcher::with(vec![], "").typed_in(field.clone()).clips(
                    ClipHistory {
                        enabled: true,
                        entries: vec![
                            clip(ClipKind::Text, "Calm, flat-translucent surfaces with generous padding and one spacing rhythm."),
                            clip(ClipKind::Link, "https://github.com/Snowy7/glaze"),
                            clip(ClipKind::Image, "Image"),
                        ],
                    },
                    launcher::Details {
                        text: Some("Calm, flat-translucent surfaces with generous padding and one spacing rhythm.".into()),
                        facts: vec![("Copied", "Today at 14:05".into()), ("Length", "77 characters, 1 line".into())],
                        ..Default::default()
                    },
                ),
            ),
        ),
        ("launcher-win11", Box::new(Launcher::with(apps.clone(), "").typed_in(field.clone()).pinned())),
        ("launcher", Box::new(Launcher::with(apps, "").typed_in(field))),
        ("home", Box::new(home(song(), ""))),
        ("home-typed", Box::new(home(None, "lunch with Ada tomorrow 13:00"))),
        ("limits", Box::new(ai_limits())),
        ("limits-none", Box::new(super::limits::Limits::with(Vec::new(), 0))),
        ("shelf", Box::new(shelf(&["Holiday plan.pdf", "coast at dusk.png", "Notes.txt", "Budget 2026 final.xlsx", "old.zip"], vec![4, 2]))),
        ("shelf-one", Box::new(shelf(&["coast at dusk.png"], vec![]))),
        ("shelf-empty", Box::new(shelf(&[], vec![]))),
        ("folder", Box::new(downloads(false, &DOWNLOADED, 214))),
        ("folder-list", Box::new(downloads(true, &DOWNLOADED[..5], 5))),
        ("folder-empty", Box::new(downloads(false, &[], 0))),
    ]
}

#[test]
fn pressing_the_painted_slider_edge_keeps_the_value_at_each_scale() {
    let mut ui = Ui::new().unwrap();
    let surface = Surface::new(
        SurfaceKind::Popup { activate: true },
        "Slider geometry",
        Role::Dialog,
    ).unwrap();
    for (name, panel) in panels(&mut ui, &surface) {
        if !matches!(name, "quick" | "mixer") {
            continue;
        }
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let (list, _) = build(
                panel.as_ref(), &mut ui.text, &Look::default(), scale, 2000.0,
                (None, None, None), false,
            );
            let hits: Vec<_> = list.hits.iter().filter(|hit| hit.role == Role::Slider).collect();
            assert_eq!(hits.len(), if name == "quick" { 2 } else { 3 });
            for hit in hits {
                let expected = panel.slider_current(hit.id).unwrap();
                let cap = panel.slider_cap(hit.id);
                // Per-app controls are inside the scroll viewport's clip.
                let ops = list.ops.iter().flat_map(|op| match op {
                    glaze_ui::Op::Clipped { ops, .. } => ops.as_ref(),
                    _ => std::slice::from_ref(op),
                });
                let edge = ops.filter_map(|op| {
                    let glaze_ui::Op::Fill { rect, color, .. } = op else { return None };
                    (color.a > 0.0 && (rect.left - hit.rect.left).abs() < 0.01 && rect.top >= hit.rect.top
                        && rect.bottom <= hit.rect.bottom && rect.width() > 0.0)
                        .then_some(rect.right)
                }).min_by(f32::total_cmp).unwrap_or_else(|| panic!("missing fill for {name} {:?}", hit.rect));
                let drag = super::slider::Drag::start(hit.id, hit.rect, cap, scale, edge);
                assert!((drag.value - expected).abs() < 0.001,
                    "{name} at {scale}x, {} became {}", hit.label, drag.value);
                let mut clipped = hit.rect;
                clipped.top = clipped.bottom - 4.0;
                assert_eq!(super::slider::Drag::start(hit.id, clipped, cap, scale, edge).value, drag.value);
            }
        }
    }
}

#[test]
fn every_flyout_matches_its_golden_image_and_takes_clicks_on_its_whole_body() {
    let mut ui = Ui::new().unwrap();
    let surface = Surface::new(
        SurfaceKind::Popup { activate: true },
        "Flyout test",
        Role::Dialog,
    )
    .unwrap();
    let look = Look::default();
    // The same bar in the light scheme (the kit's light palette).
    let light = Look::resolve(
        &glaze_bars::style::Look {
            scheme: Some(glaze_bars::style::Scheme::Light),
            ..Default::default()
        },
        &glaze_theme::Appearance::default(),
        &super::look::fixed_system(),
    );
    let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/flyouts");
    for (name, panel) in panels(&mut ui, &surface) {
        // The style's own fill, for the picture, dark and light.
        for (look, suffix) in [(&look, ""), (&light, "-light")] {
            let (list, size) = build(
                panel.as_ref(),
                &mut ui.text,
                look,
                1.0,
                1400.0,
                (None, None, None),
                false,
            );
            let image = render(&mut ui, &list, size.0, size.1).unwrap();
            let path = golden.join(format!("{name}{suffix}.png"));
            glaze_ui::golden::check(&image, &path).unwrap();
        }
        // Glass under it: the body is invisible but every pixel of its rounded shape is hit.
        let (list, size) = build(
            panel.as_ref(),
            &mut ui.text,
            &look,
            1.0,
            1400.0,
            (None, None, None),
            true,
        );
        let image = render(&mut ui, &list, size.0, size.1).unwrap();
        let radius = look.radius;
        for y in 0..size.1 {
            for x in 0..size.0 {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let inside_corner = |cx: f32, cy: f32| (fx - cx).hypot(fy - cy) <= radius - 1.5;
                let (w, h) = (size.0 as f32, size.1 as f32);
                let in_shape = (fx >= radius && fx <= w - radius)
                    || (fy >= radius && fy <= h - radius)
                    || inside_corner(radius, radius)
                    || inside_corner(w - radius, radius)
                    || inside_corner(radius, h - radius)
                    || inside_corner(w - radius, h - radius);
                if in_shape {
                    assert!(
                        image.pixel(x, y)[3] >= 1,
                        "{name}: body pixel {x},{y} lets clicks through"
                    );
                }
            }
        }
        // Every control lies on the body and is what a click at its centre lands on.
        for hit in &list.hits {
            let r = hit.rect;
            assert!(
                r.left >= 0.0
                    && r.top >= 0.0
                    && r.right <= size.0 as f32 + 0.5
                    && r.bottom <= size.1 as f32 + 0.5,
                "{name}: {} at {r:?} is outside {size:?}",
                hit.label
            );
            let center = Point::new((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
            assert_eq!(
                list.hit_at(center).map(|h| h.id),
                Some(hit.id),
                "{name}: {}",
                hit.label
            );
            assert!(
                image.pixel(center.x as u32, center.y as u32)[3] >= 1,
                "{name}: {}",
                hit.label
            );
        }
    }
}

/// The volume and media panel, and the cards of new notifications.
#[test]
fn a_low_screen_scrolls_the_home_panels_middle() {
    let mut ui = Ui::new().unwrap();
    plan_the_day();
    let panel = home(song(), "");
    let look = Look::default();
    let (tall, size) = build(&panel, &mut ui.text, &look, 1.0, 1400.0, (None, None, None), true);
    let (low, cut) = build(&panel, &mut ui.text, &look, 1.0, 560.0, (None, None, None), true);
    assert!(size.1 > 700 && cut.1 <= 560, "{size:?} {cut:?}");
    let shown = |list: &glaze_ui::DisplayList, label: &str| list.hits.iter().any(|h| &*h.label == label);
    assert!(shown(&tall, "Show all") && !shown(&low, "Show all"));
    assert!(shown(&low, "Pause") && shown(&low, "The whole calendar"));
    assert!(low.hits.iter().all(|h| h.rect.bottom <= cut.1 as f32));
    // Pointing at a plan offers to take it away.
    let plan = low.hits.iter().find(|h| &*h.label == "Dentist").unwrap().id;
    let (pointed, _) = build(&panel, &mut ui.text, &look, 1.0, 560.0, (Some(plan), None, None), false);
    assert!(shown(&pointed, "Remove") && !shown(&low, "Remove"));
    let image = render(&mut ui, &pointed, cut.0, cut.1).unwrap();
    let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/flyouts/home-low.png");
    glaze_ui::golden::check(&image, &golden).unwrap();
}

#[test]
fn small_panels_match_their_golden_images() {
    let mut ui = Ui::new().unwrap();
    let light = Look::resolve(
        &glaze_bars::style::Look { scheme: Some(glaze_bars::style::Scheme::Light), ..Default::default() },
        &glaze_theme::Appearance::default(),
        &super::look::fixed_system(),
    );
    let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/flyouts");
    for (look, suffix) in [(&Look::default(), ""), (&light, "-light")] {
        let mut samples = super::level::samples(&mut ui.text, look);
        samples.extend(super::toasts::samples(&mut ui.text, look));
        for (name, list, size) in samples {
            let list = super::on_body(list, size, look, &look.theme(), 1.0, false);
            let image = render(&mut ui, &list, size.0, size.1).unwrap();
            glaze_ui::golden::check(&image, &golden.join(format!("{name}{suffix}.png"))).unwrap();
        }
    }
}

#[test]
fn hover_and_focus_redraw_only_the_control_they_touch() {
    let mut ui = Ui::new().unwrap();
    let surface = Surface::new(
        SurfaceKind::Popup { activate: true },
        "Flyout test",
        Role::Dialog,
    )
    .unwrap();
    let look = Look::default();
    let panels = panels(&mut ui, &surface);
    let (_, quick) = &panels[1];
    let (rest, _) = build(
        quick.as_ref(),
        &mut ui.text,
        &look,
        1.0,
        1400.0,
        (None, None, None),
        true,
    );
    let same = build(
        quick.as_ref(),
        &mut ui.text,
        &look,
        1.0,
        1400.0,
        (None, None, None),
        true,
    )
    .0;
    assert_eq!(same.damage(&rest), None, "settled: nothing to redraw");
    let tile = rest
        .hits
        .iter()
        .find(|h| h.label.starts_with("Bluetooth,"))
        .unwrap()
        .clone();
    let (hovered, _) = build(
        quick.as_ref(),
        &mut ui.text,
        &look,
        1.0,
        1400.0,
        (Some(tile.id), None, None),
        true,
    );
    let damage = hovered.damage(&rest).unwrap();
    assert!(
        damage.top >= tile.rect.top - 2.0 && damage.bottom <= tile.rect.bottom + 2.0,
        "{damage:?}"
    );
}

fn monitor() -> Monitor {
    Monitor {
        device: r"\\.\DISPLAY2".into(),
        rect: Screen {
            x: -2560,
            y: 0,
            width: 2560,
            height: 1440,
        },
        work: Screen {
            x: -2560,
            y: 48,
            width: 2560,
            height: 1392,
        },
        dpi: 96,
        primary: false,
    }
}

/// One click on a bar module, as the live path sees it: at the button press a shown flyout
/// loses the foreground to the bar and closes; the bar arms the click on a press (Windows reports
/// a quick second press as a double click); the release requests the flyout. The loop settles
/// after each pass, first with the button down, then up.
fn click(toggle: &mut super::Toggle, open: &mut Option<Kind>, kind: Kind, double: bool) {
    if let Some(shown) = open.take() {
        toggle.deactivated(shown);
    }
    let p = glaze_ui::Pointer {
        at: Point::new(4.0, 4.0),
        screen: (4, 4),
    };
    let down = if double {
        crate::bars::double_click(p, glaze_ui::Button::Left, false)
    } else {
        glaze_ui::Event::Press(p, glaze_ui::Button::Left)
    };
    let armed = matches!(down, glaze_ui::Event::Press(..));
    toggle.settle(|| true);
    if armed {
        match toggle.request(*open, kind) {
            super::Step::Show => *open = Some(kind),
            super::Step::Close => *open = None,
            super::Step::Nothing => {}
        }
    }
    toggle.settle(|| false);
}

#[test]
fn native_frost_animates_without_waiting_for_the_wallpaper_overlay() {
    use std::time::{Duration, Instant};
    use glaze_ui::transition::{Easing, Timing};

    let now = Instant::now();
    let half = now + Duration::from_millis(50);
    let end = now + Duration::from_millis(100);
    let timing = Timing::new(true, 100.0, Easing::Bezier([0.0, 0.0, 1.0, 1.0]));
    for (glass, synchronous) in [(true, true), (false, true), (false, false)] {
        let motion = super::Opening::new(timing, glass, synchronous, now).unwrap();
        assert_eq!(motion.offset(now, 1.5, true), -18);
        assert_eq!(motion.offset(half, 1.5, false), 9);
        assert_eq!(motion.offset(end, 1.5, false), 0);
        assert!(motion.progress.done(end));
    }
    let overlay = super::Opening::new(timing, true, false, now).unwrap();
    assert_eq!(overlay.offset(now, 1.5, false), 0);
    assert_eq!(overlay.progress.value(now + super::GLASS_DELAY), 0.0);
    assert!(overlay.progress.done(end + super::GLASS_DELAY));
    let reduced = Timing { enabled: false, ..timing };
    assert!(super::Opening::new(reduced, true, true, now).is_none());
}

#[test]
fn launcher_opening_uses_snappy_pop_rise_and_integer_aligned_bounds() {
    use std::time::{Duration, Instant};
    use glaze_bars::style::MotionStyle;
    use glaze_ui::Spring;
    use glaze_ui::transition::{Easing, Timing};

    let now = Instant::now();
    let default_timing = Timing::new(true, 180.0, Easing::Spring(Spring::DEFAULT));
    let launcher = super::Opening::for_kind(
        Kind::Launcher,
        default_timing,
        MotionStyle::Slide,
        true,
        true,
        now,
    )
    .unwrap();
    assert!(launcher.launcher_pop);
    assert_eq!(launcher.offset(now, 1.0, true), 22, "launcher rises from below regardless of anchor");
    assert!((launcher.scale(now) - super::LAUNCHER_START_SCALE).abs() < 1e-4);
    assert_eq!(launcher.alpha(now), 0.0);
    // Fade completes quickly while the spring finishes settling smoothly.
    assert_eq!(launcher.alpha(now + Duration::from_millis(120)), 1.0);
    assert!(launcher.done(now + Duration::from_millis(450)));
    assert_eq!(launcher.offset(now + Duration::from_millis(450), 1.0, true), 0);
    assert_eq!(launcher.scale(now + Duration::from_millis(450)), 1.0);

    // Asynchronous engine overlay skips pop/move so capture never blinks.
    let overlay = super::Opening::for_kind(
        Kind::Launcher,
        default_timing,
        MotionStyle::Slide,
        true,
        false,
        now,
    )
    .unwrap();
    assert!(!overlay.launcher_pop);
    assert_eq!(overlay.offset(now, 1.0, true), 0);

    // Reduced motion disables the animation cleanly.
    let reduced = Timing { enabled: false, ..default_timing };
    assert!(
        super::Opening::for_kind(Kind::Launcher, reduced, MotionStyle::Slide, true, true, now)
            .is_none()
    );

    // Scaled body stays inside full bounds and snaps every edge to whole pixels.
    let full = glaze_ui::Rect::new(0.0, 0.0, 560.0, 380.0);
    let mid = super::scaled_body(full, 0.93);
    assert_eq!(mid.left, mid.left.round());
    assert_eq!(mid.top, mid.top.round());
    assert_eq!(mid.right, mid.right.round());
    assert_eq!(mid.bottom, mid.bottom.round());
    assert!(mid.left >= full.left && mid.top >= full.top && mid.right <= full.right && mid.bottom <= full.bottom);
    assert_eq!(super::scaled_body(full, 1.0), full);
}

#[test]
fn explicit_rounding_keeps_quick_tiles_round_and_chevrons_independently_clickable() {
    let mut ui = Ui::new().unwrap();
    let wifi = RadioInfo { kind: RadioKind::Wifi, name: "Wi-Fi".into(), on: true };
    let quick = Quick::with(controls::State { radios: vec![wifi], ..Default::default() }, vec![], None, None);
    let mut settings = glaze_config::Look::default();
    for corners in [None, Some(0.0), Some(8.0), Some(24.0)] {
        let mut look = Look::default();
        settings.shape.corners = corners;
        look.apply_settings(&settings, &ui.text);
        let radius = look.theme().radius.card;
        let outer = corners.unwrap_or(26.0);
        assert_eq!(radius > 0.0, outer > 0.0);
        assert_eq!(look.theme().radius.surface, outer);
        assert_eq!(look.menu_tokens().radius, corners.unwrap_or(glaze_ui::WINDOW_CORNER_RADIUS));
        let (glass, _) = build(&quick, &mut ui.text, &look, 1.5, 900.0, (None, None, None), true);
        assert!(matches!(&glass.ops[0],
            glaze_ui::Op::Fill { radius, color, .. } | glaze_ui::Op::Continuous { radius, color, .. }
                if *radius == look.radius_px(1.5) && *color == glaze_ui::Rgba::HIT
        ));
        let (list, _) = build(&quick, &mut ui.text, &look, 1.0, 900.0, (None, None, None), false);
        assert!(matches!(&list.ops[0],
            glaze_ui::Op::Fill { radius, .. } | glaze_ui::Op::Continuous { radius, .. }
                if *radius == outer
        ));
        let wifi = list.hits.iter().find(|h| &*h.label == "Wi-Fi, Home").unwrap();
        let more = list.hits.iter().find(|h| &*h.label == "More about Wi-Fi").unwrap();
        assert!(wifi.actionable && more.actionable);
        let at = Point::new(more.rect.left + 1.0, more.rect.top + 5.0);
        assert_eq!(list.hit_at(at).unwrap().id, more.id);
        assert!(list.ops.iter().any(|op| matches!(op,
            glaze_ui::Op::Fill { rect, radius: drawn, .. }
                if rect.left == wifi.rect.left && rect.right == more.rect.right
                    && rect.top == wifi.rect.top && *drawn == radius
        )));
    }
}

#[test]
fn every_click_on_a_module_toggles_its_flyout() {
    let mut toggle = super::Toggle::default();
    let mut open = None;
    // The reported sequence: open, close, then a quick third click (a double click to Windows)
    // that did nothing; and quick pairs after it.
    for (n, double) in [false, false, true, false, true, false, true].into_iter().enumerate() {
        click(&mut toggle, &mut open, Kind::Notifications, double);
        let expected = (n % 2 == 0).then_some(Kind::Notifications);
        assert_eq!(open, expected, "click {}", n + 1);
    }
    // A click elsewhere closes it (no request follows); the next click on the module opens it
    // at once, however soon.
    click(&mut toggle, &mut open, Kind::Calendar, false);
    toggle.deactivated(Kind::Calendar);
    open = None;
    toggle.settle(|| false);
    click(&mut toggle, &mut open, Kind::Calendar, false);
    assert_eq!(open, Some(Kind::Calendar));
    // A click on another module switches in one click.
    click(&mut toggle, &mut open, Kind::Quick, false);
    assert_eq!(open, Some(Kind::Quick));
    // Win+N toggles with no deactivation in between.
    assert_eq!(toggle.request(None, Kind::Notifications), super::Step::Show);
    assert_eq!(
        toggle.request(Some(Kind::Notifications), Kind::Notifications),
        super::Step::Close
    );
}

#[test]
fn flyouts_open_under_their_module_and_stay_in_the_work_area() {
    let m = monitor();
    let clock = glaze_ui::Rect::new(-1320.0, 8.0, 120.0, 32.0);
    // Centred under the clock, a gap below the bar.
    assert_eq!(
        place(Kind::Calendar, (300, 400), clock, &m, 1.0, true),
        (-1410, 48)
    );
    // Near the right edge it is pushed back inside, keeping the margin.
    let quick = glaze_ui::Rect::new(-60.0, 8.0, 40.0, 32.0);
    assert_eq!(
        place(Kind::Quick, (340, 500), quick, &m, 1.0, true),
        (-8 - 340, 48)
    );
    // Notifications open under the bell like the rest; Win+N's corner anchor keeps them at the
    // right edge. The launcher is centred high on the screen.
    let bell = glaze_ui::Rect::new(-1000.0, 8.0, 40.0, 32.0);
    assert_eq!(
        place(Kind::Notifications, (380, 900), bell, &m, 1.0, true),
        (-980 - 190, 48)
    );
    let corner = glaze_ui::Rect::new(-1.0, 47.0, 1.0, 1.0);
    assert_eq!(
        place(Kind::Notifications, (380, 900), corner, &m, 1.0, true).0,
        -8 - 380
    );
    assert_eq!(
        place(Kind::Launcher, (560, 400), clock, &m, 1.0, true),
        (-2560 + 1000, 48 + 278)
    );
    // A bar down the left side: centred on the work area, not the whole screen; its top stays
    // put whatever its height (results growing never move it).
    let mut side = monitor();
    side.work.x += 200;
    side.work.width -= 200;
    for height in [120, 400, 700] {
        assert_eq!(
            place(Kind::Launcher, (560, height), clock, &side, 1.0, true),
            (-2360 + (2360 - 560) / 2, 48 + 278)
        );
    }
    // Above a bottom dock.
    let dock = glaze_ui::Rect::new(-1300.0, 1380.0, 48.0, 48.0);
    let (_, y) = place(Kind::TrayOverflow, (190, 100), dock, &m, 1.0, false);
    assert_eq!(y, 1380 - 8 - 100);
    // Taller than the screen: it starts at the top of the work area.
    assert_eq!(
        place(Kind::Calendar, (300, 3000), clock, &m, 1.0, true).1,
        48
    );
}

#[test]
fn notifications_group_by_app_newest_first_and_say_how_old_they_are() {
    let groups = notifications::by_app(&notifications().notifications);
    let apps: Vec<_> = groups
        .iter()
        .map(|g| (g.app.as_str(), g.items.len()))
        .collect();
    assert_eq!(apps, [("Mail", 2), ("Calendar", 1)]);
    assert_eq!(groups[0].items[0].id, 1, "newest first in the stack");
    assert_eq!(notifications::ago(NOW_MS, NOW_MS), "now");
    assert_eq!(notifications::ago(NOW_MS - 5 * 60_000, NOW_MS), "5 min");
    assert_eq!(notifications::ago(NOW_MS - 3 * 3_600_000, NOW_MS), "3 h");
    assert_eq!(
        notifications::ago(NOW_MS - 30 * 3_600_000, NOW_MS),
        "Yesterday"
    );
}

#[test]
fn wifi_asks_for_passwords_itself_and_shows_signal_in_four_steps() {
    assert_eq!(
        wifi::join(&Network::new("a", 50, Security::Wpa2, false, false)),
        Join::Password
    );
    assert_eq!(
        wifi::join(&Network::new("a", 50, Security::Wpa2, false, true)),
        Join::Direct,
        "saved"
    );
    assert_eq!(
        wifi::join(&Network::new("a", 50, Security::Open, false, false)),
        Join::Direct
    );
    assert_eq!(
        wifi::join(&Network::new("a", 50, Security::Enterprise, false, false)),
        Join::Settings
    );
    assert_eq!(
        wifi::join(&Network::new("a", 50, Security::Wpa3, true, true)),
        Join::Leave
    );
    assert_eq!([0, 30, 60, 100].map(wifi::bars), [1, 2, 3, 4]);
}

#[test]
fn ending_the_session_asks_first_and_locking_does_not() {
    use glaze_bars::actions::PowerAction::*;
    assert!(Power::confirms(Restart) && Power::confirms(Shutdown) && Power::confirms(Signout));
    assert!(!Power::confirms(Lock) && !Power::confirms(Sleep));
}

#[test]
fn every_flyout_renders_cleanly_in_all_five_styles_and_150_dpi() {
    let mut ui = Ui::new().unwrap();
    let surface = Surface::new(
        SurfaceKind::Popup { activate: true },
        "Flyout multi-style test",
        Role::Dialog,
    )
    .unwrap();
    let panels = panels(&mut ui, &surface);
    for style in [
        NativeStyle::Liquid,
        NativeStyle::OneUi,
        NativeStyle::Fluent,
        NativeStyle::Solid,
        NativeStyle::Mono,
    ] {
        for scheme in [Scheme::Dark, Scheme::Light] {
            let look = Look::resolve(
                &BarLook {
                    style: Some(style),
                    scheme: Some(scheme),
                    ..Default::default()
                },
                &glaze_theme::Appearance::default(),
                &super::look::fixed_system(),
            );
            for scale in [1.0f32, 1.5] {
                for (name, panel) in &panels {
                    let (list, size) = build(
                        panel.as_ref(),
                        &mut ui.text,
                        &look,
                        scale,
                        1400.0 * scale,
                        (None, None, None),
                        false,
                    );
                    assert!(
                        size.0 > 0 && size.1 > 0,
                        "{name} ({style:?}/{scheme:?} @{scale}x)"
                    );
                    for hit in &list.hits {
                        let r = hit.rect;
                        assert!(
                            r.left >= -0.5
                                && r.top >= -0.5
                                && r.right <= size.0 as f32 + 0.5
                                && r.bottom <= size.1 as f32 + 0.5,
                            "{name} ({style:?}/{scheme:?} @{scale}x): {} at {r:?} outside {size:?}",
                            hit.label
                        );
                        let center = Point::new((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
                        assert_eq!(
                            list.hit_at(center).map(|h| h.id),
                            Some(hit.id),
                            "{name} ({style:?}/{scheme:?} @{scale}x): {}",
                            hit.label
                        );
                    }
                    // Render 1x for every style/scheme and 1.5x for Liquid to keep runtime fast.
                    if scale == 1.0 || (style == NativeStyle::Liquid && scheme == Scheme::Dark) {
                        let image = render(&mut ui, &list, size.0, size.1).unwrap();
                        assert_eq!((image.width, image.height), size);
                    }
                }
            }
        }
    }
}

#[test]
fn edge_states_empty_loading_error_and_long_text_stay_bounded() {
    let mut ui = Ui::new().unwrap();
    let surface = Surface::new(
        SurfaceKind::Popup { activate: true },
        "Flyout edge states",
        Role::Dialog,
    )
    .unwrap();
    let look = Look::default();
    let field = TextField::new(
        surface.hwnd(),
        Launcher::field_rect(1.0),
        false,
        Launcher::field_text(1.0),
        look.theme().color.label,
    )
    .unwrap();
    let long = "Very Long Enterprise Name That Must Ellipsize Cleanly Without Overflowing The Card Bounds 5GHz";
    let cases: Vec<(&str, Box<dyn Panel>)> = vec![
        (
            "wifi-no-adapter",
            Box::new(Wifi::with(
                no_wifi(),
                None,
                None,
            )),
        ),
        (
            "wifi-location-off",
            Box::new(Wifi::with(
                WifiState {
                    networks: vec![],
                    error: Some(WifiError::Location),
                    failed: None,
                },
                Some(true),
                None,
            )),
        ),
        (
            "wifi-long-ssid",
            Box::new(Wifi::with(
                WifiState {
                    networks: vec![Network::new(long, 85, Security::Enterprise, true, true)],
                    error: None,
                    failed: None,
                },
                Some(true),
                None,
            )),
        ),
        (
            "mixer-empty",
            Box::new(Mixer::with(
                MixerState {
                    devices: vec![],
                    inputs: vec![],
                    sessions: vec![],
                },
                None,
            )),
        ),
        (
            "notifications-empty",
            Box::new(Center::with(
                NotificationList {
                    notifications: vec![],
                    error: None,
                },
                Calendar::at(now(), Some(1)),
                NOW_MS,
            )),
        ),
        ("language-empty", Box::new(Language::with(vec![], None, 0))),
        ("tray-empty", Box::new(Overflow::with(vec![]))),
        (
            "quick-desktop-minimal",
            Box::new(Quick::with(
                controls::State::default(),
                vec![],
                None,
                None,
            )),
        ),
        (
            "launcher-clip-off",
            Box::new(Launcher::with(vec![], "").typed_in(field).clips(ClipHistory { enabled: false, entries: vec![] }, Default::default())),
        ),
        ("launcher-no-match", Box::new(Launcher::with(vec![], "zzzzzz"))),
        ("launcher-asking", Box::new(Launcher::with(vec![], QUESTION).asking(Some(Asked::with(QUESTION, None))))),
        (
            "launcher-no-answer",
            Box::new(Launcher::with(vec![], QUESTION).asking(Some(Asked::with(
                QUESTION,
                Some(Err("Claude did not accept the key. Paste it again in Settings.")),
            )))),
        ),
        (
            "launcher-long-answer",
            Box::new(Launcher::with(vec![], QUESTION).asking(Some(Asked::with(
                QUESTION,
                Some(Ok(&"السماء زرقاء لأن الهواء يشتت الضوء الأزرق أكثر من الأحمر.\n\n".repeat(20))),
            )))),
        ),
    ];
    for (name, panel) in cases {
        let (list, size) = build(
            panel.as_ref(),
            &mut ui.text,
            &look,
            1.0,
            1000.0,
            (None, None, None),
            false,
        );
        let image = render(&mut ui, &list, size.0, size.1).unwrap();
        assert!(image.width > 0 && image.height > 0, "{name}");
        for hit in &list.hits {
            let r = hit.rect;
            assert!(
                r.left >= -0.5
                    && r.top >= -0.5
                    && r.right <= size.0 as f32 + 0.5
                    && r.bottom <= size.1 as f32 + 0.5,
                "{name}: {} at {r:?} outside {size:?}",
                hit.label
            );
        }
    }
}
