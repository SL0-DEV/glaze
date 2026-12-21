//! Publishes the wallpaper engine's authoritative playback state to Studio via a
//! pagefile-backed named shared-memory section (`Local\glaze.wallpaper.status.v1`).
//!
//! No disk or network I/O, no hot-path writes (cached per state transition), lock-free single
//! 64-bit atomic updates, and zero staleness across restarts (PID-tagged + kernel teardown on
//! process exit + explicit `STOPPED` write on drop).

use std::sync::atomic::{AtomicU64, Ordering};

use glaze_desktop::hold::{
    StatusFlags, WALLPAPER_STATUS_HEADER, WALLPAPER_STATUS_NAME, WallpaperStatus,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    PAGE_READWRITE, UnmapViewOfFile,
};
use windows::core::HSTRING;

#[repr(C)]
struct Shared {
    header: AtomicU64,
    payload: AtomicU64,
}

/// Owns the named shared-memory section and writes only when the engine's status changes.
pub struct StatusPublisher {
    mapping: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    pid: u32,
    last: Option<WallpaperStatus>,
}

impl StatusPublisher {
    /// Opens or creates the default session-local status section. Logs and returns `None` on
    /// failure so status telemetry never prevents the wallpaper from running.
    pub fn new() -> Option<Self> {
        Self::open(WALLPAPER_STATUS_NAME, std::process::id())
            .inspect_err(|e| log::warn!("wallpaper status channel unavailable: {e}"))
            .ok()
    }

    fn open(name: &str, pid: u32) -> windows::core::Result<Self> {
        let wide = HSTRING::from(name);
        // SAFETY: pagefile-backed section sized to `Shared`, zero-initialized by the OS on
        // creation and aligned to page boundaries; unmapped and closed on drop.
        unsafe {
            let mapping = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                size_of::<Shared>() as u32,
                &wide,
            )?;
            let view = MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, size_of::<Shared>());
            if view.Value.is_null() {
                let err = windows::core::Error::from_thread();
                let _ = CloseHandle(mapping);
                return Err(err);
            }
            let publisher = Self {
                mapping,
                view,
                pid,
                last: None,
            };
            let initial = WallpaperStatus {
                pid,
                ..Default::default()
            };
            let shared = publisher.shared();
            shared.payload.store(initial.encode(), Ordering::Release);
            shared
                .header
                .store(WALLPAPER_STATUS_HEADER, Ordering::Release);
            Ok(publisher)
        }
    }

    fn shared(&self) -> &Shared {
        // SAFETY: `self.view` maps `size_of::<Shared>()` bytes of page-aligned atomics and
        // stays mapped until `Drop`.
        unsafe { &*self.view.Value.cast::<Shared>() }
    }

    /// Publishes `status` only when it differs from the last published state.
    pub fn publish(&mut self, mut status: WallpaperStatus) {
        status.pid = self.pid;
        if self.last == Some(status) {
            return;
        }
        self.shared()
            .payload
            .store(status.encode(), Ordering::Release);
        self.last = Some(status);
    }
}

impl Drop for StatusPublisher {
    fn drop(&mut self) {
        let stopped = WallpaperStatus {
            pid: self.pid,
            flags: StatusFlags::STOPPED,
            ..Default::default()
        };
        self.shared()
            .payload
            .store(stopped.encode(), Ordering::Release);
        // SAFETY: `self.view` and `self.mapping` are exclusively owned and released once.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.mapping);
        }
    }
}

#[cfg(test)]
mod tests {
    use glaze_desktop::hold::{HoldReasons, Reason};
    use windows::Win32::System::Memory::{FILE_MAP_READ, OpenFileMappingW};

    use super::*;

    fn read_named(name: &str) -> Option<WallpaperStatus> {
        let wide = HSTRING::from(name);
        // SAFETY: read-only mapping of `Shared` closed before returning.
        unsafe {
            let mapping = OpenFileMappingW(FILE_MAP_READ.0, false, &wide).ok()?;
            let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, size_of::<Shared>());
            let status = if view.Value.is_null() {
                None
            } else {
                let shared = &*view.Value.cast::<Shared>();
                let valid = shared.header.load(Ordering::Acquire) == WALLPAPER_STATUS_HEADER;
                let raw = shared.payload.load(Ordering::Acquire);
                valid.then(|| WallpaperStatus::decode(raw)).flatten()
            };
            if !view.Value.is_null() {
                let _ = UnmapViewOfFile(view);
            }
            let _ = CloseHandle(mapping);
            status
        }
    }

    #[test]
    fn publisher_caches_state_updates_atomically_and_marks_stopped_on_drop() {
        let name = format!("Local\\glaze.wallpaper.status.test.{}", std::process::id());
        let mut pub_handle = StatusPublisher::open(&name, 7777).unwrap();

        let playing = WallpaperStatus {
            pid: 0,
            screens_total: 2,
            screens_visible: 2,
            ..Default::default()
        };
        pub_handle.publish(playing);
        assert_eq!(
            read_named(&name),
            Some(WallpaperStatus {
                pid: 7777,
                ..playing
            })
        );

        let paused = WallpaperStatus {
            pid: 0,
            reasons: HoldReasons::default().with(Reason::Game, true),
            flags: StatusFlags::COVERED,
            screens_total: 2,
            screens_visible: 0,
        };
        pub_handle.publish(paused);
        // Repeated identical state is a no-op.
        pub_handle.publish(paused);
        assert_eq!(
            read_named(&name),
            Some(WallpaperStatus {
                pid: 7777,
                ..paused
            })
        );

        // Hold an extra reader handle across drop so we can observe the STOPPED transition.
        let wide = HSTRING::from(name.as_str());
        // SAFETY: read-only test handle closed right after asserting.
        let pin = unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, &wide).unwrap() };
        drop(pub_handle);
        let after_drop = read_named(&name).expect("pinned section still readable");
        assert!(after_drop.is_stopped());
        assert_eq!(after_drop.pid, 7777);
        // SAFETY: closing the test pin releases the last reference so the kernel destroys it.
        unsafe {
            let _ = CloseHandle(pin);
        }
        assert_eq!(read_named(&name), None);
    }
}
