//! Plain HTTPS downloads.

use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use windows::Win32::Networking::WinHttp::*;
use windows::core::{Error, HSTRING, PCWSTR, w};

struct Handle(*mut std::ffi::c_void);

impl Handle {
    fn new(raw: *mut std::ffi::c_void) -> Result<Self> {
        ensure!(!raw.is_null(), said(Error::from_thread()));
        Ok(Self(raw))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: each owned handle is closed once.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// What went wrong, in words for a person.
fn said(error: Error) -> anyhow::Error {
    match error.code().0 as u32 & 0xffff {
        ERROR_WINHTTP_NAME_NOT_RESOLVED | ERROR_WINHTTP_CANNOT_CONNECT => {
            anyhow::anyhow!("There is no internet connection")
        }
        ERROR_WINHTTP_TIMEOUT | ERROR_WINHTTP_CONNECTION_ERROR => {
            anyhow::anyhow!("The connection was lost")
        }
        _ => anyhow::Error::new(error).context("The download failed"),
    }
}

/// A file to download, as it was when it was tried here.
#[derive(Clone, Copy)]
pub struct Part {
    pub host: &'static str,
    pub path: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

/// Downloads `part` to `file`, going on where an earlier try ended, and checks it.
pub fn fetch(part: &Part, file: &Path, tell: &mut dyn FnMut(u64) -> bool) -> Result<()> {
    let (mut hash, mut got) = (Sha256::new(), 0);
    let mut out = File::options().read(true).write(true).create(true).truncate(false).open(file)?;
    let mut piece = vec![0; 1 << 20];
    if out.metadata()?.len() > part.bytes {
        out.set_len(0)?;
    }
    loop {
        let read = out.read(&mut piece)?;
        if read == 0 {
            break;
        }
        hash.update(&piece[..read]);
        got += read as u64;
    }
    if got < part.bytes {
        get(part.host, part.path, got, &mut |piece| {
            got += piece.len() as u64;
            ensure!(got <= part.bytes, "The download is larger than expected");
            hash.update(piece);
            out.write_all(piece)?;
            ensure!(tell(got), "Stopped");
            Ok(())
        })?;
        out.flush()?;
    }
    drop(out);
    ensure!(got == part.bytes, "The download is incomplete");
    if format!("{:x}", hash.finalize()) != part.sha256 {
        let _ = fs::remove_file(file);
        bail!("The download is damaged");
    }
    Ok(())
}

/// Hands the body of `https://{host}{path}` to `sink`, piece by piece, without its first `from`
/// bytes.
pub fn get(host: &str, path: &str, from: u64, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let (host, path) = (HSTRING::from(host), HSTRING::from(path));
    // SAFETY: synchronous requests; the strings, the buffer and the handles outlive the calls.
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("glaze/1"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            None,
            None,
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 10_000, 20_000).map_err(said)?;
        let connection = Handle::new(WinHttpConnect(
            session.0,
            PCWSTR(host.as_ptr()),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        ))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            PCWSTR(path.as_ptr()),
            None,
            None,
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let range: Vec<u16> = format!("Range: bytes={from}-").encode_utf16().collect();
        WinHttpSendRequest(request.0, (from > 0).then_some(&range[..]), None, 0, 0, 0).map_err(said)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(said)?;
        let (mut status, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            None,
            Some((&raw mut status).cast()),
            &mut size,
            std::ptr::null_mut(),
        )
        .context("The download failed")?;
        // One that sends all of it again anyway has its beginning left out here.
        let mut skip = match status {
            200 => from,
            206 if from > 0 => 0,
            _ => bail!("The server answered {status}"),
        };
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0;
            WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            )
            .map_err(said)?;
            if read == 0 {
                return Ok(());
            }
            let known = skip.min(read.into());
            skip -= known;
            if known < read.into() {
                sink(&buffer[known as usize..read as usize])?;
            }
        }
    }
}
