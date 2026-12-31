use crate::{api::*, native::*, recycle, transfer};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::SystemTime,
};

/// How many actions can be undone.
const KEPT: usize = 64;

/// What a history view tells about an action, and what the action touched.
pub(crate) struct Facts {
    pub deed: Deed,
    pub time: SystemTime,
    pub items: u64,
    pub names: Vec<PathBuf>,
    pub from: Option<PathBuf>,
    pub into: Option<PathBuf>,
    pub partly: bool,
    touched: Vec<String>,
}
impl Facts {
    /// `gone` are entries that no step brings back.
    pub fn new(deed: Deed, steps: &[Step], gone: &[PathBuf]) -> Self {
        let mut touched = steps
            .iter()
            .flat_map(Step::places)
            .chain(gone.iter().map(PathBuf::as_path))
            .map(place)
            .collect::<Vec<_>>();
        touched.sort_unstable();
        // What lies inside something touched meets the same other actions as that does.
        touched.dedup_by(|next, kept| inside(next, kept));
        touched.shrink_to_fit();
        Self {
            deed,
            time: SystemTime::now(),
            items: 0,
            names: Vec::new(),
            from: None,
            into: None,
            partly: false,
            touched,
        }
    }
    /// Something of the other action that lies at, around or inside something of this one.
    fn meets(&self, other: &Self) -> Option<PathBuf> {
        // Descendants sort immediately after a parent because the separator
        // is NUL. Once the smaller name misses, no later name can be inside it.
        // Prefer a path of the newer action, as in the history view.
        let (mut ours, mut theirs) = (&self.touched[..], &other.touched[..]);
        let mut found = None;
        while let ([a, rest_a @ ..], [b, rest_b @ ..]) = (ours, theirs) {
            if a <= b {
                if inside(b, a) {
                    found = Some(b);
                    break;
                }
                ours = rest_a;
            } else {
                if found.is_none() && inside(a, b) {
                    found = Some(a);
                }
                theirs = rest_b;
            }
        }
        found.map(|place| place.replace('\0', "\\").into())
    }
}

#[test]
fn first_newer_path_inside_an_older_one_takes_precedence() {
    let make = |names: [&str; 3]| Facts::new(Deed::Move, &[], &names.map(PathBuf::from));
    let old = make([r"C:\A\INSIDE", r"C:\B", r"C:\D"]);
    let new = make([r"C:\A", r"C:\B.TXT", r"C:\D\CHILD"]);
    assert_eq!(old.meets(&new), Some(r"C:\D\CHILD".into()));
    assert_eq!(new.meets(&old), Some(r"C:\A\INSIDE".into()));
    let parent = make([r"C:\A", r"C:\B.TXT", r"C:\E"]);
    assert_eq!(old.meets(&parent), Some(r"C:\A\INSIDE".into()));
}

fn inside(place: &str, around: &str) -> bool {
    place
        .strip_prefix(around)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('\0'))
}

pub(crate) struct Record {
    pub id: ActionId,
    pub kind: ActionKind,
    /// Empty when the action only stands in the way of older ones.
    pub steps: Vec<Step>,
    pub facts: Facts,
    /// Where it belongs among the others.
    order: u64,
}

pub(crate) type Versions = HashMap<PathBuf, (Stamp, Stamp)>;
#[derive(Default)]
pub(crate) struct History {
    records: VecDeque<Record>,
    reserved: Option<Record>,
    busy: bool,
    /// The running undo took an action from between others.
    between: bool,
    order: u64,
}
impl History {
    fn newest(&self) -> Option<usize> {
        self.records.iter().rposition(|r| !r.steps.is_empty())
    }
    pub fn reserve(&mut self, id: ActionId) -> bool {
        let Some(last) = self.newest() else {
            return false;
        };
        if self.busy || self.records[last].id != id {
            return false;
        }
        self.reserved = self.records.remove(last);
        self.busy = true;
        self.between = false;
        true
    }
    /// Any action that no newer one depends on.
    pub fn reserve_alone(&mut self, id: ActionId) -> std::result::Result<(), Hindrance> {
        if self.busy {
            return Err(Hindrance::Busy);
        }
        let wanted = |record: &Record| record.id == id && !record.steps.is_empty();
        let index = self
            .records
            .iter()
            .position(wanted)
            .ok_or(Hindrance::Unknown)?;
        let facts = &self.records[index].facts;
        for newer in self.records.range(index + 1..).rev() {
            if let Some(path) = facts.meets(&newer.facts) {
                return Err(Hindrance::Newer {
                    id: newer.id,
                    deed: newer.facts.deed,
                    path,
                });
            }
        }
        self.between = self.newest() != Some(index);
        self.reserved = self.records.remove(index);
        self.busy = true;
        Ok(())
    }
    pub fn reserved_id(&self) -> Option<ActionId> {
        self.reserved.as_ref().map(|record| record.id)
    }
    pub fn take_reserved(&mut self) -> Option<Record> {
        self.reserved.take()
    }
    pub fn release(&mut self) {
        if let Some(record) = self.reserved.take() {
            self.put_back(record)
        }
        self.busy = false;
    }
    pub fn push(&mut self, id: ActionId, kind: ActionKind, steps: Vec<Step>, facts: Facts) {
        self.order += 1;
        self.records.push_back(Record {
            id,
            kind,
            steps,
            facts,
            order: self.order,
        });
        self.trim();
    }
    /// What an undo left over. The last action stays the last one, any other returns to its place.
    pub fn put_back(&mut self, mut record: Record) {
        if self.between {
            let newer = self.records.iter().position(|r| r.order > record.order);
            let index = newer.unwrap_or(self.records.len());
            self.records.insert(index, record);
        } else {
            self.order += 1;
            record.order = self.order;
            self.records.push_back(record);
        }
        self.trim();
    }
    fn trim(&mut self) {
        let lasting = self.records.iter().filter(|r| !r.steps.is_empty()).count();
        for _ in KEPT..lasting {
            if let Some(oldest) = self.records.iter().position(|r| !r.steps.is_empty()) {
                self.records.remove(oldest);
            }
        }
        // An action without steps matters only to older ones, and only the latest of them are kept.
        while self.records.front().is_some_and(|r| r.steps.is_empty()) {
            self.records.pop_front();
        }
        while self.records.len() > 4 * KEPT {
            match self.records.iter().position(|r| r.steps.is_empty()) {
                Some(index) => self.records.remove(index),
                None => break,
            };
        }
    }
    pub fn list(&self) -> Vec<Past> {
        let lasting = self.records.iter().rev().filter(|r| !r.steps.is_empty());
        lasting
            .map(|record| Past {
                id: record.id,
                kind: record.kind,
                deed: record.facts.deed,
                time: record.facts.time,
                items: record.facts.items,
                names: record.facts.names.clone(),
                from: record.facts.from.clone(),
                into: record.facts.into.clone(),
                partly: record.facts.partly,
            })
            .collect()
    }
    pub fn deed(&self, id: ActionId) -> Option<Deed> {
        self.records
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.facts.deed)
    }
    // Only advance a copy's version through a verified, unedited round trip.
    pub fn refresh(&mut self, versions: &Versions) {
        if versions.is_empty() {
            return;
        }
        for record in &mut self.records {
            refresh_steps(&mut record.steps, versions);
        }
    }
    pub fn available(&self) -> Option<(ActionId, ActionKind)> {
        if self.busy {
            None
        } else {
            self.newest()
                .map(|last| (self.records[last].id, self.records[last].kind))
        }
    }
}

pub(crate) fn refresh_steps(steps: &mut [Step], versions: &Versions) {
    for step in steps {
        let (path, stamp, folder) = match step {
            Step::Copy(path, stamp) | Step::Move { path, stamp, .. } => (path, stamp, false),
            Step::Attributes(path, saved) => (path, &mut saved.after, false),
            Step::Empty(path, stamp)
            | Step::Recreate {
                template: Some((path, stamp)),
                ..
            } => (path, stamp, true),
            _ => continue,
        };
        if let Some((before, after)) = versions.get(path)
            && (*before == *stamp || (folder && before.same_item(stamp)))
        {
            *stamp = *after;
        }
    }
}

pub(crate) enum Step {
    Attributes(PathBuf, crate::attributes::Saved),
    Copy(PathBuf, Stamp),
    Empty(PathBuf, Stamp),
    Move {
        path: PathBuf,
        original: PathBuf,
        stamp: Stamp,
        previous: Option<Stamp>,
    },
    Recreate {
        path: PathBuf,
        template: Option<(PathBuf, Stamp)>,
        identity: Arc<OnceLock<Stamp>>,
    },
    DirectoryTimes {
        from: PathBuf,
        path: PathBuf,
        meta: fs::Metadata,
        previous: Stamp,
        identity: Arc<OnceLock<Stamp>>,
    },
    Restore(PathBuf, recycle::Ticket),
}
pub(crate) use crate::recycle::trash;
impl Step {
    pub fn arrival(&self) -> Option<Arrival> {
        let (from, to, whole) = match self {
            Self::Move { path, original, .. } => (path, original, true),
            Self::DirectoryTimes { from, path, .. } => (from, path, false),
            _ => return None,
        };
        Some(Arrival {
            from: from.clone(),
            to: to.clone(),
            whole,
        })
    }
    pub fn moved(path: PathBuf, original: PathBuf, before: Stamp) -> Self {
        let after = before.after_rename(&path).ok();
        Self::carried(path, original, before, after)
    }
    pub fn carried(path: PathBuf, original: PathBuf, before: Stamp, after: Option<Stamp>) -> Self {
        Self::Move {
            path,
            original,
            stamp: after.unwrap_or(before),
            previous: after.filter(|s| s.same_data(&before)).map(|_| before),
        }
    }
    pub fn mutates_existing(&self) -> bool {
        matches!(self, Self::Copy(..) | Self::Move { .. } | Self::Empty(..))
    }
    pub fn path(&self) -> &Path {
        match self {
            Self::Copy(p, _)
            | Self::Attributes(p, _)
            | Self::Empty(p, _)
            | Self::Move { path: p, .. }
            | Self::Recreate { path: p, .. }
            | Self::DirectoryTimes { path: p, .. }
            | Self::Restore(p, _) => p,
        }
    }
    /// Every place the step has to do with.
    fn places(&self) -> impl Iterator<Item = &Path> {
        let other = match self {
            Self::Move { original, .. } => Some(original),
            Self::Recreate { template, .. } => template.as_ref().map(|(from, _)| from),
            Self::DirectoryTimes { from, .. } => Some(from),
            Self::Copy(..) | Self::Empty(..) | Self::Restore(..) | Self::Attributes(..) => None,
        };
        [self.path()].into_iter().chain(other.map(PathBuf::as_path))
    }
    pub fn apply(
        &self,
        journal: Option<Arc<crate::journal::Journal>>,
        versions: &mut Versions,
    ) -> Result<Option<PathBuf>> {
        let path = self.path();
        match self {
            Self::Attributes(_, saved) => {
                saved.restore(path, versions)?;
                Ok(Some(path.to_owned()))
            }
            Self::Copy(_, stamp) => {
                let checked = stamp.for_copy_undo(path)?;
                let ticket = trash(path, &checked)?;
                #[cfg(test)]
                crate::tests::observe_undo(path, &ticket);
                drop(ticket);
                Ok(None)
            }
            Self::Empty(_, stamp) => {
                retry_lock(|| {
                    let current = Stamp::of(path)?;
                    if !current.same_item(stamp) {
                        return Err(fail(path, Reason::InUse, 1006));
                    }
                    remove_verified(path, &current)
                })?;
                Ok(None)
            }
            Self::Move {
                original,
                stamp,
                previous,
                ..
            } => {
                let current = if let Some((before, after)) =
                    carry(path, original, |now| now.same_item(stamp))
                {
                    after.filter(|now| before == *stamp && now.same_data(stamp))
                } else {
                    let before = Stamp::of(path)?;
                    if !before.same_item(stamp) {
                        return Err(fail(path, Reason::InUse, 1006));
                    }
                    match rename(path, original, false) {
                        Err(e) if e.code == 17 => {
                            let after = transfer::cross_back(path, original, before, journal)?;
                            (before == *stamp).then_some(after)
                        }
                        other => {
                            other?;
                            before
                                .after_rename(original)
                                .ok()
                                .filter(|now| before == *stamp && now.same_data(stamp))
                        }
                    }
                };
                if let (Some(previous), Some(current)) = (previous, current) {
                    versions.insert(original.clone(), (*previous, current));
                }
                Ok(Some(original.clone()))
            }
            Self::Recreate {
                template, identity, ..
            } => {
                if let Some((from, stamp)) = template {
                    stamp.check(from, false)?;
                    directory(from, path)?;
                } else {
                    fs::create_dir(path).map_err(|e| io_error(path, e))?;
                }
                let _ = identity.set(Stamp::of(path)?);
                Ok(Some(path.to_owned()))
            }
            Self::DirectoryTimes {
                meta,
                identity,
                previous,
                ..
            } => {
                let current = identity
                    .get()
                    .ok_or_else(|| fail(path, Reason::InUse, 32))?
                    .set_folder_meta(path, meta)?;
                versions.insert(path.to_owned(), (*previous, current));
                Ok(None)
            }
            Self::Restore(_, ticket) => {
                if entry(path)?.is_some() {
                    return Err(fail(path, Reason::NameTaken, 183));
                }
                recycle::restore(path, ticket)?;
                Ok(Some(path.to_owned()))
            }
        }
    }
}
