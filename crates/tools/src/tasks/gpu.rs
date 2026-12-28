//! GPU Engine v2, counter 1 (Running Time). Query raw 100 ns ticks once for
//! all engines. PDH would format a percentage and a string for each of them.
use super::sample::MAX_INTERVAL;
use std::collections::HashMap;
use tsuta_shell::system::load::CardMeter;
use windows::Win32::Foundation::{ERROR_NOT_ENOUGH_MEMORY, HANDLE};
use windows::Win32::System::Performance::*;
use windows::core::{GUID, PCWSTR};

#[repr(C)]
struct Request {
    id: PERF_COUNTER_IDENTIFIER,
    name: [u16; 4],
}

pub(super) struct Graphics {
    card: Option<CardMeter>,
    engines: Option<Engines>,
    #[cfg(test)]
    pub process_peak: Option<f32>,
    #[cfg(test)]
    pub hardware: bool,
}

#[derive(Default)]
struct Engines {
    query: HANDLE,
    data: Vec<u64>,
    previous: HashMap<Box<[u16]>, (u64, i64)>,
    at: Option<(i64, i64)>,
}

#[derive(Default)]
pub(super) struct Load {
    pub busiest: f32,
    pub by_pid: HashMap<u32, f32>,
}

fn aggregate(hardware: Option<f32>, processes: Option<Load>) -> Option<Load> {
    // An engine can keep running across process start and exit. A sum of
    // surviving PIDs misses that work. Prefer the same node clock as the bar.
    let Some(busiest) = hardware else { return processes };
    Some(Load { busiest, ..processes.unwrap_or_default() })
}

impl Graphics {
    pub fn open() -> Self {
        let card = CardMeter::start();
        Self {
            card: card.has_card().then_some(card),
            engines: Engines::open(),
            #[cfg(test)]
            process_peak: None,
            #[cfg(test)]
            hardware: false,
        }
    }

    pub fn read(&mut self) -> Option<Load> {
        let hardware = self.card.as_mut().and_then(CardMeter::share);
        let processes = self.engines.as_mut().and_then(Engines::read);
        // A driver can accept registration without exporting PID counters.
        if self.engines.as_ref().is_some_and(|query| query.at.is_none()) {
            self.engines = None;
        }
        #[cfg(test)]
        {
            self.process_peak = processes.as_ref().map(|sample| sample.busiest);
            self.hardware = hardware.is_some();
        }
        aggregate(hardware, processes)
    }
}

#[test]
fn total_survives_a_process_exit_without_inventing_a_process_reading() {
    let partial = || Load { busiest: 0.05, by_pid: HashMap::from([(7, 0.05)]) };
    let total = aggregate(Some(0.12), Some(partial())).unwrap();
    assert_eq!(total.busiest, 0.12);
    assert_eq!(total.by_pid, partial().by_pid);
    assert_eq!(aggregate(None, Some(partial())).unwrap().busiest, 0.05);
    assert!(aggregate(Some(0.0), None).unwrap().by_pid.is_empty());
    assert!(aggregate(None, None).is_none());
}

fn elapsed_ticks(last: Option<(i64, i64)>, now: i64, frequency: i64) -> Option<f64> {
    let (stamp, previous_frequency) = last?;
    if frequency <= 0 || previous_frequency != frequency {
        return None;
    }
    let seconds = now.checked_sub(stamp)? as f64 / frequency as f64;
    (seconds > 0. && seconds < MAX_INTERVAL.as_secs_f64()).then_some(seconds * 1e7)
}

impl Engines {
    fn open() -> Option<Self> {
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

    fn read(&mut self) -> Option<Load> {
        let last = self.at.take();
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
        let ticks = elapsed_ticks(last, now, header.PerfFreq);
        let mut load = Load::default();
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
            if Some(at) == last.map(|s| s.0)
                && time >= before
                && let Some(ticks) = ticks
            {
                // A fresh unchanged counter means idle. An absent, new
                // or reset counter is unknown, not a synthetic zero.
                let process = load.by_pid.entry(pid).or_default();
                if time == before {
                    continue;
                }
                let share = ((time - before) as f64 / ticks).min(1.) as f32;
                *process = process.max(share);
                let total = totals.entry(engine).or_default();
                *total += share;
                load.busiest = load.busiest.max(total.min(1.));
            }
        }
        self.previous.retain(|_, (_, stamp)| *stamp == now);
        if !self.previous.is_empty() && header.PerfFreq > 0 {
            self.at = Some((now, header.PerfFreq));
        }
        (!load.by_pid.is_empty()).then_some(load)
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

impl Drop for Engines {
    fn drop(&mut self) {
        if !self.query.is_invalid() {
            unsafe { PerfCloseQueryHandle(self.query) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_need_matching_clocks_and_a_fresh_interval() {
        assert_eq!(elapsed_ticks(Some((600, 100)), 700, 100), Some(1e7));
        for start in [None, Some((600, 10)), Some((700, 100)), Some((701, 100)), Some((400, 100))] {
            assert_eq!(elapsed_ticks(start, 700, 100), None);
        }
        assert_eq!(elapsed_ticks(Some((i64::MIN, 100)), i64::MAX, 100), None);
    }
}
