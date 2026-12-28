//! One kernel snapshot. Avoid opening a handle per process, even on the first pass.
use super::gpu::Graphics;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tsuta_shell::system::programs::Id;
use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows::Win32::Foundation::STATUS_INFO_LENGTH_MISMATCH;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{GetActiveProcessorCount, GetSystemTimes};
use windows::Win32::System::WindowsProgramming::{SYSTEM_PROCESS_INFORMATION as ProcessInfo, SYSTEM_THREAD_INFORMATION};

// Longer gaps (sleep, a paused monitor, or a driver stall) break the
// one-second timeline. Never join them with a long-running average.
pub(super) const MAX_INTERVAL: Duration = Duration::from_millis(2500);

pub(super) struct Process {
    pub id: Id,
    pub name: Arc<str>,
    pub session: u32,
    pub parent: u32,
    pub base_priority: i32,
    pub handles: u32,
    pub threads: u32,
    pub working: u64,
    pub private: u64,
    pub ticks: u64,
    pub cpu: Option<f32>,
    pub gpu: Option<f32>,
    pub disk: Option<f64>,
    pub net: Option<f64>,
}

#[derive(Default)]
pub(super) struct Snapshot {
    pub rows: Vec<Process>,
    pub cpu: Option<f32>,
    pub gpu: Option<f32>,
    pub memory: Option<(u64, u64)>,
    pub disk: Option<f64>,
    pub net: Option<f64>,
    pub cores: u32,
}

#[derive(Default)]
pub(super) struct Meter {
    buffer: Vec<u64>,
    previous: HashMap<Id, Previous>,
    graphics: Option<Graphics>,
    system: Option<(u64, u64)>,
    pub at: Option<Instant>,
}

struct Previous {
    name: Arc<str>,
    ticks: u64,
    bytes: Option<Bytes>,
    at: Instant,
}

#[derive(Clone, Copy)]
struct Bytes {
    disk: u64,
    net: u64,
}

// On recent Windows the per-process extension follows the thread array.
// DiskCounters counts disk traffic, unlike the generic I/O totals in Reserved7.
// NetworkTxRxBytes is part of EnergyValues. Never read into the image string.
fn transfers(row: &ProcessInfo, data: &[u8]) -> Option<Bytes> {
    let threads = (row.NumberOfThreads as usize).checked_mul(size_of::<SYSTEM_THREAD_INFORMATION>())?;
    let start = size_of::<ProcessInfo>().checked_add(threads)?;
    let end = if row.ImageName.Length == 0 {
        data.len()
    } else {
        (row.ImageName.Buffer.0 as usize).checked_sub(data.as_ptr() as usize)?
    };
    let ext = data.get(start..end)?;
    let number = |offset| Some(u64::from_le_bytes(ext.get(offset..offset + 8)?.try_into().ok()?));
    Some(Bytes { disk: number(0)?.checked_add(number(8)?)?, net: number(64 + 88)? })
}

fn name(row: &ProcessInfo, data: &[u8], pid: u32) -> Arc<str> {
    let image = row.ImageName;
    let length = image.Length as usize;
    if let Some(begin) = (image.Buffer.0 as usize).checked_sub(data.as_ptr() as usize)
        && begin.is_multiple_of(2)
        && length.is_multiple_of(2)
        && length > 0
        && let Some(raw) = data.get(begin..).and_then(|s| s.get(..length))
    {
        let text = unsafe { std::slice::from_raw_parts(raw.as_ptr().cast::<u16>(), length / 2) };
        String::from_utf16_lossy(text).into()
    } else {
        format!("PID {pid}").into()
    }
}

fn count(data: &[u8; 48], offset: usize) -> u64 {
    u64::from_le_bytes(data[offset..offset + 8].try_into().unwrap())
}

fn difference(value: u64, previous: u64, seconds: f64) -> Option<f64> {
    if seconds <= 0. || seconds >= MAX_INTERVAL.as_secs_f64() {
        return None;
    }
    Some(value.checked_sub(previous)? as f64 / seconds)
}

fn process_list(storage: &mut Vec<u64>) -> Option<&[u8]> {
    if storage.is_empty() {
        // Leave room for the thread array too. Starting at 512 KiB meant
        // enumerating the whole system twice on busy desktops.
        storage.resize(2 * 1024 * 1024 / size_of::<u64>(), 0);
    }
    let mut bytes = 0;
    loop {
        let allocated = size_of_val(&storage[..]).try_into().ok()?;
        let status =
            unsafe { NtQuerySystemInformation(SystemProcessInformation, storage.as_mut_ptr().cast(), allocated, &mut bytes) };
        if status.is_ok() && bytes <= allocated {
            return Some(unsafe { std::slice::from_raw_parts(storage.as_ptr().cast::<u8>(), bytes as usize) });
        }
        if status != STATUS_INFO_LENGTH_MISMATCH || bytes <= allocated {
            return None;
        }
        let len = (bytes as usize).div_ceil(8) + 16384;
        storage.try_reserve(len - storage.len()).ok()?;
        storage.resize(len, 0);
    }
}

fn memory() -> Option<(u64, u64)> {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    let used = status.ullTotalPhys.checked_sub(status.ullAvailPhys)?;
    (status.ullTotalPhys != 0).then_some((used, status.ullTotalPhys))
}

fn system_cpu() -> Option<(u64, u64)> {
    let (mut idle, mut kernel, mut user) = (Default::default(), Default::default(), Default::default());
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    Some((filetime(idle), filetime(kernel).checked_add(filetime(user))?))
}

fn processor_share((idle, total): (u64, u64), (before_idle, before_total): (u64, u64)) -> Option<f32> {
    let interval = total.checked_sub(before_total)?;
    let busy = interval.checked_sub(idle.checked_sub(before_idle)?)?;
    (interval != 0).then(|| (busy as f64 / interval as f64) as f32)
}

pub(super) fn filetime(value: windows::Win32::Foundation::FILETIME) -> u64 {
    (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime)
}

impl Meter {
    pub fn enable_graphics(&mut self) {
        self.graphics = Some(Graphics::open());
    }

    pub fn read(&mut self) -> Option<Snapshot> {
        let mut data = process_list(&mut self.buffer)?;
        let now = Instant::now();
        let fresh = self.at.replace(now).is_some_and(|last| now > last && now - last < MAX_INTERVAL);
        let cores = unsafe { GetActiveProcessorCount(u16::MAX) }.max(1);
        let mut snapshot =
            Snapshot { rows: Vec::with_capacity(self.previous.len()), memory: memory(), cores, ..Default::default() };
        let system = system_cpu();
        if fresh && let (Some(current), Some(before)) = (system, self.system) {
            snapshot.cpu = processor_share(current, before);
        }
        self.system = system;
        let gpu = self.graphics.as_mut().and_then(Graphics::read).filter(|_| fresh);
        snapshot.gpu = gpu.as_ref().map(|g| g.busiest);
        let mut idle_cpu = None;
        loop {
            let row = unsafe { data.get(..size_of::<ProcessInfo>())?.as_ptr().cast::<ProcessInfo>().read_unaligned() };
            let next = row.NextEntryOffset as usize;
            let item = data.get(..if next == 0 { data.len() } else { next })?;
            if item.len() < size_of::<ProcessInfo>() || !next.is_multiple_of(8) {
                return None;
            }
            let pid = row.UniqueProcessId.0 as usize as u32;
            // winternl.h reserves these fields. They are the three consecutive
            // LARGE_INTEGERs CreateTime, UserTime and KernelTime.
            let id = Id { pid, started: count(&row.Reserved1, 24) };
            let ticks = count(&row.Reserved1, 32).checked_add(count(&row.Reserved1, 40))?;
            let bytes = transfers(&row, item);
            let previous =
                self.previous.entry(id).or_insert_with(|| Previous { name: name(&row, item, pid), ticks, bytes, at: now });
            let seconds = now.duration_since(previous.at).as_secs_f64();
            let cpu = difference(ticks, previous.ticks, seconds).map(|x| (x / 1e7 / f64::from(cores)).min(1.) as f32);
            if pid != 0 {
                let mut disk = None;
                let mut net = None;
                if let (Some(new), Some(old)) = (bytes, previous.bytes) {
                    disk = difference(new.disk, old.disk, seconds);
                    net = difference(new.net, old.net, seconds);
                }
                if let Some(rate) = disk {
                    *snapshot.disk.get_or_insert(0.) += rate;
                }
                if let Some(rate) = net {
                    *snapshot.net.get_or_insert(0.) += rate;
                }
                let gpu = gpu.as_ref().filter(|_| seconds > 0.).and_then(|g| g.by_pid.get(&pid).copied());
                snapshot.rows.push(Process {
                    id,
                    name: previous.name.clone(),
                    session: row.SessionId,
                    parent: row.Reserved2 as usize as u32,
                    base_priority: row.BasePriority,
                    handles: row.HandleCount,
                    threads: row.NumberOfThreads,
                    working: row.WorkingSetSize as u64,
                    private: row.PrivatePageCount as u64,
                    ticks,
                    cpu,
                    gpu,
                    disk,
                    net,
                });
            } else {
                idle_cpu = cpu.map(|share| 1. - share);
            }
            previous.at = now;
            previous.ticks = ticks;
            previous.bytes = bytes;
            if next == 0 {
                break;
            }
            data = data.get(next..)?;
        }
        // GetSystemTimes covers one processor group only.
        if cores > 64 || snapshot.cpu.is_none() {
            snapshot.cpu = idle_cpu;
        }
        self.previous.retain(|_, p| p.at == now);
        Some(snapshot)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn rate_needs_two_ordered_counts() {
        assert_eq!(difference(1, 1, 0.), None);
        assert_eq!(difference(1, 2, 1.), None);
        assert_eq!(difference(7, 1, 0.5), Some(12.));
        assert_eq!(difference(7, 1, 2.5), None);
        assert_eq!(processor_share((15, 40), (10, 20)), Some(0.75));
        assert_eq!(processor_share((10, 20), (10, 20)), None);
        assert_eq!(processor_share((10, 19), (10, 20)), None);
        assert_eq!(processor_share((31, 40), (10, 20)), None);
    }

    #[test]
    #[ignore = "Compare aggregate task manager samples with Windows for five seconds, no application names or windows"]
    fn synchronized_system_metrics() {
        use tsuta_shell::system::load::CardMeter;
        fn pct(value: Option<f32>) -> String {
            value.map_or_else(|| "n/a".to_owned(), |n| format!("{:.2}", n * 100.))
        }
        let mut meter = Meter::default();
        meter.enable_graphics();
        let mut last_cpu = system_cpu().unwrap();
        meter.read().unwrap();
        let mut reference = CardMeter::start();
        let begin = Instant::now();
        let mut last = meter.at.unwrap();
        let mut usable = 0;
        for tick in 1..=5 {
            std::thread::sleep(Duration::from_secs(tick).saturating_sub(begin.elapsed()));
            let before = Instant::now();
            let current = system_cpu().unwrap();
            let windows_cpu = processor_share(current, last_cpu);
            last_cpu = current;
            let sample = meter.read().unwrap();
            let at = meter.at.unwrap();
            let (used, total) = sample.memory.unwrap();
            let (windows_used, windows_total) = memory().unwrap();
            let windows_gpu = reference.share();
            let span_ms = before.elapsed().as_secs_f64() * 1000.;
            let elapsed = (at - last).as_secs_f64();
            last = at;
            assert!(used <= total && total == windows_total);
            assert!([sample.cpu, sample.gpu].into_iter().flatten().all(|v| (0.0..=1.).contains(&v)));
            if sample.cpu.is_some() && windows_cpu.is_some() {
                usable += 1;
            }
            println!(
                "tick={tick} interval_s={elapsed:.3} comparison_span_ms={span_ms:.2} cpu_pct={} win_cpu_pct={} used_mib={} win_used_mib={} total_mib={} gpu_source={} gpu_pct={} d3dkmt_pct={} live_pid_pct={}",
                pct(sample.cpu),
                pct(windows_cpu),
                used >> 20,
                windows_used >> 20,
                total >> 20,
                if meter.graphics.as_ref().unwrap().hardware { "D3DKMT" } else { "PerfV2" },
                pct(sample.gpu),
                pct(windows_gpu),
                pct(meter.graphics.as_ref().unwrap().process_peak)
            );
        }
        assert!(usable > 0, "no comparable CPU readings in five seconds");
    }

    #[test]
    fn disk_and_network_stay_out_of_the_image_string() {
        let mut row = ProcessInfo::default();
        let mut data = vec![0u8; size_of::<ProcessInfo>() + 160];
        let block = &mut data[size_of::<ProcessInfo>()..];
        block[0] = 2;
        block[8] = 5;
        block[152] = 9;
        let bytes = transfers(&row, &data).unwrap();
        assert_eq!((bytes.disk, bytes.net), (7, 9));
        row.ImageName.Length = 8;
        row.ImageName.Buffer.0 = data.as_mut_ptr().wrapping_add(data.len() - 8).cast();
        assert!(transfers(&row, &data).is_none());
    }

    #[test]
    #[ignore = "Live aggregate timing only, no application names"]
    pub(in crate::tasks) fn sample_cost() {
        use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentThread, GetProcessTimes, GetThreadTimes};
        fn cpu() -> u64 {
            let (mut a, mut b, mut k, mut u) = Default::default();
            unsafe { GetThreadTimes(GetCurrentThread(), &mut a, &mut b, &mut k, &mut u) }.unwrap();
            filetime(k) + filetime(u)
        }
        fn process_cpu() -> u64 {
            let (mut a, mut b, mut k, mut u) = Default::default();
            unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u) }.unwrap();
            filetime(k) + filetime(u)
        }
        let mut meter = Meter::default();
        let startup = Instant::now();
        let first = meter.read().unwrap();
        let first_ms = startup.elapsed().as_secs_f64() * 1000.;
        let id = first.rows.iter().find(|p| p.id.pid == std::process::id()).unwrap().id;
        assert!(id.started > 0);
        meter.enable_graphics();
        let mut times = vec![];
        let mut cost = 0;
        let mut sample = Snapshot::default();
        let mut counts = Vec::new();
        let start_cpu = process_cpu();
        let begin = Instant::now();
        for tick in 1..=20 {
            std::thread::sleep(std::time::Duration::from_secs(tick).saturating_sub(begin.elapsed()));
            let before = cpu();
            let t = Instant::now();
            sample = meter.read().unwrap();
            times.push(t.elapsed().as_secs_f64() * 1000.);
            cost += cpu() - before;
            counts.push(sample.rows.len());
        }
        let elapsed = begin.elapsed();
        let total = process_cpu() - start_cpu;
        times.sort_by(f64::total_cmp);
        let n = times.len();
        let cpu_ms = cost as f64 / 1e4 / n as f64;
        println!(
            "processes={} min_processes={} max_processes={} threads={} passes={n} first_ms={first_ms:.3} wall_mean_ms={:.3} wall_p95_ms={:.3} thread_cpu_ms={cpu_ms:.3} process_one_core_pct={:.4} cpu={} disk={} net={} gpu={}",
            sample.rows.len(),
            counts.iter().min().unwrap(),
            counts.iter().max().unwrap(),
            sample.rows.iter().map(|p| p.threads).sum::<u32>(),
            times.iter().sum::<f64>() / n as f64,
            times[18],
            total as f64 / 1e5 / elapsed.as_secs_f64(),
            sample.cpu.is_some(),
            sample.disk.is_some(),
            sample.net.is_some(),
            sample.gpu.is_some()
        );
        let ours = sample.rows.iter().find(|p| p.id == id).unwrap();
        assert!(ours.cpu.is_some() && ours.working > 0);
    }
}
