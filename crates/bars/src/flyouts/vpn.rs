//! Windows phone books only. RAS owns authentication, including any sign-in windows.
use anyhow::{Context, Result, bail, ensure};
use windows::{
    Win32::{Foundation::{ERROR_INVALID_HANDLE, HWND}, NetworkManagement::Rras::*},
    core::{GUID, HSTRING},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// Of every account on this PC.
    pub shared: bool,
    pub connected: bool,
    /// Whether this account may connect and disconnect it.
    pub can_change: bool,
}

struct Entry {
    profile: Profile,
    book: String,
    active: Option<HRASCONN>,
}

// Both enumerations can grow between the size query and the read.
fn array<T: Copy>(first: T, mut fill: impl FnMut(*mut T, &mut u32, &mut u32) -> u32) -> Result<Vec<T>> {
    let mut rows = vec![first];
    for _ in 0..3 {
        let mut bytes = size_of_val(rows.as_slice()) as u32;
        let mut count = 0;
        match fill(rows.as_mut_ptr(), &mut bytes, &mut count) {
            0 if count as usize <= rows.len() => {
                rows.truncate(count as usize);
                return Ok(rows);
            }
            ERROR_BUFFER_TOO_SMALL => rows.resize((bytes as usize).div_ceil(size_of::<T>()).max(1), first),
            code => bail!("Windows couldn’t list VPN connections (error {code})."),
        }
    }
    bail!("The VPN list changed. Refresh and try again.")
}

fn own_connection(shared: bool, flags: u32) -> bool {
    flags & RASCF_OwnerMatch != 0 || (!shared && flags & (RASCF_AllUsers | RASCF_OwnerKnown) == 0)
}

fn entries() -> Result<Vec<Entry>> {
    let names = array(RASENTRYNAMEW { dwSize: size_of::<RASENTRYNAMEW>() as u32, ..Default::default() },
        // SAFETY: array provides aligned storage with the byte count RAS receives.
        |rows, bytes, count| unsafe { RasEnumEntriesW(None, None, Some(rows), bytes, count) })?;
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let active = array(RASCONNW { dwSize: size_of::<RASCONNW>() as u32, ..Default::default() },
        // SAFETY: same contract as RasEnumEntries.
        |rows, bytes, count| unsafe { RasEnumConnectionsW(Some(rows), bytes, count) })?;
    let mut out = Vec::new();
    for item in names {
        let book = wide(&item.szPhonebookPath);
        let name = wide(&item.szEntryName);
        let first = RASENTRYW { dwSize: size_of::<RASENTRYW>() as u32, ..Default::default() };
        let props = array(first, |buffer, bytes, count| {
            *count = 1;
            // SAFETY: RASENTRY can have variable length data following the fixed entry.
            // The full buffer stays aligned and only the first record is read.
            unsafe {
                RasGetEntryPropertiesW(&HSTRING::from(&book), &HSTRING::from(&name), Some(buffer), bytes, None, None)
            }
        })?;
        let props = &props[0];
        if props.dwType != RASET_Vpn || props.guidId == GUID::zeroed() {
            continue;
        }
        let shared = item.dwFlags & REN_AllUsers != 0;
        let mut matches = active.iter().filter(|c| c.guidEntry == props.guidId);
        let connection = matches.next();
        let can_change = matches.next().is_none() && connection.is_none_or(|c| {
            own_connection(shared, c.dwFlags)
        });
        let profile = Profile {
            id: format!("vpn/{:?}", props.guidId), name, shared, connected: connection.is_some(), can_change,
        };
        out.push(Entry { profile, book, active: connection.map(|c| c.hrasconn) });
    }
    Ok(out)
}

/// The VPN connections set up in Windows.
pub fn read() -> Result<Vec<Profile>> {
    Ok(entries()?.into_iter().map(|e| e.profile).collect())
}

impl Profile {
    pub fn label(&self) -> String {
        if self.shared { format!("{} (all users)", self.name) } else { self.name.clone() }
    }
}

/// Connects or disconnects `shown`. Windows asks for a sign-in it doesn't have in a window of its own,
/// over `owner`. Returns when that is done.
pub fn change(shown: &Profile, connect: bool, owner: HWND) -> Result<()> {
    let mut found = entries()?.into_iter().filter(|e| e.profile.id == shown.id);
    let entry = found.next().context("This VPN no longer exists.")?;
    ensure!(found.next().is_none() && entry.profile.name == shown.name && entry.profile.can_change,
        "Review this connection in Windows.");
    if entry.profile.connected == connect {
        return Ok(());
    }
    if let Some(handle) = entry.active {
        // SAFETY: only the current user's freshly matched RAS connection. Hang-up is asynchronous.
        let code = unsafe { RasHangUpW(handle) };
        ensure!(code == 0, "Windows couldn’t disconnect the VPN (error {code}).");
        let mut status = RASCONNSTATUSW { dwSize: size_of::<RASCONNSTATUSW>() as u32, ..Default::default() };
        for _ in 0..50 {
            // SAFETY: RAS reports an invalid handle when it has finished disconnecting.
            if unsafe { RasGetConnectStatusW(handle, &mut status) } == ERROR_INVALID_HANDLE.0 {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        bail!("Windows is still disconnecting. Refresh to check the VPN.");
    }
    let mut info = RASDIALDLG { dwSize: size_of::<RASDIALDLG>() as u32, hwndOwner: owner, ..Default::default() };
    // SAFETY: the system dialog runs synchronously with strings read back from Windows.
    let ok = unsafe { RasDialDlgW(&HSTRING::from(entry.book), &HSTRING::from(entry.profile.name), None, &mut info) };
    let error = info.dwError;
    if !ok.as_bool() {
        ensure!(error != 0, "VPN connection cancelled.");
        bail!("Windows couldn’t connect the VPN (error {error}).");
    }
    Ok(())
}

fn wide(text: &[u16]) -> String {
    String::from_utf16_lossy(&text[..text.iter().position(|&c| c == 0).unwrap_or(text.len())])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_or_other_users_connections_need_an_owner_match() {
        assert!(own_connection(false, 0));
        assert!(!own_connection(false, RASCF_OwnerKnown));
        assert!(!own_connection(true, 0));
        assert!(!own_connection(false, RASCF_AllUsers));
        assert!(own_connection(true, RASCF_AllUsers | RASCF_OwnerKnown | RASCF_OwnerMatch));
    }
}
