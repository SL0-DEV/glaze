//! One-call snapshot of every process: `NtQuerySystemInformation(SystemProcessInformation)`.
//! Reads CPU times, parents and priorities without opening a single process handle.

use std::collections::HashMap;

use anyhow::{Result, bail};
use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows::Win32::Foundation::{FILETIME, NTSTATUS, STATUS_INFO_LENGTH_MISMATCH};
use windows::Win32::System::Threading::GetSystemTimes;

use super::policy::{Key, Proc};

/// The leading fields of `SYSTEM_PROCESS_INFORMATION` (x64), stable since NT 4.
/// `winternl.h` documents the same layout with the times and parent PID as `Reserved`.
#[repr(C)]
#[allow(dead_code, reason = "layout only; most fields are never read")]
struct RawProcess {
    next_entry_offset: u32,
    number_of_threads: u32,
    working_set_private_size: i64,
    hard_fault_count: u32,
    number_of_threads_high_watermark: u32,
    cycle_time: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    image_name_length: u16,
    image_name_maximum_length: u16,
    image_name_buffer: *const u16,
    base_priority: i32,
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
    handle_count: u32,
    session_id: u32,
}

/// Total CPU time per process, with names/parents, kept between ticks to compute deltas.
pub struct Snapshot {
    pub procs: Vec<Proc>,
    /// CPU time (100 ns) since each process started.
    pub totals: HashMap<Key, u64>,
}

impl Snapshot {
    /// `previous` turns totals into per-interval `cpu` deltas. A process that is new since then
    /// used all of its time in the interval: a build runs hundreds of short ones.
    pub fn take(buffer: &mut Vec<u8>, previous: Option<&Snapshot>) -> Result<Self> {
        query(buffer)?;
        let mut procs = Vec::new();
        let mut totals = HashMap::new();
        let mut offset = 0usize;
        loop {
            if offset + size_of::<RawProcess>() > buffer.len() {
                bail!("process snapshot truncated");
            }
            // SAFETY: bounds checked above; the kernel wrote a chain of entries into `buffer`.
            let raw = unsafe {
                buffer
                    .as_ptr()
                    .add(offset)
                    .cast::<RawProcess>()
                    .read_unaligned()
            };
            let name = if raw.image_name_buffer.is_null() {
                String::new()
            } else {
                // SAFETY: the name points into `buffer`, `image_name_length` bytes long.
                let units = unsafe {
                    std::slice::from_raw_parts(
                        raw.image_name_buffer,
                        usize::from(raw.image_name_length) / 2,
                    )
                };
                String::from_utf16_lossy(units).to_lowercase()
            };
            let key = Key {
                pid: raw.unique_process_id as u32,
                created: raw.create_time,
            };
            let total = (raw.user_time + raw.kernel_time).max(0) as u64;
            let cpu = previous.map_or(0, |previous| {
                total.saturating_sub(previous.totals.get(&key).copied().unwrap_or(0))
            });
            totals.insert(key, total);
            procs.push(Proc {
                key,
                parent: raw.inherited_from_unique_process_id as u32,
                session: raw.session_id,
                base_priority: raw.base_priority,
                name,
                cpu,
            });
            if raw.next_entry_offset == 0 {
                break;
            }
            offset += raw.next_entry_offset as usize;
        }
        Ok(Self { procs, totals })
    }
}

fn query(buffer: &mut Vec<u8>) -> Result<()> {
    if buffer.len() < 256 * 1024 {
        buffer.resize(256 * 1024, 0);
    }
    for _ in 0..8 {
        let mut needed = 0u32;
        // SAFETY: writable buffer of the stated length; `needed` receives the required size.
        let status: NTSTATUS = unsafe {
            NtQuerySystemInformation(
                SystemProcessInformation,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut needed,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH {
            // Processes start between calls: leave headroom.
            buffer.resize(needed as usize + 64 * 1024, 0);
            continue;
        }
        if status.is_err() {
            bail!("NtQuerySystemInformation failed: {:#x}", status.0);
        }
        return Ok(());
    }
    bail!("process snapshot kept growing")
}

/// Idle and busy (kernel + user − idle) time across all processors, in 100 ns units.
#[derive(Debug, Clone, Copy)]
pub struct SystemTimes {
    idle: u64,
    total: u64,
}

impl SystemTimes {
    pub fn zero() -> Self {
        Self { idle: 0, total: 0 }
    }

    pub fn now() -> Result<Self> {
        let (mut idle, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        // SAFETY: writable out parameters.
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user))? };
        let value = |t: FILETIME| u64::from(t.dwLowDateTime) | (u64::from(t.dwHighDateTime) << 32);
        // Kernel time includes idle time.
        Ok(Self {
            idle: value(idle),
            total: value(kernel) + value(user),
        })
    }

    /// Busy share of all processors since `earlier`, 0..=1.
    pub fn busy_since(&self, earlier: &Self) -> f64 {
        let total = self.total.saturating_sub(earlier.total);
        if total == 0 {
            return 0.0;
        }
        let idle = self.idle.saturating_sub(earlier.idle).min(total);
        1.0 - idle as f64 / total as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_matches_winternl() {
        // winternl.h: ImageName at 56, BasePriority 72, UniqueProcessId 80, SessionId 100.
        assert_eq!(std::mem::offset_of!(RawProcess, image_name_length), 56);
        assert_eq!(std::mem::offset_of!(RawProcess, base_priority), 72);
        assert_eq!(std::mem::offset_of!(RawProcess, unique_process_id), 80);
        assert_eq!(std::mem::offset_of!(RawProcess, session_id), 100);
    }

    #[test]
    fn snapshot_finds_this_process_with_its_parent_and_counts_cpu() {
        let mut buffer = Vec::new();
        let first = Snapshot::take(&mut buffer, None).unwrap();
        let me = std::process::id();
        let mine = first.procs.iter().find(|p| p.key.pid == me).unwrap();
        assert!(mine.name.ends_with(".exe"));
        assert_eq!(mine.cpu, 0);
        let parent = first.procs.iter().find(|p| p.key.pid == mine.parent);
        assert!(parent.is_some_and(|p| p.key.created <= mine.key.created));
        // Burn a little CPU, then the delta for this process is positive.
        let start = std::time::Instant::now();
        let mut x = 0u64;
        while start.elapsed().as_millis() < 50 {
            x = std::hint::black_box(x.wrapping_add(1));
        }
        let second = Snapshot::take(&mut buffer, Some(&first)).unwrap();
        assert!(second.procs.iter().any(|p| p.key.pid == me && p.cpu > 0));
    }
}
