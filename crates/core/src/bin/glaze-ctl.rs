//! `glaze-ctl`: local JSON control CLI for desktop agents managing Glaze configuration.
//!
//! Console binary (no `windows_subsystem = "windows"`), local-only, preview-by-default.

#![recursion_limit = "512"]

#[path = "../agent/mod.rs"]
mod agent;

use std::process::ExitCode;

fn main() -> ExitCode {
    agent::cli::run_from_env()
}
