//! The shell. `glaze-shell.exe` runs it ([`main`]) out of `glaze_apps.dll` (crates/apps), where
//! Studio draws its previews with the same views ([`preview`], plans/native/studio-redesign.md
//! D3): the code is there once, and a preview can never drift from the desktop.

mod agenda;
pub mod apps;
mod awake;
pub mod bars;
mod bitmap;
mod consent;
pub mod cycles;
pub mod desktop_menu;
mod file_picker;
pub mod flyouts;
mod game;
pub mod glass;
pub mod inbox;
pub mod integrations;
pub mod jiggle;
mod kept;
mod landing;
pub mod look;
pub mod overlay_client;
pub mod preview;
pub mod reports;
mod run;
mod shelf;
pub mod studio_pick;
mod tiling;
mod wakes;
mod web;
pub mod widgets;

pub use run::main;
