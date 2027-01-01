//! The calling application keeps its common dialog, file types and overwrite prompts.
//! Only a final, matching Trellis answer can activate its original button.
mod dialog;
mod registry;
pub(crate) use registry::whale_page;

use crate::WindowId;
use crate::file_window::Clip;
use crate::pump::Watch;
use crate::windows::{Process, process_of};
use crate::workspace::link::Identity;
use dialog::{Dialog, Kind};
use registry::Browsers;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, HSTRING};

// A cold common dialog can spend seconds initializing offscreen. Time
// spent there must not consume the whole visible handoff interval.
const STARTUP: Duration = Duration::from_secs(6);
const VISIBLE: Duration = Duration::from_secs(2);

fn handoff_deadline(began: Instant, first_visible: Option<Instant>) -> Instant {
    let end = began + STARTUP;
    first_visible.map_or(end, |shown| end.min(shown + VISIBLE))
}

/// Dialogs are owned windows, so most of them never appear on the taskbar.
/// Follow foreground changes on the same pump that owns the folder setting.
pub(crate) struct Dialogs {
    pub program: PathBuf,
    _watch: Watch,
    _early: Watch,
    open: HashMap<WindowId, (Visit, thread::Thread)>,
    registered: Arc<OnceLock<Browsers>>,
}

// Resolve registrations off the input thread, before a first file dialog
// needs them. A failed worker launch still has the on-demand path.
fn registrations() -> Arc<OnceLock<Browsers>> {
    let set = Arc::new(OnceLock::new());
    let worker = set.clone();
    let _ = thread::Builder::new()
        .name("browser registrations".into())
        .spawn(move || {
            worker.get_or_init(Browsers::read);
        });
    set
}

impl Dialogs {
    pub fn watch(window: HWND, program: PathBuf) -> Option<Self> {
        if !program.is_absolute()
            || !program
                .file_name()?
                .eq_ignore_ascii_case("tsuta-trellis.exe")
        {
            return None;
        }
        let events = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_DIALOGSTART, EVENT_SYSTEM_DIALOGEND),
        ];
        let watch = Watch::new(window, 0, &events);
        watch.is_complete(events.len()).then(|| Self {
            program,
            _watch: watch,
            _early: Watch::created_dialogs(window),
            open: HashMap::new(),
            registered: registrations(),
        })
    }

    /// The shell has reported an association change. Do not interrupt a
    /// pending native confirmation or forget an already dismissed picker.
    pub fn associations_changed(&mut self) {
        self.registered = registrations();
    }

    pub fn event(&mut self, event: u32, id: WindowId) {
        if event == EVENT_SYSTEM_DIALOGEND {
            self.open.remove(&id);
            return;
        }
        if !matches!(
            event,
            EVENT_SYSTEM_FOREGROUND | EVENT_SYSTEM_DIALOGSTART | EVENT_OBJECT_CREATE
        ) || !dialog::announced(id)
        {
            return;
        }
        if event == EVENT_OBJECT_CREATE && !dialog::starting_in_front(id) {
            return;
        }
        self.open
            .retain(|window, (visit, _)| visit.still_here(*window));
        if let Some((_, worker)) = self.open.get(&id) {
            // Save As can acquire focus just before its first frame. Wake the
            // existing observer instead of waiting out its polling interval.
            worker.unpark();
            return;
        }
        if self.open.len() >= 8 {
            return;
        }
        let Some(visit) = Visit::new(id) else { return };
        let key = Arc::downgrade(&visit.key);
        let pid = visit.process;
        let program = self.program.clone();
        let registered = self.registered.clone();
        // No process queries, registry enumeration or interprocess messages
        // on the shortcut thread. Remember even a dismissal until the dialog
        // closes: returning from Trellis must not start another picker.
        if let Ok(worker) = thread::Builder::new()
            .name("app file choice".into())
            .spawn(move || {
                let _ = offer(id, pid, &program, &key, &registered);
            })
        {
            self.open.insert(id, (visit, worker.thread().clone()));
        }
    }
}

/// The same lifetime signal as the folder chooser. Disabling the integration,
/// losing the application or shutting down must also dismiss its companion.
struct Visit {
    thread: u32,
    process: u32,
    key: Arc<String>,
    mutex: HANDLE,
    began: Instant,
}

impl Visit {
    fn new(id: WindowId) -> Option<Self> {
        let mut process = 0;
        let thread = unsafe { GetWindowThreadProcessId(id.handle(), Some(&mut process)) };
        if thread == 0 || process == 0 || process == std::process::id() {
            return None;
        }
        let key = Arc::new(format!(r"Local\TsutaWin-choose-{:?}", GUID::new().ok()?));
        let mutex = unsafe { CreateMutexW(None, true, &HSTRING::from(key.as_str())) }.ok()?;
        Some(Self {
            thread,
            process,
            key,
            mutex,
            began: Instant::now(),
        })
    }

    fn still_here(&self, id: WindowId) -> bool {
        let mut process = 0;
        let thread = unsafe { GetWindowThreadProcessId(id.handle(), Some(&mut process)) };
        thread == self.thread
            && process == self.process
            && (self.began.elapsed() < STARTUP || unsafe { IsWindowVisible(id.handle()) }.as_bool())
    }
}

impl Drop for Visit {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.mutex);
            let _ = CloseHandle(self.mutex);
        }
    }
}

fn session(pid: u32) -> Option<u32> {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(pid, &mut session) }.ok()?;
    Some(session)
}

/// Verify the image that actually created the dialog, not just the name or
/// icon of the program in front of it. A browser may run this in a separate
/// instance of its executable. Never trust an arbitrary app with a browser owner.
fn caller(id: WindowId, pid: u32) -> Option<(Process, PathBuf)> {
    if process_of(id.handle()) != pid || session(pid)? != session(std::process::id())? {
        return None;
    }
    let process = Process::open(pid)?;
    let caller = Identity::of(process.0).ok()?;
    let own = Identity::own().ok()?;
    if caller.user.is_empty() || caller != own || !caller.is_welcome(&own) {
        return None;
    }
    let program = process.path()?;
    if !program.is_absolute() {
        return None;
    }
    Some((process, program))
}

/// An application can delegate Save As to a separate instance of its executable.
/// Check both processes off the input thread and pin the owner's identity.
struct DialogOwner {
    window: HWND,
    pid: u32,
    process: Process,
}

impl DialogOwner {
    fn verified(id: WindowId, dialog_pid: u32, image: &Path) -> Option<Self> {
        let window = dialog::front_owner(id)?;
        let pid = process_of(window);
        if pid == dialog_pid {
            return None;
        }
        let (process, program) = caller(window.into(), pid)?;
        (program == image).then_some(Self {
            window,
            pid,
            process,
        })
    }

    fn matches(&self, owner: HWND) -> bool {
        self.window == owner && self.pid == process_of(owner) && self.process.started().is_some()
    }
}

fn offer(
    id: WindowId,
    pid: u32,
    program: &Path,
    key: &Weak<String>,
    registered: &OnceLock<Browsers>,
) -> Option<()> {
    let began = Instant::now();
    let mut shown = unsafe { IsWindowVisible(id.handle()) }
        .as_bool()
        .then_some(began);
    let (process, image) = caller(id, pid)?;
    if image == program {
        return None;
    }
    let born = process.started()?;
    let broker = DialogOwner::verified(id, pid, &image);
    let mut cover = None;
    let dialog = loop {
        // An app can change focus or finish decorating the window
        // during creation. Allow the original window to settle, but never
        // restart a chooser after it was actually offered.
        let now = Instant::now();
        if shown.is_none() && unsafe { IsWindowVisible(id.handle()) }.as_bool() {
            shown = Some(now);
        }
        if key.strong_count() == 0
            || process_of(id.handle()) != pid
            || now >= handoff_deadline(began, shown)
        {
            return None;
        }
        // The foreground notification can precede the first Show. Cover
        // only a matching file dialog, before any synchronous text reads.
        if cover.is_none() && Dialog::preparing(id, pid, broker.as_ref()) {
            cover = Clip::new(id);
            if cover.is_none() && dialog::candidate(id) {
                return None;
            }
        }
        if cover.as_ref().is_some_and(|clip| !clip.ensure()) {
            return None;
        }
        if cover.is_some()
            && let Some(dialog) = Dialog::read(id)
            && dialog.process == pid
            && dialog.present()
            && process.started()? == born
        {
            break dialog;
        }
        thread::park_timeout(Duration::from_millis(match began.elapsed().as_millis() {
            0..=250 => 4,
            251..=600 => 12,
            _ => 45,
        }));
    };
    let clip = cover?;
    let signal = key.upgrade()?.as_ref().clone();
    // Registration controls the web upload warning only. Ordinary Windows
    // file dialogs have the same ownership and confirmation requirements.
    let web = registered.get_or_init(Browsers::read).contains(&image);
    // Registration lookup can outlive the initial layout. Before starting
    // the companion, verify the same dialog and its input guard once more.
    if key.strong_count() == 0
        || !dialog.present()
        || !clip.ready_for_picker()
        || Instant::now() >= handoff_deadline(began, shown)
    {
        return None;
    }
    let decision = choose(program, &dialog, &signal, web)?;
    // The installed chooser has closed. If someone else has the foreground,
    // never pull it back or write into a background window.
    let end = Instant::now() + Duration::from_millis(160);
    while unsafe { GetForegroundWindow() } != id.handle() && Instant::now() < end {
        thread::sleep(Duration::from_millis(10));
    }
    let valid = || key.strong_count() != 0 && clip.active() && process.started() == Some(born);
    dialog.finish(decision, valid)
}

#[derive(Debug, PartialEq)]
enum Decision {
    Confirm(String),
    Cancel,
}

/// A 0.3.4 picker only meant "fill in this name". Its array, a crashed
/// process, a Windows fallback or an answer for another mode never commits.
fn decode(kind: Kind, data: &[u8]) -> Option<Decision> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Reply {
        action: String,
        paths: Vec<PathBuf>,
    }
    let Reply { action, paths } = serde_json::from_slice(data).ok()?;
    match (kind, action.as_str()) {
        (_, "cancel") if paths.is_empty() => Some(Decision::Cancel),
        (Kind::Files, "open") | (Kind::Save, "save") | (Kind::Folder, "folder") => {
            answer(kind, &paths).map(Decision::Confirm)
        }
        _ => None,
    }
}

fn choose(program: &Path, dialog: &Dialog, signal: &str, web: bool) -> Option<Decision> {
    let mut cmd = Command::new(program);
    cmd.arg("--browser-picker")
        .arg(match dialog.kind {
            Kind::Files => "open-confirm",
            Kind::Folder => "folder-confirm",
            Kind::Save => "save-confirm",
        })
        .arg("--owner")
        .arg(dialog.window.0.to_string())
        .env("TSUTA_FOLDER_QUESTION", signal)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if !web {
        cmd.args(["--context", "app"]);
        if let Some(label) = &dialog.file_type {
            cmd.arg("--file-type").arg(label);
        }
    }
    if let Some(folder) = &dialog.directory {
        cmd.arg("--start").arg(folder);
    }
    if dialog.kind == Kind::Save
        && !dialog.original.is_empty()
        && !dialog.original.contains(['\\', '/', ':', '"', '\r', '\n'])
    {
        cmd.arg("--name").arg(&dialog.original);
    }
    let mut child = cmd.spawn().ok()?;
    let _ = unsafe { AllowSetForegroundWindow(child.id()) };
    let mut data = Vec::new();
    let read = child.stdout.take()?.take(512 * 1024).read_to_end(&mut data);
    let status = child.wait().ok()?;
    read.ok()?;
    if !status.success() || data.len() == 512 * 1024 {
        return None;
    }
    decode(dialog.kind, &data)
}

/// Windows treats quotes as separators when the dialog accepts several files.
/// The application itself decides whether that many files and those types are OK.
fn answer(kind: Kind, paths: &[PathBuf]) -> Option<String> {
    let first = paths.first()?;
    if paths.len() > 1 && kind != Kind::Files {
        return None;
    }
    let mut value = String::new();
    for path in paths {
        let text = path.to_str()?;
        if !path.is_absolute()
            || path.parent() != first.parent()
            || text.contains(['"', '\0', '\n', '\r', '*', '?'])
            || path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
            || (kind != Kind::Folder && path.file_name().is_none())
        {
            return None;
        }
        if paths.len() == 1 {
            value.push_str(text);
        } else {
            if !value.is_empty() {
                value.push(' ');
            }
            value.push('"');
            value.push_str(text);
            value.push('"');
        }
    }
    (value.encode_utf16().count() < 32_767).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cold_creation_does_not_extend_an_already_visible_dialog() {
        let start = Instant::now();
        let cold = start + Duration::from_millis(3800);
        assert_eq!(handoff_deadline(start, None), start + STARTUP);
        assert_eq!(handoff_deadline(start, Some(start)), start + VISIBLE);
        assert_eq!(handoff_deadline(start, Some(cold)), cold + VISIBLE);
        assert_eq!(
            handoff_deadline(start, Some(start + STARTUP)),
            start + STARTUP
        );
    }

    #[test]
    fn only_a_matching_final_answer_can_submit_or_cancel() {
        let open = br#"{"action":"open","paths":["C:\\a.txt"]}"#;
        assert_eq!(
            decode(Kind::Files, open),
            Some(Decision::Confirm(r"C:\a.txt".into()))
        );
        assert_eq!(decode(Kind::Save, open), None);
        assert_eq!(decode(Kind::Folder, open), None);
        for kind in [Kind::Files, Kind::Save, Kind::Folder] {
            assert_eq!(
                decode(kind, br#"{"action":"cancel","paths":[]}"#),
                Some(Decision::Cancel)
            );
            for bad in [
                "",
                r#"["C:\\a.txt"]"#,
                r#"{"action":"open","paths":[]}"#,
                r#"{"action":"cancel","paths":["C:\\a.txt"]}"#,
                r#"{"action":"cancel","paths":[],"unexpected":1}"#,
                r#"{"action":"open","paths":["C:\\*.txt"]}"#,
                r#"{"action":"open","paths":["C:\\a\\..\\b.txt"]}"#,
            ] {
                assert_eq!(decode(kind, bad.as_bytes()), None);
            }
        }
    }

    #[test]
    fn file_selection_preserves_full_paths_across_folders_and_languages() {
        let a: PathBuf = r"C:\내 자료\가 나.txt".into();
        let b: PathBuf = r"C:\내 자료\둘 2.txt".into();
        for kind in [Kind::Files, Kind::Save] {
            assert_eq!(
                answer(kind, std::slice::from_ref(&a)).as_deref(),
                a.to_str()
            );
        }
        assert_eq!(
            answer(Kind::Files, &[a, b]).as_deref(),
            Some(r#""C:\내 자료\가 나.txt" "C:\내 자료\둘 2.txt""#)
        );
        assert_eq!(
            answer(Kind::Folder, &[r"D:\".into()]).as_deref(),
            Some(r"D:\")
        );
    }

    #[test]
    fn ambiguous_or_truncated_picks_do_not_replace_the_native_value() {
        let two = &[r"D:\dir\a.txt".into(), r"D:\dir\b.txt".into()];
        for kind in [Kind::Save, Kind::Folder] {
            assert_eq!(answer(kind, two), None);
        }
        assert_eq!(answer(Kind::Files, &[]), None);
        assert_eq!(
            answer(Kind::Files, &[two[0].clone(), r"C:\dir\a.txt".into()]),
            None
        );
        for path in [
            r"local.txt",
            r"C:local.txt",
            r#""D:\a.txt""#,
            r#"D:\a"b.txt"#,
            "D:\\a\nb",
            "D:\\a\0b",
        ] {
            assert_eq!(answer(Kind::Files, &[path.into()]), None);
        }
        let wide = format!("C:\\{}", "📁".repeat(16382));
        assert_eq!(answer(Kind::Files, &[wide.into()]), None);
    }
}
