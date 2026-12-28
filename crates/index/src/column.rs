//! Columns of numbers that can begin in the saved file.
//!
//! What the file holds is mapped for reading. It takes no memory of its own, and Windows may drop it and read it again.
//! A page that changes becomes a private copy, and new values follow right behind in memory that is taken bit by bit.
//! So a column is one piece for its readers, grows without being copied, and never holds much more than it needs.

use std::{
    alloc::{Layout, handle_alloc_error},
    ffi::c_void,
    fs::File,
    marker::PhantomData,
    ops::Deref,
    os::windows::io::AsRawHandle,
    ptr::NonNull,
    sync::Arc,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::Memory::*,
    },
    core::PCWSTR,
};

pub(crate) const PAGE: usize = 4096;
/// Addresses set aside for a column. They cost nothing until something is written there.
const ROOM: usize = 1 << 28;
/// Memory is taken in steps of at least this.
const STEP: usize = 1 << 14;

/// Numbers without padding whose every pattern of bits is valid.
pub(crate) trait Plain: Copy + PartialEq {}
impl Plain for u8 {}
impl Plain for u32 {}
impl Plain for u64 {}

pub(crate) struct Column<T: Plain> {
    start: NonNull<T>,
    len: usize,
    /// Bytes of addresses, nothing before the first value.
    room: usize,
    /// Bytes that begin in the file, whole pages.
    mapped: usize,
    /// Bytes of memory behind them.
    taken: usize,
    /// Mapped pages that became private, a bit for each.
    own: Vec<u64>,
    /// Another file can take the place of this one. Windows empties a file without a handle, and pages that are
    /// still to be read would come back as zeros.
    _file: Option<Arc<File>>,
    kind: PhantomData<T>,
}

unsafe impl<T: Plain> Send for Column<T> {}
unsafe impl<T: Plain> Sync for Column<T> {}

impl<T: Plain> Default for Column<T> {
    fn default() -> Self {
        Column {
            start: NonNull::dangling(),
            len: 0,
            room: 0,
            mapped: 0,
            taken: 0,
            own: Vec::new(),
            _file: None,
            kind: PhantomData,
        }
    }
}

impl<T: Plain> Deref for Column<T> {
    type Target = [T];

    #[inline]
    fn deref(&self) -> &[T] {
        unsafe { std::slice::from_raw_parts(self.start.as_ptr(), self.len) }
    }
}

impl<T: Plain> Drop for Column<T> {
    fn drop(&mut self) {
        if self.room == 0 {
            return;
        }
        let start: *mut c_void = self.start.as_ptr().cast();
        unsafe {
            if self.mapped > 0 {
                let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: start });
            }
            let _ = VirtualFree(start.byte_add(self.mapped), 0, MEM_RELEASE);
        }
    }
}

fn pages(bytes: usize) -> usize {
    bytes.next_multiple_of(PAGE)
}

impl<T: Plain> Column<T> {
    pub fn filled(count: usize, value: T) -> Column<T> {
        let mut column = Column::<T>::with_room(pages(count.max(1) * size_of::<T>()));
        column.reach(count);
        // Every byte up to the length has memory now.
        for at in 0..count {
            unsafe { column.start.as_ptr().add(at).write(value) };
        }
        column.len = count;
        column
    }

    /// Reads a column where a file cannot be mapped.
    pub fn read(count: usize, read: impl FnOnce(&mut [u8]) -> Option<()>) -> Option<Column<T>> {
        let bytes = count * size_of::<T>();
        let mut column = Column::<T>::with_room(pages(bytes * 2).max(ROOM));
        column.reach(count);
        // Fresh memory is zero, which is a value of every kind.
        read(unsafe { std::slice::from_raw_parts_mut(column.start.as_ptr().cast(), bytes) })?;
        column.len = count;
        Some(column)
    }

    /// Values that lie in the file from a whole page on.
    fn mapped(section: &Section, offset: u64, count: usize) -> Option<Column<T>> {
        let mapped = pages(count * size_of::<T>());
        if mapped == 0 {
            return Some(Column::default());
        }
        let room = pages(mapped * 2).max(ROOM);
        let none = PAGE_NOACCESS.0;
        unsafe {
            let how = MEM_RESERVE | MEM_RESERVE_PLACEHOLDER;
            let start = NonNull::new(VirtualAlloc2(None, None, room, how, none, None))?;
            let base = start.as_ptr();
            let keep = VIRTUAL_FREE_TYPE(MEM_RELEASE.0 | MEM_PRESERVE_PLACEHOLDER.0);
            let behind = base.byte_add(mapped);
            if VirtualFree(base, mapped, keep).is_err() {
                let _ = VirtualFree(base, 0, MEM_RELEASE);
                return None;
            }
            let how = MEM_REPLACE_PLACEHOLDER;
            let view = MapViewOfFile3(
                section.handle,
                None,
                Some(base),
                offset,
                mapped,
                how,
                PAGE_READONLY.0,
                None,
            );
            let how = MEM_RESERVE | MEM_REPLACE_PLACEHOLDER;
            let rest = VirtualAlloc2(None, Some(behind), room - mapped, how, none, None);
            if view.Value.is_null() || rest.is_null() {
                if view.Value.is_null() {
                    let _ = VirtualFree(base, 0, MEM_RELEASE);
                } else {
                    let _ = UnmapViewOfFile(view);
                }
                let _ = VirtualFree(behind, 0, MEM_RELEASE);
                return None;
            }
            Some(Column {
                start: start.cast(),
                len: count,
                room,
                mapped,
                taken: 0,
                own: vec![0; (mapped / PAGE).div_ceil(64)],
                _file: Some(section.file.clone()),
                kind: PhantomData,
            })
        }
    }

    fn with_room(room: usize) -> Column<T> {
        let start = unsafe { VirtualAlloc(None, room, MEM_RESERVE, PAGE_NOACCESS) };
        let Some(start) = NonNull::new(start) else {
            no_memory(room);
        };
        let mut column = Column::default();
        (column.start, column.room) = (start.cast(), room);
        column
    }

    /// Has memory for so many values.
    fn reach(&mut self, count: usize) {
        let bytes = count * size_of::<T>();
        if bytes <= self.mapped + self.taken {
            return;
        }
        if bytes > self.room {
            let mut larger = Column::with_room(pages(bytes * 2).max(ROOM));
            larger.extend(self);
            *self = larger;
            return self.reach(count);
        }
        let step = (self.taken / 32).max(STEP);
        let end = pages(bytes + step).min(self.room);
        let more = end - self.mapped - self.taken;
        let taken = unsafe {
            let start = self.start.as_ptr().byte_add(self.mapped + self.taken);
            VirtualAlloc(Some(start.cast()), more, MEM_COMMIT, PAGE_READWRITE)
        };
        if taken.is_null() {
            no_memory(more);
        }
        self.taken += more;
    }

    /// Makes mapped pages private before something is written there.
    fn own(&mut self, from: usize, to: usize) {
        let (from, to) = (
            from * size_of::<T>(),
            (to * size_of::<T>()).min(self.mapped),
        );
        if from >= to {
            return;
        }
        for page in from / PAGE..to.div_ceil(PAGE) {
            if self.own[page / 64] >> (page % 64) & 1 == 1 {
                continue;
            }
            let mut before = PAGE_PROTECTION_FLAGS::default();
            let start = unsafe { self.start.as_ptr().byte_add(page * PAGE) };
            if unsafe { VirtualProtect(start.cast(), PAGE, PAGE_WRITECOPY, &mut before) }.is_err() {
                no_memory(PAGE);
            }
            self.own[page / 64] |= 1 << (page % 64);
        }
    }

    #[inline]
    pub fn set(&mut self, at: usize, value: T) {
        if self[at] != value {
            if at * size_of::<T>() < self.mapped {
                self.own(at, at + 1);
            }
            unsafe { self.start.as_ptr().add(at).write(value) };
        }
    }

    pub fn push(&mut self, value: T) {
        self.extend(&[value]);
    }

    pub fn extend(&mut self, values: &[T]) {
        let end = self.len + values.len();
        self.reach(end);
        if self.len * size_of::<T>() < self.mapped {
            self.own(self.len, end);
        }
        unsafe {
            let place = self.start.as_ptr().add(self.len);
            place.copy_from_nonoverlapping(values.as_ptr(), values.len());
        }
        self.len = end;
    }

    pub fn truncate(&mut self, len: usize) {
        self.len = self.len.min(len);
    }

    /// Bytes of memory that belong to nobody else.
    pub fn private(&self) -> usize {
        let pages: u32 = self.own.iter().map(|pages| pages.count_ones()).sum();
        pages as usize * PAGE + self.taken
    }

    /// Lets Windows have the memory that only repeats the file. It comes back with the next look.
    pub fn let_rest(&self) {
        if self.mapped > 0 {
            // The way to say so is to unlock what is not locked, which is why it is answered with an error.
            let _ = unsafe { VirtualUnlock(self.start.as_ptr().cast(), self.mapped) };
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.start.as_ptr().cast(), size_of_val(&self[..])) }
    }
}

fn no_memory(bytes: usize) -> ! {
    handle_alloc_error(Layout::array::<u8>(bytes).unwrap_or(Layout::new::<u8>()))
}

/// The front part of a file, ready to be mapped. The columns keep it open.
pub(crate) struct Section {
    handle: HANDLE,
    file: Arc<File>,
}

impl Section {
    pub fn new(file: &File, end: u64) -> Option<Section> {
        let file = Arc::new(file.try_clone().ok()?);
        let (high, low) = ((end >> 32) as u32, end as u32);
        let own = HANDLE(file.as_raw_handle());
        let handle =
            unsafe { CreateFileMappingW(own, None, PAGE_READONLY, high, low, PCWSTR::null()) };
        let handle = handle.ok()?;
        Some(Section { handle, file })
    }

    pub fn column<T: Plain>(&self, offset: u64, count: usize) -> Option<Column<T>> {
        Column::mapped(self, offset, count)
    }
}

impl Drop for Section {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    #[test]
    fn a_column_grows_behind_the_file_and_leaves_it_alone() {
        let folder = Folder::new("column");
        let path = folder.path().join("numbers");
        let numbers: Vec<u32> = (0..5000).collect();
        let bytes: Vec<u8> = numbers
            .iter()
            .flat_map(|number| number.to_le_bytes())
            .collect();
        let whole = [vec![9; PAGE], bytes.clone(), vec![0; PAGE]].concat();
        std::fs::write(&path, &whole).expect("a file");
        let file = File::open(&path).expect("the file");
        let end = (PAGE + pages(bytes.len())) as u64;
        let section = Section::new(&file, end).expect("a section");
        let mut column = section.column::<u32>(PAGE as u64, 5000).expect("a column");
        drop((section, file));
        assert_eq!((&column[..], column.private()), (&numbers[..], 0));
        column.set(1500, 1500);
        assert_eq!(column.private(), 0);
        column.set(1500, 7);
        assert_eq!(
            (column[1499], column[1500], column.private()),
            (1499, 7, PAGE)
        );
        for number in 5000..90_000 {
            column.push(number);
        }
        assert_eq!(
            (column.len(), column[4999], column[5000], column[89_999]),
            (90_000, 4999, 5000, 89_999)
        );
        assert!(column.private() < 90_000 * 4);
        column.let_rest();
        assert_eq!((column[1500], column[3000]), (7, 3000));
        // Another file can take its place, and the column stays what it was.
        std::fs::write(folder.path().join("other"), "other").expect("a file");
        std::fs::rename(folder.path().join("other"), &path).expect("the place is free");
        assert_eq!((column[10], column[80_000]), (10, 80_000));
    }

    #[test]
    fn pages_nobody_has_read_yet_outlive_a_replaced_file() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_NO_BUFFERING;
        const COUNT: u32 = 1 << 20;
        let folder = Folder::new("replaced");
        let path = folder.path().join("numbers");
        let bytes: Vec<u8> = (1..=COUNT).flat_map(u32::to_le_bytes).collect();
        std::fs::write(&path, &bytes).expect("a file");
        let mut open = File::options();
        open.read(true).write(true);
        open.open(&path)
            .expect("the file")
            .sync_all()
            .expect("a written file");
        // Windows drops what it still remembers of the file, as after hours of rest.
        drop(open.custom_flags(FILE_FLAG_NO_BUFFERING.0).open(&path));
        let file = File::open(&path).expect("the file");
        let section = Section::new(&file, bytes.len() as u64).expect("a section");
        let column = section.column::<u32>(0, COUNT as usize).expect("a column");
        drop((section, file));
        std::fs::write(folder.path().join("other"), "other").expect("a file");
        std::fs::rename(folder.path().join("other"), &path).expect("the place is free");
        let wrong = column
            .iter()
            .zip(1..=COUNT)
            .filter(|(value, number)| *value != number);
        assert_eq!(wrong.count(), 0);
    }

    #[test]
    fn a_column_without_a_file() {
        let mut column = Column::filled(3, 5u64);
        column.extend(&[6; 2000]);
        column.truncate(4);
        column.push(1);
        assert_eq!(column[..], [5, 5, 5, 6, 1]);
        let read = Column::<u8>::read(3, |bytes| {
            bytes.copy_from_slice(&[1, 2, 3]);
            Some(())
        });
        assert_eq!(read.map(|column| column.to_vec()), Some(vec![1, 2, 3]));
        assert!(Column::<u8>::default().is_empty());
    }
}
