//! Boot-session ephemeral storage token and cleanup for Transparency Board.
//!
//! Transparency Board keeps the user's boards across open/close cycles for the duration of the
//! current Windows session without holding RAM or a background process. The session token lives
//! in a volatile registry key (`REG_OPTION_VOLATILE`) under `HKCU\Software\Glaze\BoardSession`:
//! Windows stores it only in kernel memory and drops it automatically on shutdown, restart or
//! sign-out. On shutdown (`WM_ENDSESSION`) we delete the temporary files immediately; after an
//! unexpected power loss, the missing volatile token causes startup cleanup to purge any stale
//! files on the next boot.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Performance::QueryPerformanceCounter;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_OPTION_VOLATILE,
    REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::core::{PCWSTR, w};

const PARENT_KEY: PCWSTR = w!(r"Software\Glaze");
const SESSION_KEY: PCWSTR = w!(r"Software\Glaze\BoardSession");
const TOKEN_VALUE: PCWSTR = w!("Token");

static COUNTER: AtomicU64 = AtomicU64::new(1);

struct RegKey(HKEY);

impl Drop for RegKey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: owns the HKEY returned by RegOpenKeyExW / RegCreateKeyExW.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

/// `%LOCALAPPDATA%\glaze\board-session`: where compact vector board snapshots live until shutdown.
pub fn session_dir() -> Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(local).join("glaze").join("board-session"))
}

/// File name for a boot session's board snapshot inside [`session_dir`].
pub fn session_file_name(token: &str) -> String {
    format!("boards-{token}.json")
}

/// Whether `token` is a safe hexadecimal boot-session token (no path separators or wildcards).
pub fn is_valid_token(token: &str) -> bool {
    (16..=64).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Reads the active boot-session token without creating it. Returns `None` on a fresh boot before
/// any board has been saved.
pub fn current_token() -> Option<String> {
    read_token_at(SESSION_KEY)
}

/// Returns the active boot-session token, creating the volatile registry key with a fresh token
/// if none exists yet for this Windows session.
pub fn ensure_token() -> Result<String> {
    ensure_token_at(PARENT_KEY, SESSION_KEY)
}

/// Deletes any stale board session files from previous boots inside [`session_dir`], keeping only
/// the file belonging to the current volatile boot-session token (if any).
pub fn purge_stale() -> Result<usize> {
    let dir = session_dir()?;
    let active = current_token();
    purge_stale_in(&dir, active.as_deref())
}

/// Deletes every temporary board session file inside [`session_dir`] and removes the volatile
/// session key. Called on Windows shutdown/logoff (`WM_ENDSESSION`) and `--clear-session`.
pub fn clear_all() -> Result<usize> {
    let dir = session_dir()?;
    let removed = clear_all_in(&dir)?;
    // SAFETY: removes only our volatile session subkey if it exists; ignoring missing key.
    let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, SESSION_KEY) };
    Ok(removed)
}

/// Deletes all files in `dir` except the snapshot belonging to `active_token`. Removes `dir`
/// when empty and no active token is set.
pub fn purge_stale_in(dir: &Path, active_token: Option<&str>) -> Result<usize> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err).with_context(|| format!("reading {}", dir.display())),
    };
    let keep = active_token
        .filter(|token| is_valid_token(token))
        .map(session_file_name);
    let mut removed = 0usize;
    let mut kept_any = false;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if keep.as_deref().is_some_and(|k| k.eq_ignore_ascii_case(&name_str)) {
            kept_any = true;
            continue;
        }
        let path = entry.path();
        let ok = if path.is_dir() {
            std::fs::remove_dir_all(&path).is_ok()
        } else {
            std::fs::remove_file(&path).is_ok()
        };
        if ok {
            removed += 1;
        }
    }
    if !kept_any && keep.is_none() {
        let _ = std::fs::remove_dir(dir);
    }
    Ok(removed)
}

/// Deletes every file inside `dir` and removes `dir` if empty.
pub fn clear_all_in(dir: &Path) -> Result<usize> {
    purge_stale_in(dir, None)
}

fn read_token_at(subkey: PCWSTR) -> Option<String> {
    let mut key = HKEY::default();
    // SAFETY: read-only open of a fixed HKCU subkey; closed by RegKey drop.
    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey, None, KEY_READ, &mut key) };
    if status != ERROR_SUCCESS {
        return None;
    }
    let key = RegKey(key);
    read_string_value(key.0, TOKEN_VALUE).filter(|t| is_valid_token(t))
}

fn ensure_token_at(parent: PCWSTR, subkey: PCWSTR) -> Result<String> {
    if let Some(existing) = read_token_at(subkey) {
        return Ok(existing);
    }
    // Ensure the non-volatile parent exists first: Windows allows a volatile child under a
    // non-volatile parent, and fails if an intermediate parent is missing.
    let mut parent_key = HKEY::default();
    // SAFETY: creates or opens HKCU\Software\Glaze (non-volatile); closed by RegKey drop.
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            parent,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut parent_key,
            None,
        )
        .ok()
        .context("creating parent Glaze registry key")?;
    }
    let _parent = RegKey(parent_key);

    let mut key = HKEY::default();
    // SAFETY: creates or opens our volatile session key; Windows keeps REG_OPTION_VOLATILE in
    // kernel memory only and drops it automatically on shutdown, restart or sign-out.
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey,
            None,
            None,
            REG_OPTION_VOLATILE,
            KEY_READ | KEY_WRITE,
            None,
            &mut key,
            None,
        )
        .ok()
        .context("creating volatile board session registry key")?;
    }
    let key = RegKey(key);
    if let Some(existing) = read_string_value(key.0, TOKEN_VALUE).filter(|t| is_valid_token(t)) {
        return Ok(existing);
    }
    let token = generate_token();
    write_string_value(key.0, TOKEN_VALUE, &token)?;
    Ok(token)
}

fn read_string_value(key: HKEY, name: PCWSTR) -> Option<String> {
    let mut kind = REG_VALUE_TYPE::default();
    let mut bytes = 0u32;
    // SAFETY: queries required buffer size for a string value on an open key handle.
    let status = unsafe { RegQueryValueExW(key, name, None, Some(&mut kind), None, Some(&mut bytes)) };
    if status != ERROR_SUCCESS || kind != REG_SZ || bytes == 0 || bytes > 1024 {
        return None;
    }
    let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
    let mut read = (buf.len() * 2) as u32;
    // SAFETY: `buf` is writable for `read` bytes and lives across the query.
    let status = unsafe {
        RegQueryValueExW(
            key,
            name,
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr().cast()),
            Some(&mut read),
        )
    };
    if status != ERROR_SUCCESS || kind != REG_SZ {
        return None;
    }
    let units = (read as usize) / 2;
    let slice = &buf[..units.min(buf.len())];
    let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    Some(String::from_utf16_lossy(&slice[..len]))
}

fn write_string_value(key: HKEY, name: PCWSTR, value: &str) -> Result<()> {
    let nul_terminated: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `nul_terminated` is a valid UTF-16 NUL-terminated REG_SZ buffer for its byte length.
    let bytes = unsafe {
        std::slice::from_raw_parts(
            nul_terminated.as_ptr().cast::<u8>(),
            nul_terminated.len() * size_of::<u16>(),
        )
    };
    // SAFETY: writes a REG_SZ value into our open volatile key.
    unsafe { RegSetValueExW(key, name, None, REG_SZ, Some(bytes)) }
        .ok()
        .context("writing volatile board session token")?;
    Ok(())
}

/// Mixes boot tick count, wall clock, high-resolution performance counter, PID and an atomic
/// counter into a 32-hex-char session token with no extra crate dependencies.
fn generate_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0u128, |d| d.as_nanos());
    // SAFETY: plain monotonic system counters with no preconditions.
    let ticks = unsafe { GetTickCount64() };
    let mut qpc = 0i64;
    // SAFETY: writes into a local i64.
    let _ = unsafe { QueryPerformanceCounter(&mut qpc) };
    // SAFETY: read-only process id query.
    let pid = u64::from(unsafe { GetCurrentProcessId() });
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);

    let hi = splitmix64((nanos >> 64) as u64 ^ ticks ^ (pid << 32));
    let lo = splitmix64(nanos as u64 ^ (qpc as u64) ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    format!("{hi:016x}{lo:016x}")
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::HSTRING;

    #[test]
    fn token_validation_and_generation_produce_safe_hex_ids() {
        let a = generate_token();
        let b = generate_token();
        assert_eq!(a.len(), 32);
        assert!(is_valid_token(&a));
        assert!(is_valid_token(&b));
        assert_ne!(a, b);
        assert!(!is_valid_token("short"));
        assert!(!is_valid_token("../escape0123456789"));
        assert!(!is_valid_token("zzzzzzzzzzzzzzzz"));
    }

    #[test]
    fn purge_stale_keeps_only_active_boot_session_and_wipes_previous_boots() {
        let root = std::env::temp_dir().join(format!(
            "glaze-boot-session-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        let old_token = "0123456789abcdef0123456789abcdef";
        let cur_token = "fedcba9876543210fedcba9876543210";
        let old_file = root.join(session_file_name(old_token));
        let cur_file = root.join(session_file_name(cur_token));
        let tmp_file = root.join("boards.json.tmp");
        std::fs::write(&old_file, "{}").unwrap();
        std::fs::write(&cur_file, "{}").unwrap();
        std::fs::write(&tmp_file, "{}").unwrap();

        let removed = purge_stale_in(&root, Some(cur_token)).unwrap();
        assert_eq!(removed, 2);
        assert!(!old_file.exists());
        assert!(!tmp_file.exists());
        assert!(cur_file.exists());

        // Simulating a reboot (no active volatile token): everything is purged and dir removed.
        let removed_after_boot = purge_stale_in(&root, None).unwrap();
        assert_eq!(removed_after_boot, 1);
        assert!(!cur_file.exists());
        assert!(!root.exists());
    }

    #[test]
    fn volatile_registry_key_persists_within_session_and_can_be_deleted() {
        let parent = HSTRING::from(r"Software\Glaze\tests");
        let subkey = HSTRING::from(format!(
            r"Software\Glaze\tests\board-session-{}",
            std::process::id()
        ));
        struct Cleanup(HSTRING);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                // SAFETY: deletes only this test's isolated volatile subkey.
                let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, &self.0) };
            }
        }
        let _cleanup = Cleanup(subkey.clone());

        assert_eq!(read_token_at(PCWSTR(subkey.as_ptr())), None);
        let first = ensure_token_at(PCWSTR(parent.as_ptr()), PCWSTR(subkey.as_ptr())).unwrap();
        assert!(is_valid_token(&first));
        let second = ensure_token_at(PCWSTR(parent.as_ptr()), PCWSTR(subkey.as_ptr())).unwrap();
        assert_eq!(first, second, "same boot session must keep the same token");
        assert_eq!(read_token_at(PCWSTR(subkey.as_ptr())), Some(first));
    }
}
