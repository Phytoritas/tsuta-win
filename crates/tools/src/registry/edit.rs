//! All writers, including file imports, leave inverse operations in the same journal.
use super::{
    key::{Path, bad_name, changed},
    permissions,
    value::Value,
};
use crate::admin::Result;
use windows::Win32::System::Registry::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    Ensure(Path),
    Create(Path),
    Remove(Path),
    Rename(Path, String),
    Value(Path, String, Option<Value>),
    Replace(Path, String, Option<Value>, Option<Value>),
    Permissions(Path, String, String),
}

pub enum Undo {
    DropKey(Path),
    MakeKey(Path),
    Rename(Path, String),
    Value(Path, String, Option<Value>, Option<Value>),
    Permissions(Path, String, Option<String>),
}

impl Undo {
    fn run(&self) -> Result<()> {
        match self {
            Self::DropKey(path) => path.delete_empty(),
            Self::MakeKey(path) => {
                if path.create()? {
                    Ok(())
                } else {
                    Err(changed())
                }
            }
            Self::Rename(path, old) => path.rename(old).map(|_| ()),
            Self::Value(path, name, old, expected) => {
                let key = path.open(KEY_QUERY_VALUE | KEY_SET_VALUE)?;
                if key.get(name)? != *expected {
                    return Err(changed());
                }
                key.set(name, old.as_ref())
            }
            Self::Permissions(path, old, expected) => {
                if let Some(expected) = expected
                    && permissions::read(path)? != *expected
                {
                    return Err(changed());
                }
                permissions::write(path, old)
            }
        }
    }
}

#[derive(Default)]
pub struct Journal(Vec<Undo>);

impl Journal {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    // Keep the unplayed part when a rollback fails. Never redo the part that succeeded.
    pub fn undo(&mut self) -> Result<()> {
        while let Some(edit) = self.0.last() {
            edit.run()?;
            self.0.pop();
        }
        Ok(())
    }

    pub fn apply(&mut self, edits: Vec<Edit>) -> Result<()> {
        for edit in edits {
            if let Err(e) = self.edit(edit) {
                return match self.undo() {
                    Ok(()) => Err(e),
                    Err(failed) => Err(format!("{e}\n{} {failed}", crate::frame::tr("실행 취소 실패", "Undo failed"))),
                };
            }
        }
        Ok(())
    }

    fn edit(&mut self, edit: Edit) -> Result<()> {
        match edit {
            Edit::Ensure(path) => {
                let mut at = Path { root: path.root, sub: String::new() };
                for name in path.sub.split('\\').filter(|s| !s.is_empty()) {
                    at = at.child(name)?;
                    if at.try_open(KEY_QUERY_VALUE)?.is_none() && at.create()? {
                        self.0.push(Undo::DropKey(at.clone()));
                    }
                }
            }
            Edit::Create(path) => {
                if !path.create()? {
                    return Err(changed());
                }
                self.0.push(Undo::DropKey(path));
            }
            Edit::Remove(path) => self.remove(path)?,
            Edit::Rename(path, name) => {
                let new = path.rename(&name)?;
                self.0.push(Undo::Rename(new, path.name().into()));
            }
            Edit::Value(path, name, value) => self.value(path, name, None, value)?,
            Edit::Replace(path, name, expected, value) => self.value(path, name, Some(expected), value)?,
            Edit::Permissions(path, old, text) => {
                if permissions::read(&path)? != old {
                    return Err(changed());
                }
                permissions::write(&path, &text)?;
                let applied = permissions::read(&path).ok();
                self.0.push(Undo::Permissions(path, old, applied));
            }
        }
        Ok(())
    }

    fn value(&mut self, path: Path, name: String, expected: Option<Option<Value>>, value: Option<Value>) -> Result<()> {
        let key = path.open(KEY_SET_VALUE | KEY_QUERY_VALUE)?;
        let old = key.get(&name)?;
        if expected.is_some_and(|v| v != old) {
            return Err(changed());
        }
        if old != value {
            key.set(&name, value.as_ref())?;
            self.0.push(Undo::Value(path, name, old, value));
        }
        Ok(())
    }

    fn remove(&mut self, path: Path) -> Result<()> {
        path.parent().ok_or_else(bad_name)?;
        if path.try_open(KEY_QUERY_VALUE)?.is_none() {
            return Ok(());
        }
        // Remove leaves first. Do not follow registry symbolic links or erase newly added children.
        let mut pending = vec![path];
        let mut snapshots = Vec::new();
        while let Some(path) = pending.pop() {
            let contents = path.list()?;
            for name in contents.children {
                pending.push(path.child(&name)?);
            }
            if contents.values.iter().any(|(name, v)| name.eq_ignore_ascii_case("SymbolicLinkValue") && v.kind == REG_LINK.0) {
                return Err(bad_name());
            }
            let acl = permissions::read(&path)?;
            snapshots.push((path, contents.values, acl));
        }
        for (path, values, acl) in snapshots.into_iter().rev() {
            let start = self.0.len();
            let key = path.open(KEY_SET_VALUE | KEY_QUERY_VALUE)?;
            for (name, value) in values {
                if key.get(&name)?.as_ref() != Some(&value) {
                    return Err(changed());
                }
                key.set(&name, None)?;
                self.0.push(Undo::Value(path.clone(), name, Some(value), None));
            }
            drop(key);
            path.delete_empty()?;
            self.0.insert(start, Undo::Permissions(path.clone(), acl, None));
            self.0.push(Undo::MakeKey(path));
        }
        Ok(())
    }
}
