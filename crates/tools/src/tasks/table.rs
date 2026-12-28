//! Sort the numbers themselves, format only the visible cells.
use super::icons::Source;
use super::sample::Process;
use super::{Page, Tasks};
use crate::frame::tr;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tsuta_shell::system::{autorun, programs::Id};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Process(Id),
    Group(u32, Arc<str>),
    Session(u32),
    Service(String),
    Startup(autorun::Key),
}

#[derive(Clone, Debug)]
pub(super) enum Cell {
    Name(Arc<str>),
    Text(String),
    Number(u64),
    Percent(Option<f32>),
    Memory(u64),
    Rate(Option<f64>),
    Time(u64),
    Missing,
}

pub(super) fn bytes(bytes: u64) -> String {
    let mut amount = bytes as f64;
    let mut unit = "B";
    for next in ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        if amount < 1024. {
            break;
        }
        amount /= 1024.;
        unit = next;
    }
    if amount >= 100. || unit == "B" { format!("{amount:.0} {unit}") } else { format!("{amount:.1} {unit}") }
}

pub(super) fn percent(value: Option<f32>) -> String {
    value.map_or_else(|| "—".into(), |x| format!("{:.1}%", x * 100.))
}

pub(super) fn rate(value: Option<f64>) -> String {
    value.map_or_else(|| "—".into(), |x| format!("{}/s", bytes(x.round() as u64)))
}

impl Cell {
    fn text(&self) -> Option<&str> {
        match self {
            Self::Name(v) => Some(v),
            Self::Text(v) => Some(v),
            _ => None,
        }
    }

    pub fn format(&self) -> String {
        match self {
            Self::Name(v) => v.to_string(),
            Self::Text(v) => v.clone(),
            Self::Number(v) => v.to_string(),
            Self::Percent(v) => percent(*v),
            Self::Memory(v) => bytes(*v),
            Self::Rate(v) => rate(*v),
            Self::Time(v) => {
                let seconds = v / 10_000_000;
                format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
            }
            Self::Missing => "—".into(),
        }
    }

    fn compare(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) | (Self::Time(a), Self::Time(b)) | (Self::Memory(a), Self::Memory(b)) => a.cmp(b),
            (Self::Percent(a), Self::Percent(b)) => a.partial_cmp(b).unwrap_or(Ordering::Equal),
            (Self::Rate(a), Self::Rate(b)) => a.partial_cmp(b).unwrap_or(Ordering::Equal),
            _ => self.text().cmp(&other.text()),
        }
    }

    fn missing(&self) -> bool {
        matches!(self, Self::Missing | Self::Percent(None) | Self::Rate(None))
    }
}

pub(super) struct Row {
    pub key: Key,
    pub cells: Vec<Cell>,
    pub nested: bool,
    pub icon: Option<Source>,
}

impl Row {
    fn new(key: Key, cells: Vec<Cell>) -> Self {
        let icon = match key {
            Key::Process(id) => Some(Source::Process(id)),
            _ => None,
        };
        Self { key, cells, nested: false, icon }
    }

    fn with_icon(mut self, source: Source) -> Self {
        self.icon = Some(source);
        self
    }

    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || self.cells.iter().any(|c| match c {
                Cell::Number(n) => n.to_string().contains(query),
                _ => c.text().is_some_and(|s| s.to_lowercase().contains(query)),
            })
    }
}

#[derive(Default)]
pub(super) struct Table {
    pub language: Option<trellis_words::Language>,
    pub sort: usize,
    pub reverse: bool,
    pub search: String,
    pub flat: bool,
    pub session: Option<u32>,
    pub rows: Vec<Row>,
    pub expanded: HashSet<Key>,
    pub selected: Option<Key>,
    pub first: usize,
    pub visible: usize,
    pub offset: usize,
    pub hits: HashMap<u64, Key>,
    pub next_id: u64,
}

impl Table {
    pub fn position(&self) -> Option<usize> {
        let key = self.selected.as_ref()?;
        self.rows.iter().position(|r| &r.key == key)
    }

    pub fn select(&mut self, index: usize) {
        if let Some(row) = self.rows.get(index) {
            self.selected = Some(row.key.clone());
            self.first = self.first.min(index).max((index + 1).saturating_sub(self.visible.max(1)));
        }
    }

    fn order(&self, rows: &mut [Row]) {
        let index = self.sort;
        if rows.first().is_none_or(|r| r.cells.len() <= index) {
            return;
        }
        if rows[0].cells[index].text().is_some() {
            rows.sort_by_cached_key(|r| r.cells[index].text().unwrap_or("").to_lowercase());
            if self.reverse {
                rows.reverse();
            }
        } else {
            rows.sort_by(|left, right| {
                let (a, b) = (&left.cells[index], &right.cells[index]);
                a.missing()
                    .cmp(&b.missing())
                    .then_with(|| if self.reverse { b.compare(a) } else { a.compare(b) })
                    .then_with(|| left.cells[0].compare(&right.cells[0]))
            });
        }
    }

    pub fn reset(&mut self, page: Page) {
        let old = self.next_id;
        *self = Self { next_id: old, ..Self::default() };
        if page == Page::Processes {
            self.sort = 3;
            self.reverse = true;
        }
    }
}

fn process(p: &Process) -> Row {
    use Cell::*;
    Row::new(
        Key::Process(p.id),
        vec![
            Name(p.name.clone()),
            Number(p.id.pid.into()),
            Percent(p.cpu),
            Memory(p.working),
            Rate(p.disk),
            Rate(p.net),
            Percent(p.gpu),
        ],
    )
}

fn details(p: &Process) -> Row {
    use Cell::*;
    Row::new(
        Key::Process(p.id),
        vec![
            Name(p.name.clone()),
            Number(p.id.pid.into()),
            Number(p.parent.into()),
            Number(p.session.into()),
            Percent(p.cpu),
            Time(p.ticks),
            Memory(p.working),
            Memory(p.private),
            Number(p.threads.into()),
            Number(p.handles.into()),
            Number(p.base_priority.max(0) as u64),
        ],
    )
}

#[derive(Default)]
struct Totals {
    count: u64,
    cpu: Option<f32>,
    memory: u64,
    disk: Option<f64>,
    net: Option<f64>,
    peak: Option<f32>,
}

impl Totals {
    fn add(&mut self, p: &Process) {
        self.count += 1;
        self.memory += p.working;
        if let Some(v) = p.cpu {
            *self.cpu.get_or_insert(0.) += v;
        }
        if let Some(v) = p.disk {
            *self.disk.get_or_insert(0.) += v;
        }
        if let Some(v) = p.net {
            *self.net.get_or_insert(0.) += v;
        }
        if let Some(v) = p.gpu {
            self.peak = Some(self.peak.unwrap_or_default().max(v));
        }
    }
}

impl Tasks {
    fn groups(&self, query: &str) -> Vec<Row> {
        use Cell::*;
        let matches = |p: &&Process| process_matches(p, query);
        if self.table.flat {
            let mut rows = self.sample.rows.iter().filter(matches).map(process).collect::<Vec<_>>();
            self.table.order(&mut rows);
            return rows;
        }
        // Group by image name *and* session. A group is a navigation target,
        // never a process-control target.
        let mut by_name: HashMap<(u32, &str), usize> = HashMap::new();
        let mut members: Vec<Vec<&Process>> = Vec::new();
        for p in self.sample.rows.iter().filter(matches) {
            let index = by_name.entry((p.session, &p.name)).or_insert_with(|| {
                members.push(vec![]);
                members.len() - 1
            });
            members[*index].push(p);
        }
        let mut result = Vec::with_capacity(members.len());
        let mut nested = HashMap::new();
        for group in members {
            let p = group[0];
            if group.len() == 1 {
                result.push(process(p));
                continue;
            }
            let mut total = Totals::default();
            for p in &group {
                total.add(p);
            }
            let key = Key::Group(p.session, p.name.clone());
            if self.table.expanded.contains(&key) {
                let mut children = group
                    .iter()
                    .map(|p| {
                        let mut row = process(p);
                        row.nested = true;
                        row
                    })
                    .collect::<Vec<_>>();
                self.table.order(&mut children);
                nested.insert(key.clone(), children);
            }
            result.push(
                Row::new(
                    key,
                    vec![
                        Text(format!("{} ({})", p.name, total.count)),
                        Missing,
                        Percent(total.cpu),
                        Memory(total.memory),
                        Rate(total.disk),
                        Rate(total.net),
                        Percent(total.peak),
                    ],
                )
                .with_icon(Source::Process(p.id)),
            );
        }
        self.table.order(&mut result);
        if nested.is_empty() {
            return result;
        }
        let mut rows = Vec::with_capacity(result.len());
        for row in result {
            let children = nested.remove(&row.key);
            rows.push(row);
            if let Some(children) = children {
                rows.extend(children);
            }
        }
        rows
    }

    pub(super) fn rebuild(&mut self) {
        use Cell::*;
        self.table.language = Some(trellis_words::Language::current());
        let query = self.table.search.trim().to_lowercase();
        let mut rows = match self.page {
            Page::Performance => Vec::new(),
            Page::Processes => self.groups(&query),
            Page::Details => {
                self.sample.rows.iter().filter(|p| self.table.session.is_none_or(|s| p.session == s)).map(details).collect()
            }
            Page::Users => {
                let mut totals = HashMap::<u32, Totals>::new();
                for p in &self.sample.rows {
                    totals.entry(p.session).or_default().add(p);
                }
                self.sessions
                    .iter()
                    .map(|s| {
                        let t = totals.remove(&s.id).unwrap_or_default();
                        Row::new(
                            Key::Session(s.id),
                            vec![
                                Text(s.name.clone()),
                                Text(s.status().into()),
                                Number(s.id.into()),
                                Number(t.count),
                                Percent(t.cpu),
                                Memory(t.memory),
                                Rate(t.disk),
                                Rate(t.net),
                            ],
                        )
                    })
                    .collect()
            }
            Page::Services => self
                .services
                .iter()
                .map(|s| {
                    Row::new(
                        Key::Service(s.name.clone()),
                        vec![
                            Text(s.name.clone()),
                            Text(s.display.clone()),
                            Text(s.status().into()),
                            if s.pid == 0 { Missing } else { Number(s.pid.into()) },
                        ],
                    )
                })
                .collect(),
            Page::Startup => self
                .startup
                .iter()
                .map(|s| {
                    let source = match s.key.source {
                        autorun::Source::Folder => tr("시작 폴더", "Startup folder"),
                        autorun::Source::Package => tr("패키지", "Package"),
                        autorun::Source::Run => "Run",
                        autorun::Source::Run32 => "Run (32-bit)",
                    };
                    let state = if s.on { tr("사용", "Enabled") } else { tr("사용 안 함", "Disabled") };
                    let scope =
                        if s.key.machine { tr("모든 사용자", "All users") } else { tr("현재 사용자", "Current user") };
                    let path = s.program.path.as_ref().map_or_else(|| s.key.name.clone(), |p| p.to_string_lossy().into_owned());
                    Row::new(
                        Key::Startup(s.key.clone()),
                        vec![Text(s.label.clone()), Text(state.into()), Text(source.into()), Text(scope.into()), Text(path)],
                    )
                    .with_icon(Source::Startup(s.program.clone()))
                })
                .collect(),
        };
        if self.page != Page::Processes {
            if !query.is_empty() {
                rows.retain(|r| r.matches(&query));
            }
            self.table.order(&mut rows);
        }
        self.table.rows = rows;
        if self.table.position().is_none() {
            self.table.selected = None;
        }
    }
}

fn process_matches(process: &Process, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let name = process.name.to_lowercase();
    query.split_whitespace().all(|term| {
        if let Some(pid) = term.strip_prefix("pid:").or_else(|| term.strip_prefix('#')) {
            pid.parse() == Ok(process.id.pid)
        } else if let Some(session) = term.strip_prefix("session:") {
            session.parse() == Ok(process.session)
        } else if let Some(parent) = term.strip_prefix("ppid:") {
            parent.parse() == Ok(process.parent)
        } else {
            name.contains(term) || process.id.pid.to_string().contains(term)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_identity_does_not_follow_a_reused_pid_or_row_number() {
        let old = Key::Process(Id { pid: 23, started: 51 });
        let current = Key::Process(Id { pid: 23, started: 89 });
        let t = Table { selected: Some(old), rows: vec![Row::new(current, vec![])], ..Default::default() };
        assert_eq!(t.position(), None);
    }
    #[test]
    fn numeric_sort_preserves_units_and_keeps_missing_counters_last() {
        let mut data = [Some(900.), None, Some(1000.)].map(|v| Row::new(Key::Session(1), vec![Cell::Rate(v)]));
        Table { reverse: true, ..Default::default() }.order(&mut data);
        assert_eq!(data[0].cells[0].format(), "1000 B/s");
        assert!(data[2].cells[0].missing());
    }
}
