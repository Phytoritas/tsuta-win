//! Change the DACL alone. Ownership and the audit ACL are not part of this edit.
use super::key::{Path, ROOTS, bad_name};
use crate::admin::{Result, msg};
use crate::frame::tr;
use std::path::Path as FilePath;
use windows::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::{READ_CONTROL, WRITE_DAC},
    System::{Registry::*, Threading::*},
};
use windows::core::{BOOL, HSTRING, Owned, PCWSTR, PWSTR};

pub fn read(path: &Path) -> Result<String> {
    let key = path.open(REG_SAM_FLAGS(READ_CONTROL.0))?;
    let mut size = 0;
    let status = unsafe { RegGetKeySecurity(*key.0, DACL_SECURITY_INFORMATION, None, &mut size) };
    if status != ERROR_INSUFFICIENT_BUFFER {
        status.ok().map_err(msg)?;
    }
    let mut bytes = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    let descriptor = PSECURITY_DESCRIPTOR(bytes.as_mut_ptr().cast());
    let mut text = PWSTR::null();
    unsafe {
        RegGetKeySecurity(*key.0, DACL_SECURITY_INFORMATION, Some(descriptor), &mut size).ok().map_err(msg)?;
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut text,
            None,
        )
        .map_err(msg)?;
        let _memory = Owned::new(HLOCAL(text.0.cast()));
        text.to_string().map_err(msg)
    }
}

pub fn write(path: &Path, text: &str) -> Result<()> {
    if text.contains('\0') || !text.starts_with("D:") {
        return Err(tr("D:로 시작하는 사용 권한을 입력해 주세요", "Enter a DACL beginning with D:").into());
    }
    let key = path.open(REG_SAM_FLAGS(WRITE_DAC.0))?;
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(text), SDDL_REVISION_1, &mut descriptor, None)
            .map_err(msg)?;
        let _memory = Owned::new(HLOCAL(descriptor.0));
        let (mut present, mut defaulted) = (BOOL::default(), BOOL::default());
        let mut acl = std::ptr::null_mut();
        GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted).map_err(msg)?;
        if !present.as_bool() || acl.is_null() {
            return Err(tr("액세스 목록이 없어요", "A non-null access list is required").into());
        }
        let (mut control, mut revision) = (0, 0);
        GetSecurityDescriptorControl(descriptor, &mut control, &mut revision).map_err(msg)?;
        let inheritance = if control & SE_DACL_PROTECTED.0 != 0 {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
        RegSetKeySecurity(*key.0, DACL_SECURITY_INFORMATION | inheritance, descriptor).ok().map_err(msg)
    }
}

struct Impersonation;
impl Drop for Impersonation {
    fn drop(&mut self) {
        unsafe {
            let _ = RevertToSelf();
        }
    }
}

/// Called on a dedicated worker, never changing the process token or asking for elevation.
pub fn hive(path: &Path, file: Option<&FilePath>) -> Result<()> {
    if !matches!(path.root, 2 | 3) || path.sub.is_empty() || path.sub.contains('\\') {
        return Err(bad_name());
    }
    unsafe {
        ImpersonateSelf(SecurityImpersonation).map_err(msg)?;
        let _restore = Impersonation;
        let mut token = Owned::default();
        OpenThreadToken(GetCurrentThread(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, true, &mut *token).map_err(msg)?;
        for name in [SE_BACKUP_NAME, SE_RESTORE_NAME] {
            let mut state = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
            LookupPrivilegeValueW(PCWSTR::null(), name, &mut state.Privileges[0].Luid).map_err(msg)?;
            state.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
            AdjustTokenPrivileges(*token, false, Some(&state), 0, None, None).map_err(msg)?;
            GetLastError().ok().map_err(msg)?;
        }
        let root = ROOTS[path.root].2;
        let name = HSTRING::from(&path.sub);
        match file {
            Some(file) => RegLoadKeyW(root, &name, &HSTRING::from(file.as_os_str())),
            None => RegUnLoadKeyW(root, &name),
        }
        .ok()
        .map_err(msg)
    }
}
