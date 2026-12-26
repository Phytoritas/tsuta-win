//! Native dialogs keep keyboard navigation, screen readers and the current input method.
use super::{Context, tr};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Controls::Dialogs::*;
use windows::Win32::UI::Controls::EM_SETLIMITTEXT;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, PWSTR};

impl Context {
    pub fn confirm(&self, title: &str, body: &str) -> bool {
        unsafe {
            MessageBoxW(Some(self.hwnd), &HSTRING::from(body), &HSTRING::from(title), MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING)
                == IDYES
        }
    }

    pub fn notice(&self, title: &str, body: &str) {
        unsafe {
            MessageBoxW(Some(self.hwnd), &HSTRING::from(body), &HSTRING::from(title), MB_OK | MB_ICONINFORMATION);
        }
    }

    pub fn prompt(&self, title: &str, initial: &str, multiline: bool) -> Option<String> {
        let height = if multiline { 126 } else { 16 };
        let common = (WS_CHILD | WS_VISIBLE | WS_TABSTOP).0;
        let mut words = Vec::<u16>::new();
        let flags = (WS_CAPTION | WS_POPUP | WS_SYSMENU).0 | (DS_CENTER | DS_SETFONT | DS_MODALFRAME) as u32;
        words.extend([flags as u16, (flags >> 16) as u16, 0, 0, 3, 0, 0, 260, height + 43, 0, 0]);
        words.extend(title.encode_utf16().chain([0, 9]));
        words.extend("Segoe UI".encode_utf16().chain([0]));
        let mut item = |style: u32, x, y, width, height, id, class, caption: &str| {
            if !words.len().is_multiple_of(2) {
                words.push(0);
            }
            let flags = common | style;
            words.extend([flags as u16, (flags >> 16) as u16, 0, 0, x, y, width, height, id, 0xffff, class]);
            words.extend(caption.encode_utf16().chain([0, 0]));
        };
        let edit =
            if multiline { (ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL) as u32 | WS_VSCROLL.0 } else { ES_AUTOHSCROLL as u32 };
        item(WS_BORDER.0 | edit, 8, 8, 244, height, INPUT as u16, 0x81, "");
        item(BS_DEFPUSHBUTTON as u32, 144, height + 18, 52, 17, 1, 0x80, tr("확인", "OK"));
        item(0, 200, height + 18, 52, 17, 2, 0x80, tr("취소", "Cancel"));
        // The variable-length Windows template is word packed but must start on a DWORD.
        words.push(0);
        let template: Vec<u32> = words.as_chunks::<2>().0.iter().map(|p| u32::from(p[0]) | (u32::from(p[1]) << 16)).collect();
        let mut text = initial.to_owned();
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None).ok()?.0);
            let result = DialogBoxIndirectParamW(
                Some(instance),
                template.as_ptr().cast(),
                Some(self.hwnd),
                Some(prompt_proc),
                LPARAM((&raw mut text) as isize),
            );
            (result == 1).then_some(text)
        }
    }

    /// Extension without a dot, or an empty string for all files.
    pub fn open_file(&self, extension: &str) -> Option<PathBuf> {
        self.pick(extension, None)
    }

    pub fn save_file(&self, extension: &str, initial_name: &str) -> Option<PathBuf> {
        self.pick(extension, Some(initial_name))
    }

    fn pick(&self, extension: &str, name: Option<&str>) -> Option<PathBuf> {
        let mut file = vec![0_u16; 32768];
        if let Some(name) = name {
            for (to, from) in file[..32767].iter_mut().zip(name.encode_utf16()) {
                *to = from;
            }
        }
        let ext = extension.trim_start_matches('.');
        let mut filter = String::new();
        if !ext.is_empty() {
            filter.push_str(&format!("*.{ext}\0*.{ext}\0"));
        }
        filter.push_str(tr("모든 파일\0*.*\0\0", "All files\0*.*\0\0"));
        let filter: Vec<_> = filter.encode_utf16().collect();
        let extension = HSTRING::from(ext);
        let mut params = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: self.hwnd,
            lpstrFilter: PCWSTR(filter.as_ptr()),
            lpstrDefExt: PCWSTR(extension.as_ptr()),
            lpstrFile: PWSTR(file.as_mut_ptr()),
            nMaxFile: file.len() as u32,
            Flags: OFN_EXPLORER
                | OFN_NOCHANGEDIR
                | OFN_PATHMUSTEXIST
                | if name.is_some() { OFN_OVERWRITEPROMPT } else { OFN_FILEMUSTEXIST },
            ..Default::default()
        };
        let ok = unsafe { if name.is_some() { GetSaveFileNameW(&mut params) } else { GetOpenFileNameW(&mut params) } };
        ok.as_bool().then(|| PathBuf::from(OsString::from_wide(&file[..file.iter().position(|n| *n == 0).unwrap_or(file.len())])))
    }

    pub fn menu(&self, entries: &[(u64, &str)]) -> Option<u64> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            let mut point = POINT::default();
            let _ = GetCursorPos(&mut point);
            for (index, (_, label)) in entries.iter().enumerate() {
                let flags = if label.is_empty() { MF_SEPARATOR } else { MF_STRING };
                let _ = AppendMenuW(menu, flags, index + 1, &HSTRING::from(*label));
            }
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, point.x, point.y, None, self.hwnd, None);
            let _ = DestroyMenu(menu);
            entries.get((chosen.0 as usize).checked_sub(1)?).map(|entry| entry.0)
        }
    }

    pub fn copy(&self, text: &str) {
        self.copy_text(text);
    }

    pub fn copy_text(&self, text: &str) -> bool {
        let text: Vec<_> = text.encode_utf16().chain([0]).collect();
        unsafe {
            let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2) else { return false };
            let to = GlobalLock(memory).cast::<u16>();
            if !to.is_null() {
                std::ptr::copy_nonoverlapping(text.as_ptr(), to, text.len());
                let _ = GlobalUnlock(memory);
                if OpenClipboard(Some(self.hwnd)).is_ok() {
                    let set = EmptyClipboard().and_then(|()| SetClipboardData(CF_UNICODETEXT.0.into(), Some(HANDLE(memory.0))));
                    let _ = CloseClipboard();
                    if set.is_ok() {
                        return true;
                    }
                }
            }
            let _ = GlobalFree(Some(memory));
            false
        }
    }

    pub fn paste(&self) -> Option<String> {
        unsafe {
            OpenClipboard(Some(self.hwnd)).ok()?;
            let text = GetClipboardData(CF_UNICODETEXT.0.into()).ok().and_then(|data| {
                let memory = HGLOBAL(data.0);
                let size = GlobalSize(memory) / 2;
                let from = GlobalLock(memory).cast::<u16>();
                if from.is_null() {
                    return None;
                }
                let units = std::slice::from_raw_parts(from, size);
                let text = String::from_utf16_lossy(&units[..units.iter().position(|u| *u == 0).unwrap_or(size)]);
                let _ = GlobalUnlock(memory);
                Some(text)
            });
            let _ = CloseClipboard();
            text
        }
    }
}

const INPUT: i32 = 10;

unsafe extern "system" fn prompt_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    unsafe {
        match msg {
            WM_INITDIALOG => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, lp.0);
                if let Ok(edit) = GetDlgItem(Some(hwnd), INPUT) {
                    SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(0)), None);
                    let text = &*(lp.0 as *const String);
                    let _ = SetWindowTextW(edit, &HSTRING::from(text.as_str()));
                }
                1
            }
            WM_COMMAND if matches!(wp.0 & 0xffff, 1 | 2) => {
                let ok = wp.0 & 0xffff == 1;
                if ok && let Ok(edit) = GetDlgItem(Some(hwnd), INPUT) {
                    let mut letters = vec![0; GetWindowTextLengthW(edit).max(0) as usize + 1];
                    let count = GetWindowTextW(edit, &mut letters);
                    let text = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut String;
                    if !text.is_null() {
                        *text = String::from_utf16_lossy(&letters[..count as usize]);
                    }
                }
                let _ = EndDialog(hwnd, isize::from(ok));
                1
            }
            _ => 0,
        }
    }
}
