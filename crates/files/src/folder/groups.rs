use super::key;
use crate::api::{
    Entry, GroupBy, Section,
    SectionKind::{self, *},
};
use std::{
    cmp::{Ordering, Reverse},
    collections::HashMap,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use windows::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime},
};

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Folders,
    Ext(bool, Vec<u8>, String),
    Today,
    Yesterday,
    Week,
    Month(Reverse<(u16, u16)>),
    Year(Reverse<u16>),
    Other,
}
fn rank(kind: &SectionKind) -> Rank {
    match kind {
        Folders => Rank::Folders,
        Extension(s) => Rank::Ext(
            s.is_empty(),
            key(&s.encode_utf16().collect::<Vec<_>>()),
            s.clone(),
        ),
        Today => Rank::Today,
        Yesterday => Rank::Yesterday,
        Week => Rank::Week,
        Month { year, month } => Rank::Month(Reverse((*year, *month))),
        Year(y) => Rank::Year(Reverse(*y)),
        Other => Rank::Other,
    }
}

#[derive(Copy, Clone)]
struct Date {
    day: u64,
    year: u16,
    month: u16,
}
fn date(ticks: u64) -> Option<Date> {
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    let mut wall = FILETIME::default();
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
        SystemTimeToFileTime(&local, &mut wall).ok()?;
    }
    Some(Date {
        day: (((wall.dwHighDateTime as u64) << 32) | wall.dwLowDateTime as u64) / 864_000_000_000,
        year: local.wYear,
        month: local.wMonth,
    })
}
fn bucket(today: Date, d: Date) -> SectionKind {
    match today.day.checked_sub(d.day) {
        None => Other,
        Some(0) => Today,
        Some(1) => Yesterday,
        Some(2..=6) => Week,
        _ if (today.year as i32 - d.year as i32) * 12 + today.month as i32 - (d.month as i32)
            < 12 =>
        {
            Month {
                year: d.year,
                month: d.month,
            }
        }
        _ => Year(d.year),
    }
}
pub(super) fn arrange(
    shown: &mut Vec<usize>,
    entries: &[Entry],
    group: GroupBy,
    compare: impl Fn(&usize, &usize) -> Ordering,
) -> Vec<Section> {
    let now = 116444736000000000
        + SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64
            / 100;
    let today = date(now);
    let mut groups: HashMap<SectionKind, Vec<_>> = HashMap::new();
    for i in shown.drain(..) {
        let entry = &entries[i];
        let kind = if entry.folder {
            Folders
        } else if group == GroupBy::Extension {
            Extension(
                Path::new(&entry.name)
                    .extension()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase(),
            )
        } else if entry.modified.0 == 0 || entry.modified.0 > now {
            Other
        } else {
            today
                .zip(date(entry.modified.0))
                .map_or(Other, |(t, d)| bucket(t, d))
        };
        groups.entry(kind).or_default().push(i);
    }
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by_cached_key(|(k, _)| rank(k));
    groups
        .into_iter()
        .map(|(kind, mut rows)| {
            rows.sort_unstable_by(&compare);
            let section = Section {
                kind,
                start: shown.len(),
                count: rows.len(),
                bytes: rows
                    .iter()
                    .map(|&i| &entries[i])
                    .filter(|entry| !entry.folder)
                    .fold(0u64, |n, entry| n.saturating_add(entry.size)),
            };
            shown.append(&mut rows);
            section
        })
        .collect()
}
