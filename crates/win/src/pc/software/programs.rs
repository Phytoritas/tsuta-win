//! Bind only the Programs and Features namespace. The shell supplies both the item and
//! its own operation. No selected name, URL or registry string is ever used to start a process.
use super::{Applications, Identity, Software, Verb, date, registry, verb, verify};
use std::{io, thread};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IDispatch,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{Folder, FolderItem, FolderItem2, FolderItemVerb, IShellDispatch, Shell};
use windows::core::{BSTR, Error, Interface};

const PROGRAMS: &str = "shell:::{7b81be6a-ce2b-4676-a29e-eb907a5126c5}";

fn failure(error: Error) -> io::Error {
    match error.code().0 as u32 {
        0x80004004 => io::Error::from_raw_os_error(1223), // E_ABORT
        code if code >> 16 == 0x8007 => io::Error::from_raw_os_error((code & 0xffff) as i32),
        _ => io::Error::other("Windows could not open the selected program operation"),
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

// The shared errands worker may already be multithreaded. No COM pointers leave this apartment.
fn with_folder<T: Send>(visit: impl FnOnce(&Folder) -> io::Result<T> + Send) -> io::Result<T> {
    thread::scope(|scope| {
        thread::Builder::new()
            .name("programs-and-features".into())
            .spawn_scoped(scope, move || {
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().map_err(failure)?;
                let _apartment = Apartment;
                let shell: IShellDispatch = unsafe { CoCreateInstance(&Shell, None, CLSCTX_INPROC_SERVER) }.map_err(failure)?;
                let folder = unsafe { shell.NameSpace(&VARIANT::from(PROGRAMS)) }.map_err(failure)?;
                visit(&folder)
            })?
            .join()
            .map_err(|_| io::Error::other("The Programs and Features worker stopped"))?
    })
}

pub(super) fn list(registrations: &registry::Inventory) -> io::Result<Vec<Software>> {
    with_folder(|folder| {
        let mut apps = Applications::default();
        let items = unsafe { folder.Items() }.map_err(failure)?;
        for index in 0..unsafe { items.Count() }.map_err(failure)? {
            let item = unsafe { items.Item(&VARIANT::from(index)) }.map_err(failure)?;
            let name = text(unsafe { item.Name() })?;
            if !name.is_empty() {
                // A damaged entry must not disable operations on every other program.
                // Keep the name visible without giving this row a shell identity.
                let row = read(folder, &item, &name, registrations)
                    .map(|(row, _)| row)
                    .unwrap_or_else(|_| Software::sample(&name, "", ""));
                apps.add(row);
            }
        }
        Ok(apps.0.into_values().collect())
    })
}

pub(super) fn invoke(selected: &Software, what: Verb) -> io::Result<()> {
    with_folder(|folder| {
        let items = unsafe { folder.Items() }.map_err(failure)?;
        let mut found = None;
        let wanted = selected.key();
        for index in 0..unsafe { items.Count() }.map_err(failure)? {
            let item = unsafe { items.Item(&VARIANT::from(index)) }.map_err(failure)?;
            let name = text(unsafe { item.Name() })?;
            if name.to_lowercase() != wanted.0 {
                continue;
            }
            let info = details(folder, &item, &name)?;
            if info.0.key() != wanted {
                continue;
            }
            if found.is_some() {
                return Err(io::ErrorKind::NotFound.into());
            }
            found = Some(item);
        }
        let item = found.ok_or(io::ErrorKind::NotFound)?;
        let registrations = registry::read();
        let name = text(unsafe { item.Name() })?;
        let (current, verbs) = read(folder, &item, &name, &registrations)?;
        verify(selected, &current, what)?;
        let chosen = verbs.iter().find(|(kind, _, _)| *kind == what).ok_or(io::ErrorKind::Unsupported)?;
        // Invoke the actual freshly enumerated verb, not a string or the default action.
        unsafe { chosen.2.DoIt() }.map_err(failure)
    })
}

fn text(result: windows::core::Result<BSTR>) -> io::Result<String> {
    let value = result.map_err(failure)?;
    String::from_utf16(&value).map(|s| s.trim().to_owned()).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn details(folder: &Folder, item: &FolderItem, name: &str) -> io::Result<(Software, String, String)> {
    let item = VARIANT::from(item.cast::<IDispatch>().map_err(failure)?);
    let column = |index| text(unsafe { folder.GetDetailsOf(&item, index) });
    let row = Software::sample(name, &column(1)?, &column(4)?);
    Ok((row, column(2)?, column(3)?))
}

type Action = (Verb, String, FolderItemVerb);

fn actions(item: &FolderItem) -> io::Result<Vec<Action>> {
    let verbs = unsafe { item.Verbs() }.map_err(failure)?;
    let mut actions = Vec::new();
    for index in 0..unsafe { verbs.Count() }.map_err(failure)? {
        let operation = unsafe { verbs.Item(&VARIANT::from(index)) }.map_err(failure)?;
        let label = text(unsafe { operation.Name() })?;
        if let Some(kind) = verb(&label) {
            actions.push((kind, label, operation));
        }
    }
    Ok(actions)
}

fn read(
    folder: &Folder,
    item: &FolderItem,
    name: &str,
    registrations: &registry::Inventory,
) -> io::Result<(Software, Vec<Action>)> {
    let (mut row, installed, size) = details(folder, item, name)?;
    let registration =
        registrations.get(&row.key()).filter(|(app, _)| app.publisher == row.publisher && app.version == row.version);
    if let Some((app, _)) = registration {
        row.installed.clone_from(&app.installed);
        row.size_kib = app.size_kib;
    }
    if row.installed.is_empty() {
        row.installed = date(&installed.replace(['\u{200e}', '\u{200f}'], "")).unwrap_or_default();
    }
    if row.size_kib.is_none() && !size.is_empty() {
        row.size_kib = item
            .cast::<FolderItem2>()
            .ok()
            .and_then(|item| unsafe { item.ExtendedProperty(&BSTR::from("System.Size")) }.ok())
            .and_then(|value| u64::try_from(&value).ok())
            .filter(|&bytes| bytes > 0)
            .map(|bytes| bytes.div_ceil(1024));
    }
    let path = text(unsafe { item.Path() }).unwrap_or_default();
    let actions = actions(item).unwrap_or_default();
    let mut verbs: Vec<_> = actions.iter().map(|(kind, label, _)| (*kind, label.clone())).collect();
    verbs.sort();
    row.authorize(Identity { path, date: installed, size, registration: registration.and_then(|(_, id)| id.clone()), verbs });
    Ok((row, actions))
}
