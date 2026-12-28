//! Installed desktop apps. Only Windows' own Programs and Features verbs are actionable.
//! No command line, icon, or installer path is read from the registry.

mod programs;
mod registry;

use std::{collections::BTreeMap, io, sync::Mutex};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Software {
    pub name: String,
    pub detail: String,
    pub publisher: String,
    pub version: String,
    pub size_kib: Option<u64>,
    pub installed: String,
    pub can_remove: bool,
    pub can_change: bool,
    pub combined: bool,
    pub can_repair: bool,
    identity: Option<Identity>,
}

impl Software {
    /// An offscreen row has no authority, even if the caller changes a display flag.
    pub fn sample(name: &str, publisher: &str, version: &str) -> Self {
        let detail = [publisher, version].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
        Self {
            name: name.into(),
            detail,
            publisher: publisher.into(),
            version: version.into(),
            size_kib: None,
            installed: String::new(),
            can_remove: false,
            can_change: false,
            combined: false,
            can_repair: false,
            identity: None,
        }
    }

    fn key(&self) -> (String, String) {
        (self.name.to_lowercase(), self.detail.to_lowercase())
    }

    fn authorize(&mut self, identity: Identity) {
        if identity.path.trim().is_empty() {
            return;
        }
        let has = |what| identity.verbs.iter().filter(|(verb, _)| *verb == what).count() == 1;
        self.combined = has(Verb::Combined) && !has(Verb::Remove);
        self.can_remove = self.combined || has(Verb::Remove);
        self.can_change = !self.combined && has(Verb::Change);
        self.can_repair = has(Verb::Repair);
        self.identity = Some(identity);
    }

    fn disable(&mut self) {
        self.identity = None;
        self.can_remove = false;
        self.can_change = false;
        self.combined = false;
        self.can_repair = false;
    }

    fn permitted(&self, verb: Verb) -> bool {
        self.identity.is_some()
            && match verb {
                Verb::Combined => self.combined && self.can_remove,
                Verb::Remove => !self.combined && self.can_remove,
                Verb::Change => self.can_change,
                Verb::Repair => self.can_repair,
            }
    }
}

// FolderItem.Path can be just the display name. Match the complete row, registration
// when available, original size/date text and exact verb labels, never an ordinal.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    path: String,
    date: String,
    size: String,
    registration: Option<registry::Registration>,
    verbs: Vec<(Verb, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Verb {
    Remove,
    Combined,
    Change,
    Repair,
}

fn verb(label: &str) -> Option<Verb> {
    let text = label.trim().to_ascii_lowercase();
    let text = text.strip_suffix("...").or_else(|| text.strip_suffix('…')).unwrap_or(&text).trim_end();
    let text =
        ["(&u)", "(&c)", "(&e)", "(&r)"].into_iter().find_map(|suffix| text.strip_suffix(suffix)).unwrap_or(text).trim_end();
    if text.contains("&&") || text.matches('&').count() > 1 {
        return None;
    }
    match text.replace('&', "").as_str() {
        "제거" | "uninstall" | "remove" => Some(Verb::Remove),
        "제거/변경" | "uninstall/change" => Some(Verb::Combined),
        "변경" | "change" | "modify" => Some(Verb::Change),
        "복구" | "repair" => Some(Verb::Repair),
        _ => None,
    }
}

/// Called only when opening or refreshing the installed desktop apps page, on a worker.
pub fn software() -> Vec<Software> {
    let registrations = registry::read();
    match programs::list(&registrations) {
        Ok(rows) if !rows.is_empty() => rows,
        _ => registrations.into_values().map(|(row, _)| row).collect(),
    }
}

/// Success means Windows accepted the requested verb, not that the program was removed or changed.
pub fn manage_software(app: &Software, change: bool) -> io::Result<()> {
    let verb = if change {
        Verb::Change
    } else if app.combined {
        Verb::Combined
    } else {
        Verb::Remove
    };
    dispatch(app, verb)
}

pub fn repair_software(app: &Software) -> io::Result<()> {
    dispatch(app, Verb::Repair)
}

fn dispatch(app: &Software, verb: Verb) -> io::Result<()> {
    if !app.permitted(verb) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    exclusively(|| programs::invoke(app, verb))
}

// A pane can be closed and reopened while Windows is still handling an earlier verb.
// Never queue a second operation to be run after its confirmation has gone stale.
fn exclusively(invoke: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    static MANAGING: Mutex<()> = Mutex::new(());
    let _guard = match MANAGING.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::WouldBlock) => return Err(io::ErrorKind::ResourceBusy.into()),
        Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
    };
    invoke()
}

fn verify(selected: &Software, current: &Software, what: Verb) -> io::Result<()> {
    if selected != current || !current.permitted(what) {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(())
}

// Same names from distinct publishers and side-by-side versions remain separate.
// Two indistinguishable shell rows cannot safely authorize an operation on either one.
#[derive(Default)]
struct Applications(BTreeMap<(String, String), Software>);

impl Applications {
    fn add(&mut self, row: Software) {
        self.0.entry(row.key()).and_modify(Software::disable).or_insert(row);
    }
}

fn date(value: &str) -> Option<String> {
    let compact = if value.len() == 10 && value.as_bytes()[4] == b'-' && value.as_bytes()[7] == b'-' {
        value.replace('-', "")
    } else {
        value.to_owned()
    };
    if compact.len() != 8 || !compact.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let year: u16 = compact[..4].parse().ok()?;
    let month: u8 = compact[4..6].parse().ok()?;
    let day: u8 = compact[6..].parse().ok()?;
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    (year > 0 && (1..=days).contains(&day)).then(|| format!("{year:04}-{month:02}-{day:02}"))
}

#[cfg(test)]
mod tests;
