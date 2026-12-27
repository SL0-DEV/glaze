//! Glaze Capture. `glaze-capture` freezes the screen to pick an area, a window or a display;
//! `--display` takes the display the pointer is on at once, `--delay <seconds>` waits first.
//! `--scroll` starts the picker in scrolling mode.
//! `--board` opens the live Transparency Board (`--board --toggle` toggles it,
//! `--clear-board-session` wipes temporary per-boot board data).
//! `--capture-ext` runs as a non-replacing companion extension for Windows' own capture keys
//! (`Win+Shift+S` / `Print Screen`).
//! `--dictate` writes down what is said, `--write-down <file>` what a sound or video file says.
//! `--color` picks a color and copies it; `--answer <window>` sends it to a window instead.
//! Print Screen and Win+Shift+S start it when the person has said so (Studio, Settings, Capture).
//!
//! `--fixture picker|markup|sketch|record|card|board|board-convert|board-pinned|capture-ext <picture>`
//! draws one of its views from a picture instead of the screen, with the shared headless flags.
mod agent;
mod board;
mod board_store;
mod capture_ext;
mod card;
mod codes;
mod dictate;
mod encode;
mod frame;
mod join;
mod picker;
mod live;
mod pin;
mod record;
mod screen;
mod scroll;
mod session;
mod sketch;
mod sound;
mod speech;
mod transcript;

use glaze_app::{Options, Process, picture};
use std::{cell::RefCell, process::ExitCode, rc::Rc, sync::Arc};

pub fn main() -> ExitCode {
    if let Some(code) = glaze_agent::serve(agent::answer) {
        return code;
    }
    let mut args = std::env::args().skip_while(|arg| arg != "--fixture").skip(1);
    let options = |size| Options {
        single: None,
        title: "Capture",
        size,
        min: (100, 100),
    };
    let open = |path: &str| -> anyhow::Result<_> { Ok(picture::open(path.as_ref())?.image) };
    match args.next().as_deref() {
        Some(view @ ("picker" | "record" | "words" | "color" | "scroll" | "markup" | "sketch")) => {
            let color = view == "color";
            glaze_app::main(Process::Capture, options((1280.0, 720.0)), |args, _| {
            let image = open(args.last().map_or("", String::as_str))?;
            let (w, h) = (image.width as f32, image.height as f32);
            // Two windows, one over the other, to point at.
            let windows = [(0.52, 0.2, 0.4, 0.5), (0.1, 0.12, 0.6, 0.7)]
                .map(|(x, y, across, down)| {
                    glaze_app::glaze_ui::Rect::new(
                        (x * w).round(),
                        (y * h).round(),
                        (across * w).round(),
                        (down * h).round(),
                    )
                })
                .map(|r| (r, 0))
                .into();
            let display = screen::Display {
                at: (0, 0),
                scale: w / 1280.0,
                image: Arc::new(image),
                windows,
            };
            let session = picker::Session {
                displays: 2,
                mode: match view {
                    "scroll" => picker::Mode::Scroll,
                    "record" => picker::Mode::Video,
                    "words" => picker::Mode::Text,
                    _ => picker::Mode::Picture,
                },
                words: vec![(view == "words").then(|| {
                    let image = display.image.clone();
                    std::thread::spawn(move || glaze_app::ocr::recognize(&image)).join().unwrap().unwrap_or_default()
                })],
                markup: matches!(view, "markup" | "sketch"),
                color,
                ..Default::default()
            };
            let at = (color || view == "words").then_some(((w * 0.4) as i32, (h * 0.4) as i32));
            let mut picker = picker::Picker::new(
                Rc::new(RefCell::new(session)),
                0,
                Rc::new(display),
                at,
            );
            if view == "sketch" {
                let region = glaze_app::glaze_ui::Rect::new(
                    (w * 0.12).round(),
                    (h * 0.14).round(),
                    (w * 0.76).round(),
                    (h * 0.68).round(),
                );
                picker.choose(picker::Choice::Area(0, region));
                picker.sketching(sketch::Sketch::seed_fixture);
            }
            Ok(picker)
        })
        }
        Some("progress" | "manual" | "denied") => glaze_app::main(Process::Capture, options(scroll::Strip::SIZE), |args, _| {
            let mut strip = scroll::Strip::default();
            if args.iter().any(|s| s == "denied") {
                strip.error = Some("Can’t scroll an administrator or protected window.".into());
            } else {
                let image = open(args.last().map_or("", String::as_str))?;
                strip.progress = Some(scroll::Progress::new(&image, 3742, args.iter().any(|s| s == "manual")));
            }
            Ok(strip)
        }),
        Some("recording") => glaze_app::main(Process::Capture, options(record::Pill::SIZE), |args, _| {
            let mut p = record::Pill::new(glaze_config::RecordingConfig::default());
            p.label = "00:24".into();
            p.running = true;
            if args.last().is_some_and(|state| state == "paused") {
                p.pause();
            }
            p.live.sound.set(70, None);
            p.hear();
            Ok(p)
        }),
        Some("dictate") => glaze_app::main(Process::Capture, options(dictate::Pill::SIZE), |args, _| {
            Ok(dictate::Pill::fixture(args.last().map_or("", String::as_str)))
        }),
        Some(view @ ("board" | "board-convert" | "board-pinned")) => {
            glaze_app::main(Process::Capture, options((1280.0, 720.0)), |args, _| {
                let bg = args
                    .last()
                    .filter(|s| !s.starts_with("--") && *s != view)
                    .and_then(|p| open(p).ok());
                Ok(board::BoardFixture::new(view, bg))
            })
        }
        Some("capture-ext") => glaze_app::main(Process::Capture, options((1280.0, 720.0)), |_, _| {
            Ok(capture_ext::CaptureExtFixture::default())
        }),
        Some("pin") => glaze_app::main(Process::Capture, options((556., 329.)), |args, _| {
            Ok(pin::Pin::new(Arc::new(open(args.last().map_or("", String::as_str))?)))
        }),
        Some("card" | "text" | "codes" | "qr" | "limit") => glaze_app::main(Process::Capture, options(card::SIZE), |args, _| {
            let image = open(args.last().map_or("", String::as_str))?;
            let mut card = card::Card::new(Some(session::small(&image, 2.0)));
            card.saved = Some("Screenshot.png".into());
            card.limit = args.iter().any(|s| s == "limit").then_some(20_000);
            if args.iter().any(|s| s == "codes" || s == "qr") {
                card.codes = std::thread::spawn(move || codes::read(&image)).join().unwrap_or_default();
                card.show_codes = args.iter().any(|s| s == "codes");
                card.say("Copied and saved");
            } else if args.iter().any(|s| s == "text") {
                match std::thread::spawn(move || glaze_app::ocr::read(&image)).join().unwrap() {
                    Ok(words) => {
                        card.read(&words);
                    }
                    Err(e) => card.say(e.to_string()),
                }
            } else {
                card.say("Copied and saved");
            }
            card.show();
            Ok(card)
        }),
        _ if std::env::args().any(|s| matches!(s.as_str(), "--fixture" | "--snap" | "--script" | "--tree")) => {
            ExitCode::FAILURE
        }
        _ if std::env::args().any(|s| s == "--dictate") => dictate::main(),
        _ if std::env::args().nth(1).is_some_and(|s| s == "--write-down") => match std::env::args_os().nth(2) {
            Some(file) => dictate::write_down(file.into()),
            None => ExitCode::FAILURE,
        },
        _ => session::main(),
    }
}
