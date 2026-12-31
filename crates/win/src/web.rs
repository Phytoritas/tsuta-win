//! One answer from a server. The weather and the news of a new version ask here, each on a short thread of its own.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows::Win32::Networking::WinHttp::*;
use windows::core::{HSTRING, PCWSTR, w};

/// All of an answer has to be there by then. Each step has a shorter limit of its own.
const LONGEST: Duration = Duration::from_secs(30);

/// Closes with the last user.
struct Handle(*mut c_void);

impl Handle {
    fn new(made: *mut c_void) -> Option<Handle> {
        (!made.is_null()).then_some(Handle(made))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Asks over HTTPS and waits. None without a complete answer of at most so many bytes. The server learns the same
/// program name from everybody, and what it wants to be remembered goes with the session.
pub(crate) fn get(server: PCWSTR, path: &str, most: usize) -> Option<Vec<u8>> {
    let begun = Instant::now();
    let path = HSTRING::from(path);
    let none = PCWSTR::null();
    unsafe {
        let session = Handle::new(WinHttpOpen(w!("TsutaWin/0.1"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, none, none, 0))?;
        WinHttpSetTimeouts(session.0, 8_000, 8_000, 8_000, 8_000).ok()?;
        let server = Handle::new(WinHttpConnect(session.0, server, INTERNET_DEFAULT_HTTPS_PORT, 0))?;
        let secure = WINHTTP_FLAG_SECURE;
        let request = Handle::new(WinHttpOpenRequest(server.0, w!("GET"), &path, none, none, null(), secure))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(request.0, null_mut()).ok()?;
        if status(&request)? != HTTP_STATUS_OK {
            return None;
        }
        let mut answer = Vec::new();
        let mut piece = [0u8; 8 * 1024];
        loop {
            let mut read = 0;
            WinHttpReadData(request.0, piece.as_mut_ptr().cast(), piece.len() as u32, &mut read).ok()?;
            if read == 0 {
                return Some(answer);
            }
            answer.extend_from_slice(&piece[..read as usize]);
            if answer.len() > most || begun.elapsed() > LONGEST {
                return None;
            }
        }
    }
}

fn status(request: &Handle) -> Option<u32> {
    let (mut code, mut size) = (0u32, size_of::<u32>() as u32);
    let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
    let into = Some((&raw mut code).cast());
    unsafe { WinHttpQueryHeaders(request.0, what, PCWSTR::null(), into, &mut size, null_mut()) }.ok()?;
    Some(code)
}
