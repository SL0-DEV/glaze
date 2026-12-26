//! Last-resort recovery for the Windows taskbar if core and shell both crash.
//! No polling, window hooks or elevated privileges. The guard only reads a private
//! pipe until core stops. An orderly shutdown sends a byte before closing the pipe.

use std::io::{self, Read};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use glaze_bars::taskbar::{JournalLease, Taskbar};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, MUTEX_MODIFY_STATE, OpenMutexW, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE,
    WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
use windows::core::{PCWSTR, w};

const CORE: PCWSTR = w!("Local\\glaze-core");
const SHELL: PCWSTR = w!("Local\\glaze-shell");

fn main() -> Result<()> {
    glaze_telemetry::init(glaze_telemetry::Process::Guard);
    match std::env::args().nth(1).as_deref() {
        Some("--launch") => {
            // Keep recovery independent of core's process tree. The reader inherits
            // the same pipe, so even a crash during startup will deliver EOF.
            Command::new(std::env::current_exe()?)
                .arg("--watch")
                .creation_flags(CREATE_NO_WINDOW.0)
                .stdin(Stdio::inherit())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .context("starting taskbar recovery")?;
        }
        Some("--watch") => {
            if unexpected_exit(io::stdin().lock())? {
                glaze_desktop::init_logging();
                glaze_telemetry::init(glaze_telemetry::Process::Guard);
                if let Err(error) = recover() {
                    log::error!("taskbar recovery: {error:#}");
                    return Err(error);
                }
            }
        }
        _ => bail!("This helper runs with Glaze Core."),
    }
    Ok(())
}

fn unexpected_exit(mut pipe: impl Read) -> io::Result<bool> {
    match pipe.read(&mut [0]) {
        Ok(0) => Ok(true),
        Ok(_) => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(true),
        Err(e) => Err(e),
    }
}

struct MutexHandle(HANDLE);

impl Drop for MutexHandle {
    fn drop(&mut self) {
        // SAFETY: each handle returned by OpenMutexW is closed exactly once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn open_mutex(name: PCWSTR, wait: bool) -> Result<Option<MutexHandle>> {
    // Opening an existing mutex avoids creating a fake instance during a restart.
    let mut access = SYNCHRONIZATION_SYNCHRONIZE;
    if wait {
        access |= MUTEX_MODIFY_STATE;
    }
    // SAFETY: name is a live, null-terminated string for the duration of the call.
    match unsafe { OpenMutexW(access, false, name) } {
        Ok(handle) => Ok(Some(MutexHandle(handle))),
        Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn wait_for_exit(name: PCWSTR, millis: u32) -> Result<bool> {
    let Some(mutex) = open_mutex(name, true)? else {
        return Ok(true);
    };
    // SAFETY: the handle remains live for both the wait and release on this thread.
    match unsafe { WaitForSingleObject(mutex.0, millis) } {
        WAIT_OBJECT_0 | WAIT_ABANDONED => {
            // SAFETY: both statuses transfer ownership to this thread.
            unsafe { ReleaseMutex(mutex.0)? };
            Ok(true)
        }
        WAIT_TIMEOUT => Ok(false),
        status => bail!("taskbar recovery wait failed: {status:?}"),
    }
}

fn recover() -> Result<()> {
    // Core can also close the pipe early after a failed replay. Wait for it to finish
    // shutting down before retrying. A replacement is checked again under the lease.
    // SAFETY: SM_SHUTTINGDOWN is a read-only metric.
    if unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0
        || !wait_for_exit(CORE, 5000)?
        || !wait_for_exit(SHELL, 5000)?
    {
        return Ok(());
    }
    let Some(_lease) = JournalLease::try_acquire(Duration::from_millis(250))? else {
        return Ok(());
    };
    // Recheck under the lease. A replacement core or --restore may have taken over.
    // SAFETY: SM_SHUTTINGDOWN is a read-only metric.
    if unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0
        || open_mutex(CORE, false)?.is_some()
        || open_mutex(SHELL, false)?.is_some()
    {
        return Ok(());
    }
    if Taskbar::native()?.recover_orphaned()? {
        log::warn!("restored the Windows taskbar after core and shell exited");
    }
    glaze_desktop::tiling_recovery::restore_pending();
    // Without Explorer there is no taskbar of Windows' to restore.
    if glaze_tweaks::sign_in::bring_explorer_back()? {
        log::warn!("brought Explorer back after core and shell exited");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::core::HSTRING;

    #[test]
    fn only_a_broken_connection_requests_recovery() {
        assert!(unexpected_exit(io::empty()).unwrap());
        assert!(!unexpected_exit(&[1u8][..]).unwrap());
    }

    #[test]
    fn shell_exit_wait_does_not_create_a_mutex_or_take_over_a_live_shell() {
        let name = format!("Local\\glaze.guard.test.{}", std::process::id());
        let wide = HSTRING::from(&name);
        let raw = PCWSTR(wide.as_ptr());
        assert!(wait_for_exit(raw, 0).unwrap());
        assert!(open_mutex(raw, false).unwrap().is_none());
        let (ready, started) = std::sync::mpsc::channel();
        let (stop, exit) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            // SAFETY: the worker owns a private test mutex until it exits.
            let _mutex =
                MutexHandle(unsafe { CreateMutexW(None, true, &HSTRING::from(name)) }.unwrap());
            ready.send(()).unwrap();
            exit.recv().unwrap();
        });
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(!wait_for_exit(raw, 0).unwrap());
        let inherited = open_mutex(raw, false).unwrap().unwrap();
        stop.send(()).unwrap();
        worker.join().unwrap();
        assert!(wait_for_exit(raw, 1000).unwrap());
        drop(inherited);
        assert!(open_mutex(raw, false).unwrap().is_none());
    }
}
