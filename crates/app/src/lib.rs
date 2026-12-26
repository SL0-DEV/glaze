//! What every Glaze app shares: one window host over stillkit's element tree, the person's own
//! look (live), and the few parts all of them use, so an app is only its state and its view.
//!
//! ```ignore
//! struct Notes { window: Window, text: String }
//! impl Model for Notes {
//!     type Message = ();
//!     fn window(&mut self) -> &mut Window { &mut self.window }
//!     fn view(&self) -> El<Self> { parts::page(parts::title_bar(self, "Notes"), text(..)) }
//! }
//! fn main() -> ExitCode {
//!     glaze_app::main(Process::Notes, Options { single: None, title: "Glaze Notes", size: (720.0, 520.0), min: (420, 320) }, |_, _| Ok(..))
//! }
//! ```
//!
//! Work that takes time runs on [`Handle::spawn`] and comes back through [`Model::message`], so
//! the window never waits for a disk, a codec or a process.
//!
//! Every app is also its own test tool, without a window or the desktop:
//! `--snap out.png`, `--tree out.json`, `--script steps.json`, `--size 1100x720`, `--scale 1.5`,
//! `--light` / `--dark`, `--at seconds` and `--reduced`. `--inactive` opens it without focus.

mod aside;
pub mod ask;
pub mod backdrop;
pub mod files;
pub mod drag;
pub mod glass;
mod host;
pub mod icons;
pub mod look;
pub mod marks;
pub mod media;
pub mod native;
pub mod ocr;
mod overlay;
pub mod parts;
pub mod picture;
pub mod pdf;
mod pool;
mod underlay;
pub mod when;
pub mod words;

pub use aside::aside;
pub use glaze_ui;
pub use glaze_telemetry::Process;
pub use host::{Handle, Model, Options, Window, Working, main, overlays};
pub use overlay::{Overlay, Place};
pub use pool::Pool;
pub use stillkit_kit as kit;
pub use underlay::Underlay;

/// Capture's answer to the window that asked for a color (`--color --answer <window>`): wParam is
/// 0x1RRGGBB, or 0 when none was picked.
pub const COLOR_CHOSEN: u32 = 0x8000 + 46;

/// An error in the words an app shows. A message that is a whole sentence already says what to
/// do, so the cause behind it is left out; a shorter one is followed by its cause.
pub fn explain(error: &anyhow::Error) -> String {
    let mut shown = String::new();
    for cause in error.chain() {
        let message = cause.to_string();
        if !shown.is_empty() {
            shown.push_str(": ");
        }
        shown.push_str(&message);
        if message.ends_with(['.', '!', '?']) {
            break;
        }
    }
    shown
}

#[cfg(test)]
#[test]
fn an_error_ends_where_its_sentence_does() {
    let cause = || anyhow::anyhow!("Access is denied. (0x80070005)");
    let sentence = cause().context("Turn the microphone off or allow it.");
    assert_eq!(explain(&sentence), "Turn the microphone off or allow it.");
    assert_eq!(explain(&sentence.context("Recording")), "Recording: Turn the microphone off or allow it.");
    assert_eq!(explain(&cause().context("Could not open a.png")), "Could not open a.png: Access is denied. (0x80070005)");
}
