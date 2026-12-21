//! Core owns the only write end of a pipe. Clean shutdown sends one byte after
//! journal replay. On a crash Windows closes the pipe even if no destructor runs.
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{ChildStdin, Command, Stdio};

use anyhow::{Context, Result};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

pub struct Guard(ChildStdin);

impl Guard {
    pub fn start(exe: &Path) -> Result<Self> {
        let mut child = Command::new(exe.with_file_name("glaze-guard.exe"))
            .arg("--launch")
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("starting taskbar guard")?;
        Ok(Self(child.stdin.take().context("opening guard pipe")?))
    }

    pub fn disarm(mut self) {
        if let Err(error) = self.0.write_all(&[1]) {
            log::warn!("taskbar guard was unavailable at shutdown: {error}");
        }
    }
}
