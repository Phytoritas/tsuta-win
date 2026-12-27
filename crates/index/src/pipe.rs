//! Local, per-user pipes. Neither role accepts a token it can act on.

use crate::disk::Owned;
use std::{
    fmt,
    fs::File,
    io::{self, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle},
};
use windows::{
    Win32::{
        Foundation::{ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, LocalFree},
        Security::{Authorization::*, *},
        Storage::FileSystem::*,
        System::{Pipes::*, Threading::*},
    },
    core::{PCWSTR, PWSTR},
};

pub(crate) const SYSTEM: &str = "S-1-5-18";
// CreateFileW also checks FILE_READ_ATTRIBUTES. Generic write would grant
// FILE_CREATE_PIPE_INSTANCE, which belongs to the server alone.
const CLIENT: u32 =
    FILE_READ_DATA.0 | FILE_WRITE_DATA.0 | FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0 | SYNCHRONIZE.0;

#[derive(Debug)]
struct Failure(&'static str, io::Error);

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} failed ({})", self.0, self.1)
    }
}

impl std::error::Error for Failure {}

/// Preserve the original Windows code and give each operation a fixed name.
/// Only these two fields, never an error string or path, may go on the wire.
pub(crate) fn at<E: Into<io::Error>>(name: &'static str) -> impl FnOnce(E) -> io::Error {
    move |error| {
        let error = error.into();
        io::Error::new(error.kind(), Failure(name, error))
    }
}

pub(crate) fn details(error: &io::Error) -> (&'static str, Option<i32>) {
    match error
        .get_ref()
        .and_then(|cause| cause.downcast_ref::<Failure>())
    {
        Some(Failure(name, cause)) => (name, cause.raw_os_error()),
        None => ("reader request", error.raw_os_error()),
    }
}

pub(crate) fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = PWSTR::null();
    unsafe {
        ConvertSidToStringSidW(sid, &mut text)?;
        let result = text.to_string().map_err(|_| invalid());
        LocalFree(Some(HLOCAL(text.0.cast())));
        result
    }
}

pub(crate) fn check_sid(text: &str) -> io::Result<()> {
    let encoded = wide(text);
    let mut sid = PSID::default();
    unsafe {
        ConvertStringSidToSidW(PCWSTR(encoded.as_ptr()), &mut sid)?;
        let normalized = sid_text(sid);
        LocalFree(Some(HLOCAL(sid.0)));
        if normalized? != text {
            return Err(denied());
        }
    }
    Ok(())
}

fn user(token: Owned) -> io::Result<String> {
    // TOKEN_USER followed by the variable length SID, aligned for TOKEN_USER.
    let mut bytes = 0;
    unsafe {
        let _ = GetTokenInformation(token.0, TokenUser, None, 0, &mut bytes);
        if bytes < size_of::<TOKEN_USER>() as u32 {
            return Err(denied());
        }
        let mut data = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(data.as_mut_ptr().cast()),
            bytes,
            &mut bytes,
        )?;
        sid_text((*data.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

pub(crate) fn owner() -> io::Result<String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(at("OpenProcessToken"))?;
    user(Owned(token)).map_err(at("process TokenUser"))
}

fn peer(handle: HANDLE) -> io::Result<String> {
    let mut token = HANDLE::default();
    unsafe {
        ImpersonateNamedPipeClient(handle).map_err(at("ImpersonateNamedPipeClient"))?;
        let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token);
        // Never process another request with an unknown thread token.
        if RevertToSelf().is_err() {
            std::process::abort();
        }
        opened.map_err(at("OpenThreadToken"))?;
    }
    user(Owned(token)).map_err(at("client TokenUser"))
}

fn name(role: &str, sid: &str) -> Vec<u16> {
    wide(&format!(r"\\.\pipe\Tsuta.Win.{role}.1.{sid}"))
}

fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

/// The pipe owner is set explicitly, including on accounts in Administrators.
pub(crate) fn connect(role: &str, server: &str, sid: &str) -> io::Result<File> {
    let name = name(role, sid);
    let raw = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            CLIENT,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            None,
        )
    }
    .map_err(at("CreateFileW pipe"))?;
    let mut file = unsafe { File::from_raw_handle(raw.0) };
    let mut security = PSECURITY_DESCRIPTOR::default();
    let mut owner = PSID::default();
    unsafe {
        GetSecurityInfo(
            handle(&file),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut security),
        )
        .ok()
        .map_err(at("GetSecurityInfo pipe owner"))?;
        let sid = sid_text(owner);
        LocalFree(Some(HLOCAL(security.0)));
        if sid.map_err(at("pipe owner SID"))? != server {
            return Err(at("verify server SID")(denied()));
        }
    }
    file.write_all(&[1]).map_err(at("write pipe version"))?;
    Ok(file)
}

pub(crate) struct Listener {
    file: File,
    sid: String,
}

impl Listener {
    pub fn new(role: &str, server: &str, sid: &str) -> io::Result<Listener> {
        check_sid(sid).map_err(at("validate owner SID"))?;
        // No inherited, network, anonymous or generic-write grant.
        let dacl = wide(&format!(
            "O:{server}D:P(A;;GA;;;{server})(A;;0x{CLIENT:08x};;;{sid})"
        ));
        Self::listen(role, sid, &dacl)
    }

    fn listen(role: &str, sid: &str, dacl: &[u16]) -> io::Result<Listener> {
        let name = name(role, sid);
        let mut security = PSECURITY_DESCRIPTOR::default();
        let file = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(dacl.as_ptr()),
                SDDL_REVISION_1,
                &mut security,
                None,
            )
            .map_err(at("pipe security descriptor"))?;
            let attributes = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: security.0,
                bInheritHandle: false.into(),
            };
            let pipe = CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                1 << 17,
                1 << 14,
                0,
                Some(&attributes),
            );
            let error = io::Error::last_os_error();
            LocalFree(Some(HLOCAL(security.0)));
            if pipe.is_invalid() {
                return Err(at("CreateNamedPipeW")(error));
            }
            File::from_raw_handle(pipe.0)
        };
        Ok(Listener {
            file,
            sid: sid.to_owned(),
        })
    }

    pub fn accept(&mut self, answer: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
        let raw = handle(&self.file);
        if let Err(error) = unsafe { ConnectNamedPipe(raw, None) }
            && error.code() != ERROR_PIPE_CONNECTED.to_hresult()
        {
            let _ = unsafe { DisconnectNamedPipe(raw) };
            return Err(at("ConnectNamedPipe")(error));
        }
        let result = (|| {
            let mut version = [0; 1];
            self.file
                .read_exact(&mut version)
                .map_err(at("read pipe version"))?;
            if version != [1] {
                return Err(at("verify pipe version")(invalid()));
            }
            if peer(raw)? != self.sid {
                return Err(at("verify client SID")(denied()));
            }
            answer(&mut self.file)?;
            unsafe { FlushFileBuffers(raw) }.map_err(at("FlushFileBuffers pipe"))?;
            Ok(())
        })();
        let _ = unsafe { DisconnectNamedPipe(raw) };
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_canonical_sids_and_a_verified_local_reader() {
        let user = owner().unwrap();
        assert!(check_sid("SY").is_err());
        assert!(check_sid(&format!("{user})(A;;GA;;;WD")).is_err());
        let role = format!("Test.{}", std::process::id());
        let mut listener = Listener::new(&role, &user, &user).unwrap();
        let thread = std::thread::spawn(move || {
            listener.accept(|file| file.write_all(&[42])).unwrap();
        });
        let mut file = connect(&role, &user, &user).unwrap();
        let mut answer = [0; 1];
        file.read_exact(&mut answer).unwrap();
        assert_eq!(answer, [42]);
        thread.join().unwrap();
    }

    #[test]
    fn a_client_without_the_server_grant_can_open_but_not_host() {
        let user = owner().unwrap();
        let role = format!("Restricted.{}", std::process::id());
        // Set the owner to our test account, but reserve full access for
        // SYSTEM just as on the installed pipe. A same-user GA hides errors.
        let dacl = wide(&format!(
            "O:{user}D:P(A;;GA;;;SY)(A;;0x{CLIENT:08x};;;{user})"
        ));
        assert_eq!(CLIENT & FILE_CREATE_PIPE_INSTANCE.0, 0);
        let mut listener = Listener::listen(&role, &user, &dacl).unwrap();
        let thread = std::thread::spawn(move || {
            listener.accept(|file| file.write_all(b"MFT1")).unwrap();
        });
        let mut file = connect(&role, &user, &user).unwrap();
        let mut status = [0; 4];
        file.read_exact(&mut status).unwrap();
        assert_eq!(status, *b"MFT1");
        thread.join().unwrap();
    }

    #[test]
    fn a_different_sid_at_either_end_gets_no_reply() {
        let user = owner().unwrap();
        let role = format!("Identity.{}", std::process::id());
        let mut listener = Listener::new(&role, &user, &user).unwrap();
        let wrong = "S-1-0-0";
        assert_eq!(
            details(&connect(&role, wrong, &user).unwrap_err()).0,
            "verify server SID"
        );
        assert!(listener.accept(|_| unreachable!()).is_err());
        let role = format!("Client.{}", std::process::id());
        let mut listener = Listener::new(&role, &user, &user).unwrap();
        listener.sid = wrong.into();
        let _file = connect(&role, &user, &user).unwrap();
        let error = listener.accept(|_| unreachable!()).unwrap_err();
        assert_eq!(details(&error).0, "verify client SID");
    }
}
