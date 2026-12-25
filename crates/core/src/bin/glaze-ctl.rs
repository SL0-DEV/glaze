//! `glaze-ctl`: local JSON control CLI for desktop agents managing Glaze configuration.
//!
//! Console binary (no `windows_subsystem = "windows"`), local-only, preview-by-default.

#![recursion_limit = "512"]

#[path = "../agent/mod.rs"]
mod agent;

use std::process::ExitCode;

fn main() -> ExitCode {
    glaze_telemetry::init(glaze_telemetry::Process::Ctl);
    // Displays and windows are told in their real pixels.
    glaze_desktop::enable_dpi_awareness();
    agent::cli::run_from_env()
}
