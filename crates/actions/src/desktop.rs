//! The desktop menu may include code from other programs. Only the helper loads it.
mod created;
mod helper;
mod wire;
use std::io::{self, Read, Write};
use std::os::windows::{io::AsRawHandle, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, SyncSender},
};
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::{HANDLE, WAIT_TIMEOUT},
    System::Threading::{CREATE_NO_WINDOW, WaitForSingleObject},
    UI::WindowsAndMessaging::AllowSetForegroundWindow,
};

const SWITCH: &str = "--desktop-menu-items";
const LOADING: Duration = Duration::from_secs(4);

/// The desktop folder and the desktop-absolute names of selected icons.
/// An empty selection asks for the background menu.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub window: isize,
    pub x: i32,
    pub y: i32,
    pub folder: PathBuf,
    pub paths: Vec<PathBuf>,
}

/// Pixels are premultiplied BGRA, starting at the top left.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Icon {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub id: u32,
    pub text: String,
    pub verb: String,
    pub enabled: bool,
    pub checked: bool,
    pub line_before: bool,
    pub icon: Option<Icon>,
    pub children: Vec<Entry>,
}

impl Entry {
    /// The commands the bar can show in its own words.
    pub fn standard(&self) -> Option<&'static str> {
        match self.verb.as_str() {
            "open" => Some("open"),
            "openas" | "openwith" => Some("openas"),
            "runas" => Some("runas"),
            "cut" => Some("cut"),
            "copy" => Some("copy"),
            "paste" => Some("paste"),
            "rename" => Some("rename"),
            "delete" => Some("delete"),
            "properties" => Some("properties"),
            "refresh" => Some("refresh"),
            "undo" => Some("undo"),
            "new" => Some("new"),
            "newfolder" => Some("newfolder"),
            "newlink" | "newshortcut" => Some("newlink"),
            "view" | "viewlist" => Some("view"),
            "sort" | "sortby" => Some("sort"),
            "display" | "displaysettings" => Some("display"),
            "personalize" | "personalization" => Some("personalize"),
            _ => None,
        }
    }
}

/// Dropping the last copy dismisses the helper.
#[derive(Clone, Debug)]
pub struct Menu {
    pub items: Vec<Entry>,
    choice: SyncSender<Choice>,
    chosen: Arc<AtomicBool>,
}

struct Choice {
    id: u32,
    edit: Option<Box<dyn FnOnce(PathBuf) + Send>>,
}

fn find(items: &[Entry], test: impl Fn(&Entry) -> bool + Copy) -> Option<&Entry> {
    for item in items.iter().filter(|e| e.enabled) {
        if item.id != 0 && item.children.is_empty() && test(item) {
            return Some(item);
        }
        if let Some(child) = find(&item.children, test) {
            return Some(child);
        }
    }
    None
}

impl Menu {
    /// Hand a choice back to the process which understood it. Never waits for the command.
    pub fn invoke(&self, id: u32) -> bool {
        self.send(id, None)
    }

    /// Report the name chosen by a registered document handler on the pipe thread.
    pub fn invoke_and_edit(&self, id: u32, edit: impl FnOnce(PathBuf) + Send + 'static) -> bool {
        let document = self.items.iter().any(|item| {
            item.enabled
                && item.standard() == Some("new")
                && find(&item.children, |e| {
                    e.id == id && !matches!(e.standard(), Some("newfolder" | "newlink"))
                })
                .is_some()
        });
        if document {
            self.send(id, Some(Box::new(edit)))
        } else {
            self.invoke(id)
        }
    }

    fn send(&self, id: u32, edit: Option<Box<dyn FnOnce(PathBuf) + Send>>) -> bool {
        find(&self.items, |e| e.id == id).is_some()
            && !self.chosen.swap(true, Ordering::AcqRel)
            && self.choice.try_send(Choice { id, edit }).is_ok()
    }
}

fn start(program: &Path, switch: &str, verb: Option<&str>) -> io::Result<Child> {
    Command::new(program)
        .arg(switch)
        .args(verb)
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
}

// A broken handler must not hold up the caller or run after dismissal.
struct Loading(Option<Child>);
impl Drop for Loading {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
        }
    }
}

/// Called off the UI thread. The pipe reader may be inside a system call when
/// the deadline comes. Closing the child takes it out of that call.
pub fn read(request: &Request) -> io::Result<Menu> {
    read_for(request, None)
}

fn read_for(request: &Request, verb: Option<&str>) -> io::Result<Menu> {
    let data = wire::request(request)?;
    let mut child = start(&std::env::current_exe()?, SWITCH, verb)?;
    let mut input = child.stdin.take().expect("piped");
    let output = child.stdout.take().expect("piped");
    let mut process = Loading(Some(child));
    let (ready, answer) = mpsc::sync_channel(1);
    let (choice, chosen) = mpsc::sync_channel::<Choice>(1);
    let background = request.paths.is_empty().then(|| request.folder.clone());
    let (admit, guard) = mpsc::sync_channel::<Loading>(1);
    std::thread::Builder::new()
        .name("desktop menu".into())
        .spawn(move || {
            let items = wire::send(&mut input, &data)
                .and_then(|_| wire::receive(output))
                .and_then(|frame| {
                    wire::parse_menu(&frame).ok_or(io::ErrorKind::InvalidData.into())
                });
            let ok = items.is_ok();
            if ready.send(items).is_err() || !ok {
                return;
            }
            let Ok(mut process) = guard.recv() else {
                return;
            };
            let child = process.0.as_mut().expect("loaded");
            if let Ok(Choice { id, edit }) = chosen.recv() {
                let watch = edit
                    .zip(background.as_deref())
                    .and_then(|(edit, folder)| Some((edit, created::Watch::start(folder)?)));
                let _ = unsafe { AllowSetForegroundWindow(child.id()) };
                if input.write_all(&id.to_le_bytes()).is_ok() {
                    if let Some((edit, watch)) = watch {
                        let until = Instant::now() + LOADING;
                        if let Some(path) = watch.document(until)
                            && !matches!(child.try_wait(), Ok(Some(status)) if !status.success())
                        {
                            edit(path);
                        }
                    }
                    // A command may be waiting for the user in its own window.
                    process.0.take();
                    return;
                }
            }
            drop(input);
            if unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), 500) } != WAIT_TIMEOUT {
                process.0.take();
            }
        })?;
    let items = answer
        .recv_timeout(LOADING)
        .map_err(|_| io::ErrorKind::TimedOut)??;
    admit
        .send(Loading(process.0.take()))
        .map_err(|_| io::ErrorKind::BrokenPipe)?;
    Ok(Menu {
        items,
        choice,
        chosen: Arc::default(),
    })
}

/// Checking the advertised format never asks its owner to supply the files.
pub fn can_paste_files() -> bool {
    use windows::Win32::System::{DataExchange::IsClipboardFormatAvailable, Ole::CF_HDROP};
    unsafe { IsClipboardFormatAvailable(CF_HDROP.0.into()).is_ok() }
}

/// Make one folder with an unused name. The live desktop view can then edit it in place.
pub fn new_folder(parent: &Path) -> io::Result<PathBuf> {
    if !parent.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    crate::operations::create(parent, trellis_words::words().new_folder.as_ref())
        .map(|(_, path)| path)
        .map_err(|failure| io::Error::from_raw_os_error(failure.code as i32))
}

/// For a standard command chosen while the menu is still being read.
pub fn invoke(request: &Request, verb: &str) -> io::Result<()> {
    if matches!(verb, "cut" | "copy") && request.paths.iter().all(|p| p.is_absolute()) {
        return crate::clipboard::copy_now(&request.paths, verb == "cut").map_err(io::Error::other);
    }
    if verb == "newfolder" && request.paths.is_empty() {
        return new_folder(&request.folder).map(|_| ());
    }
    if !matches!(
        verb,
        "newlink"
            | "open"
            | "properties"
            | "openas"
            | "runas"
            | "cut"
            | "copy"
            | "paste"
            | "undo"
            | "delete"
    ) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let menu = read_for(request, Some(verb))?;
    let entry = find(&menu.items, |entry| {
        entry.standard() == Some(verb) || entry.verb == verb
    })
    .ok_or(io::ErrorKind::NotFound)?;
    menu.invoke(entry.id)
        .then_some(())
        .ok_or(io::ErrorKind::BrokenPipe.into())
}

/// Keep long selections off the process command line.
pub fn properties(trellis: &Path, paths: &[PathBuf]) -> io::Result<()> {
    if paths.is_empty() || paths.iter().any(|path| !path.is_absolute()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let bytes = wire::request(&Request {
        paths: paths.to_vec(),
        ..Request::default()
    })?;
    let mut child = start(trellis, "--properties", None)?;
    let _ = unsafe { AllowSetForegroundWindow(child.id()) };
    wire::send(child.stdin.take().expect("piped"), &bytes)
}

/// Called by Trellis only when the desktop asked for a Properties window.
pub fn property_paths() -> io::Result<Vec<PathBuf>> {
    let bytes = wire::receive(io::stdin().lock())?;
    wire::parse_request(&bytes)
        .map(|r| r.paths)
        .filter(|paths| !paths.is_empty() && paths.iter().all(|path| path.is_absolute()))
        .ok_or(io::ErrorKind::InvalidData.into())
}

/// After closing the detached card this process may own a native sheet.
pub fn windows_properties(paths: &[PathBuf]) -> windows::core::Result<()> {
    let _host = crate::menu::Host::install();
    crate::shell::open(paths, true)
}

/// Call first in the bar's main function.
pub fn serve() -> bool {
    let mut args = std::env::args_os().skip(1);
    if !args.next().is_some_and(|arg| arg == SWITCH) {
        return false;
    }
    let verb = args.next().and_then(|arg| arg.into_string().ok());
    let mut input = io::stdin().lock();
    if let Ok(bytes) = wire::receive(&mut input)
        && let Some(request) = wire::parse_request(&bytes)
    {
        let result = helper::run(&request, verb.as_deref(), |items| {
            let bytes = wire::menu(items).ok()?;
            wire::send(io::stdout().lock(), &bytes).ok()?;
            let mut id = [0; 4];
            input.read_exact(&mut id).ok()?;
            Some(u32::from_le_bytes(id))
        });
        if result.is_err() {
            std::process::exit(1);
        }
    }
    true
}

#[test]
fn a_choice_survives_cloning_the_menu_and_can_be_made_only_once() {
    let (choice, answer) = mpsc::sync_channel(1);
    let leaf = |id| Entry {
        id,
        enabled: true,
        ..Default::default()
    };
    let disabled = Entry {
        children: vec![leaf(4)],
        ..Default::default()
    };
    let menu = Menu {
        items: vec![leaf(2), disabled, leaf(6)],
        choice,
        chosen: Arc::default(),
    };
    let copy = menu.clone();
    assert!(!copy.invoke(0));
    assert!(!menu.invoke(4));
    assert!(copy.invoke(2));
    assert_eq!(answer.recv().unwrap().id, 2);
    assert!(!menu.invoke(6));
    drop(menu);
    drop(copy);
    assert!(answer.recv().is_err());
}

#[test]
fn only_new_document_commands_trigger_the_edit_callback() {
    let leaf = |id, verb: &str| Entry {
        id,
        enabled: true,
        verb: verb.to_owned(),
        ..Default::default()
    };
    let new = Entry {
        children: vec![leaf(2, "newfolder"), leaf(3, "newlink"), leaf(4, "")],
        ..leaf(0, "new")
    };
    for id in 1..=4 {
        let (choice, answer) = mpsc::sync_channel(1);
        let menu = Menu {
            items: vec![leaf(1, "open"), new.clone()],
            choice,
            chosen: Arc::default(),
        };
        assert!(menu.invoke_and_edit(id, |_| {}));
        let selected = answer.recv().unwrap();
        assert_eq!(selected.id, id);
        assert_eq!(selected.edit.is_some(), id == 4);
    }
}
