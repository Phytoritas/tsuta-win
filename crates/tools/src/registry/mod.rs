//! Registry Editor.
mod edit;
mod file;
mod find;
mod key;
mod permissions;
mod screen;
mod value;

use crate::{admin::*, frame::*};
use edit::{Edit, Journal};
use key::{Contents, Path};
use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use value::Value;

pub fn open(args: &[OsString]) -> Result<Option<Box<dyn Tool>>> {
    let mut silent = false;
    let mut export = false;
    let mut rest = Vec::new();
    for arg in args {
        match arg.to_string_lossy().to_ascii_lowercase().as_str() {
            "/s" | "-s" => silent = true,
            "/e" | "-e" => export = true,
            "/m" | "-m" => (),
            _ => rest.push(arg),
        }
    }
    if export {
        let file = rest.first().ok_or_else(key::bad_name)?;
        let keys = match rest.get(1) {
            Some(key) => vec![Path::parse(&key.to_string_lossy())?],
            None => Path::roots().collect(),
        };
        file::export(&PathBuf::from(file), keys)?;
        return Ok(None);
    }
    if silent {
        if rest.is_empty() {
            return Err(key::bad_name());
        }
        let mut edits = Vec::new();
        for path in rest {
            edits.extend(file::read(&PathBuf::from(path))?);
        }
        if edits.iter().any(|e| matches!(e, Edit::Remove(_) | Edit::Value(_, _, None))) {
            tsuta_takeover::original(tsuta_takeover::Tool::Registry, args).map_err(msg)?;
        } else {
            Journal::default().apply(edits)?;
        }
        return Ok(None);
    }
    let mut editor = Editor::default();
    for arg in rest {
        if let Ok(key) = Path::parse(&arg.to_string_lossy()) {
            editor.path = key;
        } else {
            editor.imports.push(PathBuf::from(arg));
        }
    }
    Ok(Some(Box::new(editor)))
}

#[cfg(test)]
mod tests;

enum Reply {
    Listed(u64, Result<Contents>),
    Found(u64, Vec<find::Hit>),
    Finished(u64, find::Count),
    Imported(Result<Vec<Edit>>),
    Written(Journal, Result<()>, Path),
    Exported(Result<()>),
}

enum State {
    Loading,
    Values,
    Searching,
    Stopped,
    Results(find::Count),
    Saved,
    Error(String),
}

struct Editor {
    path: Path,
    address: String,
    query: String,
    keys: Vec<(Path, usize, bool)>,
    values: Vec<(String, Value)>,
    hits: Option<Vec<find::Hit>>,
    imports: Vec<PathBuf>,
    undo: Vec<Journal>,
    side: Rows,
    rows: Rows,
    serial: u64,
    stop: Option<Arc<AtomicBool>>,
    busy: bool,
    state: State,
    work: Work<Reply>,
    tree_width: f32,
    tree_focus: bool,
    select: Option<String>,
}

impl Default for Editor {
    fn default() -> Self {
        Self::at(Path::parse("HKCU").unwrap())
    }
}

impl Editor {
    fn at(path: Path) -> Self {
        Self {
            address: path.full(),
            path,
            query: String::new(),
            keys: Vec::new(),
            values: Vec::new(),
            hits: None,
            imports: Vec::new(),
            undo: Vec::new(),
            side: Rows::default(),
            rows: Rows::default(),
            serial: 0,
            stop: None,
            busy: false,
            state: State::Values,
            work: Work::default(),
            tree_width: 0.0,
            tree_focus: true,
            select: None,
        }
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Editor {
    fn cancel(&mut self) {
        if let Some(cancel) = self.stop.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.serial = self.serial.wrapping_add(1);
    }

    fn browse(&mut self, cx: &Context, path: Path, select: Option<String>) {
        self.cancel();
        self.path = path.clone();
        self.address = path.full();
        self.hits = None;
        self.select = select;
        self.values.clear();
        self.rows = Rows::default();
        self.tree(Vec::new());
        self.state = State::Loading;
        let serial = self.serial;
        self.work.run(cx, move || Reply::Listed(serial, path.list()));
    }

    fn tree(&mut self, children: Vec<String>) {
        self.keys.clear();
        for root in Path::roots() {
            let active = root.root == self.path.root;
            self.keys.push((root.clone(), 0, active));
            if !active {
                continue;
            }
            let mut key = root;
            let mut depth = 0;
            for name in self.path.sub.split('\\').filter(|s| !s.is_empty()) {
                depth += 1;
                key = key.child(name).unwrap();
                self.keys.push((key.clone(), depth, true));
            }
            self.side.show(self.keys.len() - 1);
            for name in &children {
                if let Ok(path) = key.child(name) {
                    self.keys.push((path, depth + 1, false));
                }
            }
        }
    }

    fn search(&mut self, cx: &Context) {
        self.cancel();
        if self.query.is_empty() {
            self.browse(cx, self.path.clone(), None);
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.stop = Some(cancel.clone());
        self.hits = Some(Vec::new());
        self.tree_focus = false;
        self.rows = Rows::default();
        self.state = State::Searching;
        let (serial, query, out) = (self.serial, self.query.clone(), self.work.sender(cx));
        let width = cx.area.w as usize;
        self.work.run(cx, move || {
            let count =
                find::search(Path::roots().collect(), &query, width, &cancel, |hits| out.post(Reply::Found(serial, hits)));
            Reply::Finished(serial, count)
        });
    }

    fn apply(&mut self, cx: &Context, edits: Vec<Edit>, target: Path) {
        self.busy = true;
        self.work.run(cx, move || {
            let mut journal = Journal::default();
            let result = journal.apply(edits);
            Reply::Written(journal, result, target)
        });
    }

    fn import(&mut self, cx: &Context, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        self.busy = true;
        self.work.run(cx, move || {
            Reply::Imported((|| {
                let mut all = Vec::new();
                for path in files {
                    all.extend(file::read(&path)?);
                }
                Ok(all)
            })())
        });
    }

    fn replies(&mut self, cx: &Context) {
        while let Some(reply) = self.work.receive() {
            match reply {
                Reply::Listed(serial, result) if self.serial == serial => match result {
                    Ok(mut data) => {
                        data.children.sort_by_cached_key(|s| s.to_lowercase());
                        data.values.sort_by_cached_key(|v| v.0.to_lowercase());
                        self.tree(data.children);
                        self.values = data.values;
                        if let Some(name) = self.select.take()
                            && let Some(i) = self.values.iter().position(|v| v.0 == name)
                        {
                            self.rows.show(i);
                        }
                        self.state = State::Values;
                    }
                    Err(e) => self.state = State::Error(e),
                },
                Reply::Found(serial, new) if self.serial == serial => {
                    let hits = self.hits.as_mut().unwrap();
                    hits.extend(new);
                    self.state = State::Searching;
                }
                Reply::Finished(serial, count) if self.serial == serial => {
                    self.stop = None;
                    self.state = State::Results(count);
                }
                Reply::Written(journal, result, path) => {
                    self.busy = false;
                    if !journal.is_empty() {
                        self.undo.push(journal);
                    }
                    match result {
                        Ok(()) => self.browse(cx, path, None),
                        Err(e) => {
                            failed(cx, &e);
                            self.browse(cx, self.path.clone(), None);
                        }
                    }
                }
                Reply::Imported(result) => {
                    self.busy = false;
                    match result {
                        Err(e) => failed(cx, &e),
                        Ok(edits) => {
                            let mut names = Vec::new();
                            for edit in &edits {
                                match edit {
                                    Edit::Remove(path) => names.push(format!("− {}", path.full())),
                                    Edit::Ensure(path) => names.push(path.full()),
                                    Edit::Value(path, name, None) => names.push(format!("− {} · {}", path.full(), name)),
                                    _ => (),
                                }
                            }
                            if cx.confirm(tr("레지스트리에 적용할까요?", "Apply registry changes?"), &names.join("\n"))
                            {
                                self.apply(cx, edits, self.path.clone());
                            }
                        }
                    }
                }
                Reply::Exported(result) => {
                    self.busy = false;
                    match result {
                        Ok(()) => self.state = State::Saved,
                        Err(e) => failed(cx, &e),
                    }
                }
                _ => (),
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn fixture() -> Box<dyn Tool> {
    let path = Path::parse(r"HKCU\Software\Example").unwrap();
    let mut view = Editor::at(path);
    view.tree(vec!["Fonts".into(), "Interface".into(), "Settings".into()]);
    view.values = vec![
        ("".into(), Value::parse(1, "Example", false).unwrap()),
        ("WindowScale".into(), Value::parse(4, "125", false).unwrap()),
        ("Paths".into(), Value::parse(7, "One\r\nTwo", false).unwrap()),
        ("Sample".into(), Value::parse(3, "00 20 5F 7C", false).unwrap()),
    ];
    Box::new(view)
}
