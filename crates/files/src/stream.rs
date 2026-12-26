//! WIC's filename decoder controls its own sharing mode. A read-only IStream
//! lets us opt into delete sharing and stop a large decode between reads.
use crate::gate::Lease;
use std::{
    ffi::c_void,
    fs::File,
    os::windows::fs::{FileExt, OpenOptionsExt},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::{
    Win32::{Foundation::*, Storage::FileSystem::*, System::Com::*},
    core::{HRESULT, Ref, Result, implement},
};

pub(crate) fn file(path: &Path, flags: u32) -> std::io::Result<File> {
    File::options()
        .read(true)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags(FILE_FLAG_OPEN_NO_RECALL.0 | flags)
        .open(path)
}

#[implement(IStream)]
struct Stream {
    file: Arc<File>,
    len: u64,
    cursor: Mutex<Cursor>,
    cancelled: Arc<AtomicBool>,
}

/// WIC reads some formats a scanline at a time, sometimes from bottom to top.
#[derive(Default)]
struct Cursor {
    offset: u64,
    base: u64,
    block: Vec<u8>,
}

impl Cursor {
    fn read(&mut self, file: &File, len: u64, bytes: &mut [u8]) -> std::io::Result<usize> {
        const BLOCK: u64 = 48 * 1024;
        const SMALL: usize = 8 * 1024;
        if bytes.len() >= SMALL {
            return file.seek_read(bytes, self.offset);
        }
        let end = self.offset + bytes.len() as u64;
        if self.offset < self.base || end > self.base + self.block.len() as u64 {
            // Start with the header only. After that, prefetch in the direction
            // in which the decoder moves, ending the block on a whole scanline.
            let row = bytes.len() as u64;
            let span = if self.block.is_empty() && row <= 512 {
                4096
            } else {
                BLOCK / row * row
            };
            self.base = if self.offset < self.base {
                end.saturating_sub(span)
            } else {
                self.offset
            };
            let size = (len - self.base).min(span);
            self.block.resize(size as usize, 0);
            let got = file
                .seek_read(&mut self.block, self.base)
                .inspect_err(|_| self.block.clear())?;
            self.block.truncate(got);
        }
        let at = (self.offset - self.base) as usize;
        let n = bytes.len().min(self.block.len().saturating_sub(at));
        if n != 0 {
            bytes[..n].copy_from_slice(&self.block[at..at + n]);
        }
        Ok(n)
    }
}

pub(crate) fn open(path: &Path, lease: &Lease) -> Option<IStream> {
    let file = Arc::new(file(path, 0).ok()?);
    let len = file.metadata().ok()?.len();
    Some(
        Stream {
            file,
            len,
            cursor: Mutex::default(),
            cancelled: lease.flag(),
        }
        .into(),
    )
}

impl ISequentialStream_Impl for Stream_Impl {
    fn Read(&self, pv: *mut c_void, cb: u32, n: *mut u32) -> HRESULT {
        if !n.is_null() {
            unsafe {
                n.write(0);
            }
        }
        if cb == 0 {
            return S_OK;
        }
        if pv.is_null() {
            return E_POINTER;
        }
        if self.cancelled.load(Ordering::Acquire) {
            return E_ABORT;
        }
        let Ok(mut cursor) = self.cursor.lock() else {
            return STG_E_READFAULT;
        };
        let count = self.len.saturating_sub(cursor.offset).min(cb as u64) as usize;
        if count == 0 {
            return S_FALSE;
        }
        // The COM caller owns cb writable bytes. Initialize the requested
        // range before making a Rust slice from potentially uninitialized memory.
        let bytes = unsafe {
            let ptr = pv.cast::<u8>();
            ptr.write_bytes(0, count);
            std::slice::from_raw_parts_mut(ptr, count)
        };
        let Ok(done) = cursor.read(&self.file, self.len, bytes) else {
            return STG_E_READFAULT;
        };
        cursor.offset += done as u64;
        if !n.is_null() {
            unsafe {
                n.write(done as u32);
            }
        }
        if done == cb as usize { S_OK } else { S_FALSE }
    }
    fn Write(&self, _: *const c_void, _: u32, _: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}
impl IStream_Impl for Stream_Impl {
    fn Seek(&self, delta: i64, origin: STREAM_SEEK, out: *mut u64) -> Result<()> {
        let mut cursor = self.cursor.lock().map_err(|_| STG_E_SEEKERROR)?;
        let base = match origin {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => cursor.offset,
            STREAM_SEEK_END => self.len,
            _ => return Err(STG_E_INVALIDFUNCTION.into()),
        };
        cursor.offset = base.checked_add_signed(delta).ok_or(STG_E_SEEKERROR)?;
        if !out.is_null() {
            unsafe {
                out.write(cursor.offset);
            }
        }
        Ok(())
    }
    fn Stat(&self, out: *mut STATSTG, _: &STATFLAG) -> Result<()> {
        if out.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            out.write(STATSTG {
                r#type: STGTY_STREAM.0 as u32,
                cbSize: self.len,
                ..Default::default()
            });
        }
        Ok(())
    }
    fn Clone(&self) -> Result<IStream> {
        let offset = self.cursor.lock().map_err(|_| STG_E_SEEKERROR)?.offset;
        Ok(Stream {
            file: self.file.clone(),
            len: self.len,
            cursor: Mutex::new(Cursor {
                offset,
                ..Cursor::default()
            }),
            cancelled: self.cancelled.clone(),
        }
        .into())
    }
    fn SetSize(&self, _: u64) -> Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }
    fn CopyTo(&self, _: Ref<IStream>, _: u64, _: *mut u64, _: *mut u64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Commit(&self, _: &STGC) -> Result<()> {
        Ok(())
    }
    fn Revert(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}
