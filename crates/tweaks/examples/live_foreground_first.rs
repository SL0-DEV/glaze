//! Runs the foreground-first governor on this thread and prints how many processes it has
//! lowered whenever that changes. Never sends input or changes focus.
//!
//! ```text
//! cargo run -p glaze-tweaks --example live_foreground_first -- <seconds> [exempt.exe,...] [only.exe,...]
//! ```
//!
//! With a third list, only those programs are ever lowered: use it on a machine other work
//! shares, so a test never slows anyone else's processes.

use std::time::{Duration, Instant};

use anyhow::Result;
use glaze_tweaks::foreground_first::ForegroundFirst;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    TranslateMessage,
};

struct Print;

impl log::Log for Print {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        println!("{}", record.args());
    }
    fn flush(&self) {}
}

fn main() -> Result<()> {
    log::set_logger(&Print).map(|()| log::set_max_level(log::LevelFilter::Info)).ok();
    let mut args = std::env::args().skip(1);
    let seconds: u64 = args.next().map_or(Ok(30), |s| s.parse())?;
    let mut list = || {
        args.next().map(|list| {
            list.split(',')
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
    };
    let exempt = list().unwrap_or_default();
    let only = list();
    let first = ForegroundFirst::start_scoped(exempt, only)?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut shown = usize::MAX;
    let mut front = None;
    while Instant::now() < deadline {
        // SAFETY: this thread owns its queue; bounded wait.
        unsafe {
            MsgWaitForMultipleObjects(None, false, 250, QS_ALLINPUT);
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if first.foreground() != front {
            front = first.foreground();
            println!("foreground {front:?}");
        }
        if first.lowered() != shown {
            shown = first.lowered();
            println!(
                "{:>6.1}s lowered={shown}",
                (deadline - Instant::now()).as_secs_f64()
            );
        }
    }
    drop(first);
    println!("stopped: everything restored");
    Ok(())
}
