//! The appbar APIs put the answer in a block owned by the first Shell_TrayWnd.
//! Give Explorer its own block and return just the edge and rectangle.

use super::{BAR_TIMEOUT, CLASS, Relay, process_of};
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_MAPPED, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, VirtualQuery,
};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

/// The wire APPBARDATA uses 32 bits for the window and 64 for lParam.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(super) struct Packet {
    about: [u32; 10],
    request: u32,
    pad: u32,
    block: u64,
    receiver: u32,
    reserved: u32,
}

fn returns_area(request: u32) -> bool {
    matches!(request, ABM_QUERYPOS | ABM_SETPOS | ABM_GETTASKBARPOS)
}

/// In-process SHAppBarMessage can pass a raw pointer. Never accept one from
/// WM_COPYDATA. Our own strips can ask Explorer directly in that case.
pub(crate) fn appbar(request: u32, data: &mut APPBARDATA) -> usize {
    if crate::desktop::active() {
        return super::edges::request(request, data);
    }
    if unsafe { FindWindowW(CLASS, None) }
        .ok()
        .is_none_or(|window| process_of(window) != std::process::id())
    {
        return unsafe { SHAppBarMessage(request, data) };
    }
    direct(request, data)
}

fn direct(request: u32, data: &mut APPBARDATA) -> usize {
    let relay = Relay::default();
    let area = data.rc;
    let mut packet = Packet {
        request,
        about: [
            40,
            data.hWnd.0 as u32,
            data.uCallbackMessage,
            data.uEdge,
            area.left as u32,
            area.top as u32,
            area.right as u32,
            area.bottom as u32,
            data.lParam.0 as u32,
            (data.lParam.0 as u64 >> 32) as u32,
        ],
        ..Default::default()
    };
    let reply = packet.ask(&relay, WPARAM(0));
    if reply.0 != 0 && returns_area(request) {
        data.uEdge = packet.about[3];
        data.rc = RECT {
            left: packet.about[4] as i32,
            top: packet.about[5] as i32,
            right: packet.about[6] as i32,
            bottom: packet.about[7] as i32,
        };
    }
    reply.0 as usize
}

impl Packet {
    pub(super) fn reply(mut self, relay: &Relay, w: WPARAM) -> Option<LRESULT> {
        if !returns_area(self.request) {
            if crate::desktop::active() && self.about[0] == 40 {
                return Some(self.local());
            }
            return None;
        }
        let source = HANDLE(self.block as usize as *mut _);
        let receiver = self.receiver;
        // A cross-process SHAllocShared token fits in 32 bits. It is opaque,
        // not a kernel handle that GetHandleInformation could check.
        if receiver != std::process::id()
            || self.about[0] != 40
            || self.block > u32::MAX as u64
            || source.is_invalid()
        {
            return Some(LRESULT(0));
        }
        let answer = if crate::desktop::active() {
            self.local()
        } else {
            self.ask(relay, w)
        };
        if answer.0 != 0 {
            unsafe {
                let write = SHLockShared(source, receiver);
                if write.is_null() {
                    return Some(LRESULT(0));
                }
                let mut region = MEMORY_BASIC_INFORMATION::default();
                let mut valid = VirtualQuery(
                    Some(write),
                    &mut region,
                    size_of::<MEMORY_BASIC_INFORMATION>(),
                ) != 0
                    && region.State == MEM_COMMIT
                    && region.Type == MEM_MAPPED
                    && region.Protect == PAGE_READWRITE
                    && (write as usize - region.BaseAddress as usize) + 40 <= region.RegionSize;
                if valid {
                    let write = write.cast::<u32>();
                    valid = write.read_unaligned() == 40;
                    if valid {
                        write
                            .add(3)
                            .cast::<[u32; 5]>()
                            .write_unaligned(self.about[3..8].try_into().unwrap());
                    }
                }
                let _ = SHUnlockShared(write);
                if !valid {
                    return Some(LRESULT(0));
                }
            }
        }
        Some(answer)
    }

    fn local(&mut self) -> LRESULT {
        let [
            _,
            window,
            callback,
            edge,
            left,
            top,
            right,
            bottom,
            low,
            high,
        ] = self.about;
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: HWND(window as usize as _),
            uCallbackMessage: callback,
            uEdge: edge,
            rc: RECT {
                left: left as i32,
                top: top as i32,
                right: right as i32,
                bottom: bottom as i32,
            },
            lParam: LPARAM((u64::from(low) | (u64::from(high) << 32)) as isize),
        };
        let answer = super::edges::request(self.request, &mut data);
        let rect = data.rc;
        self.about[3..8].copy_from_slice(&[
            data.uEdge,
            rect.left as u32,
            rect.top as u32,
            rect.right as u32,
            rect.bottom as u32,
        ]);
        LRESULT(answer as isize)
    }

    fn send(&mut self, relay: &Relay, w: WPARAM) -> LRESULT {
        let data = COPYDATASTRUCT {
            dwData: 0,
            cbData: size_of::<Packet>() as u32,
            lpData: (&raw mut *self).cast(),
        };
        relay
            .send(w, LPARAM((&raw const data) as isize), BAR_TIMEOUT)
            .unwrap_or_default()
    }

    fn ask(&mut self, relay: &Relay, w: WPARAM) -> LRESULT {
        if !returns_area(self.request) {
            return self.send(relay, w);
        }
        let Some(window) = relay.explorer() else {
            return LRESULT(0);
        };
        let explorer = process_of(window);
        if explorer == 0 {
            return LRESULT(0);
        }
        unsafe {
            let other = SHAllocShared(Some(self.about.as_ptr().cast()), 40, explorer);
            if other.is_invalid() {
                return LRESULT(0);
            }
            self.receiver = explorer;
            self.block = other.0 as usize as u64;
            let mut answer = self.send(relay, w);
            if answer.0 != 0 {
                let read = SHLockShared(other, explorer).cast::<[u32; 10]>();
                if read.is_null() {
                    answer = LRESULT(0);
                } else {
                    self.about = read.read_unaligned();
                    let _ = SHUnlockShared(read.cast());
                }
            }
            let _ = SHFreeShared(other, explorer);
            answer
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};

    #[test]
    fn an_in_process_pointer_cannot_be_submitted_as_a_mapping_handle() {
        let mut packet = Packet {
            request: ABM_QUERYPOS,
            block: 1 << 40,
            receiver: std::process::id(),
            ..Default::default()
        };
        packet.about[0] = 40;
        assert_eq!(packet.reply(&Relay::default(), WPARAM(0)), Some(LRESULT(0)));
    }

    #[test]
    #[ignore = "reads the position of the real Explorer taskbar, without replacing it"]
    fn a_position_reaches_our_own_strip_and_a_second_process() {
        const CHILD: &str = "TSUTA_TEST_SHARED_POSITION";
        let mut packet = Packet {
            request: ABM_GETTASKBARPOS,
            ..Default::default()
        };
        packet.about[0] = 40;
        if std::env::var_os(CHILD).is_some() {
            let _pixels = crate::monitors::TruePixels::new();
            let mut about = APPBARDATA {
                cbSize: size_of::<APPBARDATA>() as u32,
                ..Default::default()
            };
            assert_ne!(direct(ABM_GETTASKBARPOS, &mut about), 0);
            let reference =
                super::super::super::bounds(crate::explorer::taskbar().unwrap().0 as isize)
                    .unwrap();
            assert_eq!(crate::Rect::from(about.rc), reference);
            let mut bytes = [0; 8];
            std::io::stdin().read_exact(&mut bytes).unwrap();
            packet.block = u64::from_le_bytes(bytes);
            packet.receiver = std::process::id();
            let handle = HANDLE(packet.block as usize as *mut _);
            let reply = packet.reply(&Relay::default(), WPARAM(0));
            assert_eq!(reply, Some(LRESULT(1)));
            let received = unsafe {
                let read = SHLockShared(handle, packet.receiver);
                assert!(!read.is_null());
                let result = read.cast::<[u32; 10]>().read_unaligned();
                let _ = SHUnlockShared(read);
                let _ = SHFreeShared(handle, packet.receiver);
                result
            };
            assert_eq!(received[3], about.uEdge);
            assert_eq!(
                received[4..8],
                [about.rc.left, about.rc.top, about.rc.right, about.rc.bottom].map(|v| v as u32)
            );
            return;
        }
        let mut child = Command::new(std::env::current_exe().unwrap())
            .env(CHILD, "1")
            .args(["--ignored", "--exact", "system::tray::host::appbar::tests::a_position_reaches_our_own_strip_and_a_second_process"])
            .stdin(Stdio::piped())
            .spawn().unwrap();
        let handle = unsafe { SHAllocShared(Some(packet.about.as_ptr().cast()), 40, child.id()) };
        assert!(!handle.is_invalid());
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&(handle.0 as u64).to_le_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }
}
