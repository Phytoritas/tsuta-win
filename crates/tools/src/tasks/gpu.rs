//! GPU Engine v2, counter 1 (Running Time). Query raw 100 ns ticks once for
//! all engines. PDH would format a percentage and a string for each of them.
use std::collections::HashMap;
use windows::Win32::Foundation::{ERROR_NOT_ENOUGH_MEMORY, HANDLE};
use windows::Win32::System::Performance::*;
use windows::core::{GUID, PCWSTR};

#[repr(C)]
struct Request {
    id: PERF_COUNTER_IDENTIFIER,
    name: [u16; 4],
}

#[derive(Default)]
pub(super) struct Graphics {
    query: HANDLE,
    data: Vec<u64>,
    previous: HashMap<Box<[u16]>, (u64, i64)>,
    at: Option<i64>,
}

#[derive(Default)]
pub(super) struct Load {
    pub busiest: f32,
    pub by_pid: HashMap<u32, f32>,
}

impl Graphics {
    pub fn open() -> Option<Self> {
        let mut graphics = Self::default();
        if unsafe { PerfOpenQueryHandle(PCWSTR::null(), &mut graphics.query) } != 0 {
            return None;
        }
        let mut request = Request {
            id: PERF_COUNTER_IDENTIFIER {
                CounterSetGuid: GUID::from_u128(0x978c167d_4764_4d9c_9824_14747351dc81),
                Size: size_of::<Request>() as u32,
                CounterId: 1,
                InstanceId: u32::MAX,
                ..Default::default()
            },
            name: [b'*' as u16, 0, 0, 0],
        };
        let status = unsafe { PerfAddCounters(graphics.query, &raw mut request.id, size_of::<Request>() as u32) };
        (status == 0 && request.id.Status == 0).then_some(graphics)
    }

    pub fn read(&mut self) -> Option<Load> {
        let mut size = 0;
        loop {
            let capacity = size_of_val(&self.data[..]) as u32;
            let buffer = (capacity > 0).then_some(self.data.as_mut_ptr().cast());
            let result = unsafe { PerfQueryCounterData(self.query, buffer, capacity, &mut size) };
            if result == 0 {
                break;
            }
            if result != ERROR_NOT_ENOUGH_MEMORY.0 || size <= capacity {
                return None;
            }
            let len = (size as usize).div_ceil(8).saturating_add(2048).min(u32::MAX as usize / 8);
            if len * 8 < size as usize {
                return None;
            }
            self.data.try_reserve(len - self.data.len()).ok()?;
            self.data.resize(len, 0);
        }
        // The query is aligned to eight bytes, as are all of its sub-blocks.
        let mut data = self.data.get(..(size as usize / 8))?;
        let header = take::<PERF_DATA_HEADER>(&mut data)?;
        let counter = take::<PERF_COUNTER_HEADER>(&mut data)?;
        if header.dwNumCounters != 1 || counter.dwStatus != 0 || counter.dwType != PERF_MULTIPLE_INSTANCES {
            return None;
        }
        let instances = take::<PERF_MULTI_INSTANCES>(&mut data)?.dwInstances;
        let now = header.PerfTimeStamp;
        let last = self.at;
        let ticks = last.filter(|&at| at < now && header.PerfFreq > 0).map(|at| (now - at) as f64 * 1e7 / header.PerfFreq as f64);
        let mut load = Load::default();
        let mut comparable = false;
        let mut totals = HashMap::<&[u16], f32>::new();
        for _ in 0..instances {
            let name_size = take::<PERF_INSTANCE_HEADER>(&mut data)?.Size;
            let name = block(&mut data, name_size)?;
            let value = take::<PERF_COUNTER_DATA>(&mut data)?;
            let raw = block(&mut data, value.dwSize)?;
            if value.dwDataSize != 8 {
                continue;
            }
            let time = *raw.first()?;
            let text = unsafe { std::slice::from_raw_parts(name.as_ptr().cast::<u16>(), name.len() * 4) };
            let key = text.split(|&c| c == 0).next()?;
            let Some((pid, engine)) = identity(key) else { continue };
            let Some(row) = self.previous.get_mut(key) else {
                self.previous.insert(key.into(), (time, now));
                continue;
            };
            let (before, at) = std::mem::replace(row, (time, now));
            if Some(at) == last
                && time >= before
                && let Some(ticks) = ticks
            {
                comparable = true;
                if time == before {
                    continue;
                }
                let share = ((time - before) as f64 / ticks).min(1.) as f32;
                let process = load.by_pid.entry(pid).or_default();
                *process = process.max(share);
                let total = totals.entry(engine).or_default();
                *total += share;
                load.busiest = load.busiest.max(total.min(1.));
            }
        }
        self.previous.retain(|_, (_, stamp)| *stamp == now);
        self.at = Some(now);
        comparable.then_some(load)
    }
}

/// # Safety
/// Every bit pattern with the size of this type must be valid.
unsafe trait Header: Copy {}

// These Windows v2 performance headers contain only numbers.
unsafe impl Header for PERF_DATA_HEADER {}
unsafe impl Header for PERF_COUNTER_HEADER {}
unsafe impl Header for PERF_MULTI_INSTANCES {}
unsafe impl Header for PERF_INSTANCE_HEADER {}
unsafe impl Header for PERF_COUNTER_DATA {}

fn take<T: Header>(data: &mut &[u64]) -> Option<T> {
    const {
        assert!(size_of::<T>().is_multiple_of(8) && align_of::<T>() <= 8);
    }
    let (header, rest) = data.split_at_checked(size_of::<T>() / 8)?;
    *data = rest;
    Some(unsafe { header.as_ptr().cast::<T>().read() })
}

fn block<'a>(data: &mut &'a [u64], size: u32) -> Option<&'a [u64]> {
    if !size.is_multiple_of(8) {
        return None;
    }
    let (part, rest) = data.split_at_checked((size as usize / 8).checked_sub(1)?)?;
    *data = rest;
    Some(part)
}

fn identity(name: &[u16]) -> Option<(u32, &[u16])> {
    let rest = name.strip_prefix(&[b'p' as u16, b'i' as u16, b'd' as u16, b'_' as u16])?;
    let split = rest.iter().position(|&c| c == b'_' as u16)?;
    let mut pid = 0u32;
    for &c in &rest[..split] {
        let digit = c.wrapping_sub(b'0' as u16);
        if digit > 9 {
            return None;
        }
        pid = pid.checked_mul(10)?.checked_add(digit.into())?;
    }
    (split > 0 && split + 1 < rest.len()).then(|| (pid, &rest[split + 1..]))
}

impl Drop for Graphics {
    fn drop(&mut self) {
        if !self.query.is_invalid() {
            unsafe { PerfCloseQueryHandle(self.query) };
        }
    }
}
