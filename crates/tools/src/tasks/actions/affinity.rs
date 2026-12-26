use super::{target, unavailable};
use crate::frame::tr;
use tsuta_shell::system::programs::Id;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::SystemInformation::GROUP_AFFINITY;
use windows::Win32::System::Threading::*;

struct Mask {
    available: usize,
    current: usize,
}

pub(in crate::tasks) struct Affinity(Vec<Mask>);

fn processors(count: u32) -> usize {
    usize::MAX.checked_shr(usize::BITS.saturating_sub(count)).unwrap_or(0)
}

impl Affinity {
    pub fn read(id: Id) -> Result<Self, String> {
        let process = target(id, PROCESS_QUERY_INFORMATION)?;
        let mut groups = unsafe { GetActiveProcessorGroupCount() };
        if groups <= 1 {
            let (mut current, mut available) = (0, 0);
            unsafe { GetProcessAffinityMask(*process, &mut current, &mut available) }.map_err(|e| e.to_string())?;
            if available == 0 {
                return Err(unavailable());
            }
            return Ok(Self(vec![Mask { available, current }]));
        }
        // A single affinity mask cannot describe a process using several
        // processor groups. Expose the process's default CPU sets instead.
        let mut masks = vec![GROUP_AFFINITY::default(); groups as usize];
        let mut result: Vec<_> = (0..groups)
            .map(|group| {
                let available = processors(unsafe { GetActiveProcessorCount(group) });
                Mask { available, current: 0 }
            })
            .collect();
        unsafe { GetProcessDefaultCpuSetMasks(*process, Some(&mut masks), &mut groups) }.ok().map_err(|e| e.to_string())?;
        if groups == 0 {
            for mask in &mut result {
                mask.current = mask.available;
            }
        }
        for mask in masks.into_iter().take(groups as usize) {
            result.get_mut(mask.Group as usize).ok_or_else(unavailable)?.current = mask.Mask;
        }
        Ok(Self(result))
    }

    pub fn title(&self) -> String {
        let name =
            if self.0.len() == 1 { tr("CPU 선호도", "CPU affinity") } else { tr("기본 CPU 집합", "Default CPU sets") };
        let all = self.ranges(true);
        format!("{name} · {} {all}", tr("사용 가능", "Available"))
    }

    pub fn ranges(&self, all: bool) -> String {
        let mut runs = Vec::new();
        let mut first = None;
        let count = self.0.len() * usize::BITS as usize;
        for i in 0..=count {
            let on = self.0.get(i / usize::BITS as usize).is_some_and(|m| {
                let mask = if all { m.available } else { m.current };
                mask & (1usize << (i % usize::BITS as usize)) != 0
            });
            if on {
                first.get_or_insert(i);
            } else if let Some(begin) = first.take() {
                runs.push(if begin == i - 1 { begin.to_string() } else { format!("{begin}-{}", i - 1) });
            }
        }
        runs.join(", ")
    }

    pub fn parse(mut self, text: &str) -> Option<Self> {
        for m in &mut self.0 {
            m.current = 0;
        }
        for part in text.split(',') {
            let (start, end) = part.split_once('-').unwrap_or((part, part));
            let first = start.trim().parse::<usize>().ok()?;
            let last = end.trim().parse::<usize>().ok()?;
            if first > last || last >= self.0.len() * usize::BITS as usize {
                return None;
            }
            for number in first..=last {
                let m = &mut self.0[number / usize::BITS as usize];
                let bit = 1usize << (number % usize::BITS as usize);
                if m.available & bit == 0 {
                    return None;
                }
                m.current |= bit;
            }
        }
        Some(self)
    }

    pub(super) fn set(&self, process: HANDLE) -> Result<(), String> {
        if self.0.len() == 1 {
            return unsafe { SetProcessAffinityMask(process, self.0[0].current) }.map_err(|e| e.to_string());
        }
        let masks: Vec<_> = self
            .0
            .iter()
            .enumerate()
            .filter(|(_, m)| m.current != 0)
            .map(|(i, m)| GROUP_AFFINITY { Group: i as u16, Mask: m.current, ..Default::default() })
            .collect();
        let all = self.0.iter().all(|m| m.current == m.available);
        unsafe { SetProcessDefaultCpuSetMasks(process, (!all).then_some(&masks)) }.ok().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Affinity {
        Affinity(vec![Mask { available: usize::MAX, current: 0 }, Mask { available: 3, current: 0 }])
    }
    #[test]
    fn ranges_cross_groups_but_never_wrap_or_accept_empty_masks() {
        assert_eq!(sample().parse("0, 2, 60-65").unwrap().ranges(false), "0, 2, 60-65");
        for text in ["", "1,", "3-2", "0-66", "0-18446744073709551615"] {
            assert!(sample().parse(text).is_none());
        }
    }
}
