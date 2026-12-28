mod fresh;
mod locks;
mod naming;
mod rename;
mod undo;

use crate::{data, recycle, shell};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};
pub(crate) struct Temp(pub PathBuf);
impl Temp {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        // TEMP can hold a short name such as RUNNER~1, and Windows answers with full ones.
        let ground = std::env::temp_dir().canonicalize().unwrap();
        let ground = PathBuf::from(ground.to_str().unwrap().trim_start_matches(r"\\?\"));
        let path = ground.join(format!(
            "trellis-actions-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        if std::thread::panicking() {
            recycle::wait_on_failure();
        } else {
            // What an undo removed is in the bin of the person who runs the tests.
            restore_test_copies(self);
        }
        let root = self.0.canonicalize().unwrap();
        assert_eq!(
            root.parent().unwrap(),
            std::env::temp_dir().canonicalize().unwrap()
        );
        assert_eq!(root.file_name(), self.0.file_name());
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("trellis-actions-test-")
        );
        let start = Instant::now();
        while let Err(error) = fs::remove_dir_all(&root) {
            // A thread that ends or a virus scanner can still hold a file.
            assert!(start.elapsed() < Duration::from_secs(30), "{error}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn clipboard_formats() {
    let tmp = Temp::new();
    let _apt = shell::Apartment::enter().unwrap();
    let paths = [tmp.0.join("한글.txt"), tmp.0.join("한글.txt")];
    for path in &paths {
        fs::write(path, b"example").unwrap()
    }
    let items = paths.clone().map(|path| Item {
        path,
        folder: false,
    });
    for cut in [true, false] {
        let object = data::clipboard_object(&items, cut).unwrap();
        let files = data::files(&object).unwrap();
        assert_eq!(files.paths, paths);
        assert_eq!(files.cut, cut);
    }
}

#[test]
fn recycle_round_trip() {
    let tmp = Temp::new();
    let path = tmp.0.join("휴지통.txt");
    fs::write(&path, b"contents").unwrap();
    let ticket = recycle::recycle(&path).unwrap();
    assert!(!path.exists());
    recycle::restore(&path, &ticket).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"contents");
}
static TRASH: std::sync::Mutex<Vec<(PathBuf, recycle::Ticket)>> = std::sync::Mutex::new(Vec::new());
pub(crate) fn observe_undo(path: &std::path::Path, ticket: &recycle::Ticket) {
    TRASH
        .lock()
        .unwrap()
        .push((path.to_owned(), ticket.clone()));
}

use crate::{Actions, api::*};
use std::{
    ffi::OsString,
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
    sync::mpsc::{self, Receiver},
    time::Duration,
};

pub(crate) struct Client {
    pub(crate) actions: Actions,
    pub(crate) rx: Receiver<ActionEvent>,
}
impl Client {
    pub(crate) fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            actions: Actions::start(
                move |event| {
                    let _ = tx.send(event);
                },
                |_| {},
                None,
            ),
            rx,
        }
    }
    pub(crate) fn next(&self, id: ActionId) -> ActionStatus {
        loop {
            if let ActionEvent::Status(s) = self.rx.recv_timeout(Duration::from_secs(90)).unwrap()
                && s.id == id
            {
                assert_eq!(s.undoes.is_some(), s.kind == ActionKind::Undo);
                if !matches!(s.state, ActionState::Finished | ActionState::Cancelled) {
                    assert!(s.arrivals.is_empty() && s.stayed.is_empty() && s.removed.is_empty());
                }
                return s;
            }
        }
    }
    pub(crate) fn finish(&self, id: ActionId, choice: Option<Choice>) -> ActionStatus {
        loop {
            let s = self.next(id);
            match s.state {
                ActionState::Finished | ActionState::Cancelled => return s,
                ActionState::Asking(_) => self.actions.answer(
                    id,
                    Answer {
                        choice: choice.expect("unexpected question"),
                        for_all: true,
                    },
                ),
                _ => {}
            }
        }
    }
    pub(crate) fn success(&self, request: Request, choice: Option<Choice>) -> ActionStatus {
        let status = self.finish(self.actions.run(request), choice);
        assert_eq!(status.failures, Vec::new());
        assert_eq!(status.state, ActionState::Finished);
        assert_eq!(status.items_done, status.items_total);
        assert_eq!(status.bytes_done, status.bytes_total);
        status
    }
    pub(crate) fn undo(&self) -> ActionStatus {
        let status = self.finish(self.actions.undo_latest().unwrap(), None);
        assert_eq!(status.failures, Vec::new());
        status
    }
}
pub(crate) fn arrival(from: &Path, to: &Path) -> Arrival {
    Arrival {
        from: from.to_owned(),
        to: to.to_owned(),
        whole: true,
    }
}
fn folder_back(from: &Path, to: &Path) -> Arrival {
    Arrival {
        whole: false,
        ..arrival(from, to)
    }
}

fn tree_back(from: &Path, to: &Path) -> [Arrival; 4] {
    let file = r"middle\leaf\file.txt";
    [
        arrival(&from.join(file), &to.join(file)),
        folder_back(&from.join(r"middle\leaf"), &to.join(r"middle\leaf")),
        folder_back(&from.join("middle"), &to.join("middle")),
        folder_back(from, to),
    ]
}

fn copy(src: &Path, dst: &Path) -> Request {
    Request::Copy {
        sources: vec![src.to_owned()],
        into: dst.to_owned(),
    }
}
/// Another program changes the file. The clock of files moves in steps of 16 ms,
/// and a copy has the time of its source.
fn edit(file: &Path, content: &[u8]) {
    std::thread::sleep(std::time::Duration::from_millis(50));
    fs::write(file, content).unwrap();
}
pub(crate) fn dir(path: PathBuf) -> PathBuf {
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn conflict_and_recoverable_replace() {
    let tmp = Temp::new();
    let src = tmp.0.join("sample.txt");
    let into = dir(tmp.0.join("to"));
    let dst = into.join("sample.txt");
    fs::write(&src, b"source").unwrap();
    fs::write(&dst, b"existing").unwrap();
    let client = Client::new();
    let skipped = client.success(copy(&src, &into), Some(Choice::Skip));
    assert!(skipped.arrivals.is_empty() && skipped.stayed.is_empty());
    assert_eq!(fs::read(&dst).unwrap(), b"existing");
    let status = client.success(copy(&src, &into), Some(Choice::KeepBoth));
    assert_eq!(status.results, [into.join("sample (2).txt")]);
    assert_eq!(status.arrivals, [arrival(&src, &status.results[0])]);
    assert_eq!(fs::read(&status.results[0]).unwrap(), b"source");
    let id = client.actions.run(copy(&src, &into));
    loop {
        let status = client.next(id);
        match status.state {
            ActionState::Asking(question) => {
                assert!(question.recoverable);
                client.actions.answer(
                    id,
                    Answer {
                        choice: Choice::Replace,
                        for_all: false,
                    },
                );
                break;
            }
            ActionState::Finished => panic!("{status:?}"),
            _ => {}
        }
    }
    let replaced = client.finish(id, None);
    assert_eq!(replaced.failures, Vec::new());
    assert_eq!(replaced.arrivals, [arrival(&src, &dst)]);
    assert_eq!(fs::read(&dst).unwrap(), b"source");
    assert_eq!(
        fs::metadata(&src).unwrap().creation_time(),
        fs::metadata(&dst).unwrap().creation_time()
    );
    client.undo();
    assert_eq!(fs::read(&dst).unwrap(), b"existing");
    let ticket = {
        let mut trash = TRASH.lock().unwrap();
        let index = trash.iter().position(|(p, _)| p == &dst).unwrap();
        trash.remove(index).1
    };
    let recovered = tmp.0.join("undo-copy.txt");
    recycle::restore(&recovered, &ticket).unwrap();
    assert_eq!(fs::read(recovered).unwrap(), b"source");
}
#[test]
fn copy_preserves_streams_times_and_unpaired_surrogates() {
    let tmp = Temp::new();
    let src = dir(tmp
        .0
        .join("가")
        .join("긴경로".repeat(55))
        .join("연구".repeat(65)));
    let name = OsString::from_wide(&[0xd800, 0xac00, 0x41]);
    let file = src.join(&name);
    fs::write(&file, b"content").unwrap();
    let mut ads = file.as_os_str().to_owned();
    ads.push(":metadata");
    fs::write(&ads, b"stream").unwrap();
    let into = dir(tmp.0.join("복사"));
    let before = fs::metadata(&file).unwrap();
    let status = Client::new().success(copy(&src, &into), None);
    let folder = &status.results[0];
    let target = folder.join(name);
    let after = fs::metadata(&target).unwrap();
    assert_eq!(before.creation_time(), after.creation_time());
    assert_eq!(before.last_write_time(), after.last_write_time());
    assert_eq!(
        fs::metadata(&src).unwrap().last_write_time(),
        fs::metadata(folder).unwrap().last_write_time()
    );
    let mut ads = target.as_os_str().to_owned();
    ads.push(":metadata");
    assert_eq!(fs::read(ads).unwrap(), b"stream");
}
#[test]
fn merging_self_and_numbering() {
    let tmp = Temp::new();
    let src = dir(tmp.0.join("a.b"));
    let dst = dir(tmp.0.join("to"));
    let other = dir(dst.join("a.b"));
    fs::write(src.join("new"), b"content").unwrap();
    fs::write(other.join("prior"), b"original").unwrap();
    let client = Client::new();
    let merged = client.success(copy(&src, &dst), Some(Choice::Replace));
    assert_eq!(merged.arrivals, [arrival(&src, &other)]);
    assert_eq!(fs::read(other.join("prior")).unwrap(), b"original");
    assert_eq!(fs::read(other.join("new")).unwrap(), b"content");
    let same = client.success(copy(&src, &tmp.0), None);
    assert_eq!(same.results, [tmp.0.join("a.b (2)")]);
    let bad = client.finish(client.actions.run(copy(&src, &src)), None);
    assert_eq!(bad.failures[0].reason, Reason::IntoItself);
    let name = client.success(
        Request::NewFolder {
            parent: tmp.0.clone(),
            name: "a.b".into(),
        },
        None,
    );
    assert_eq!(name.results, [tmp.0.join("a.b (3)")]);
    assert!(name.arrivals.is_empty());
    client.undo();
    assert!(!name.results[0].exists());
}
#[test]
fn busy_file_does_not_damage_replacement_or_block_another_job() {
    let tmp = Temp::new();
    let src = tmp.0.join("file");
    let dst = dir(tmp.0.join("dst"));
    let target = dst.join("file");
    fs::write(&src, b"source").unwrap();
    fs::write(&target, b"existing").unwrap();
    let client = Client::new();
    let id = client.actions.run(copy(&src, &dst));
    loop {
        let s = client.next(id);
        if matches!(s.state, ActionState::Asking(_)) {
            break;
        }
        assert_ne!(s.state, ActionState::Finished)
    }
    client.success(
        Request::NewFolder {
            parent: tmp.0.clone(),
            name: "independent".into(),
        },
        None,
    );
    let _guard = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&src)
        .unwrap();
    client.actions.answer(
        id,
        Answer {
            choice: Choice::Replace,
            for_all: false,
        },
    );
    let result = client.finish(id, None);
    assert!(!result.failures.is_empty());
    assert_eq!(fs::read(&target).unwrap(), b"existing");
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 1);
}
#[test]
fn move_rename_recycle_and_undo_no_clobber() {
    let tmp = Temp::new();
    let file = tmp.0.join("before");
    let dst = dir(tmp.0.join("dst"));
    fs::write(&file, b"source").unwrap();
    let client = Client::new();
    let rename = client.success(
        Request::Rename {
            path: file.clone(),
            name: "after".into(),
        },
        None,
    );
    let renamed = tmp.0.join("after");
    assert_eq!(rename.arrivals, [arrival(&file, &renamed)]);
    assert_eq!(rename.results, std::slice::from_ref(&renamed));
    let moved = client.success(
        Request::Move {
            sources: vec![renamed.clone()],
            into: dst.clone(),
        },
        None,
    );
    assert_eq!(moved.arrivals, [arrival(&renamed, &dst.join("after"))]);
    assert!(!renamed.exists());
    fs::write(&renamed, b"replacement").unwrap();
    let result = client.finish(client.actions.undo_latest().unwrap(), None);
    assert_eq!(result.failures[0].reason, Reason::NameTaken);
    assert_eq!(fs::read(&renamed).unwrap(), b"replacement");
    fs::rename(&renamed, tmp.0.join("save")).unwrap();
    assert!(result.arrivals.is_empty());
    assert_eq!(
        client.undo().arrivals,
        [arrival(&dst.join("after"), &renamed)]
    );
    assert_eq!(client.undo().arrivals, [arrival(&renamed, &file)]);
    assert_eq!(fs::read(&file).unwrap(), b"source");
    let recycled = client.success(
        Request::Recycle {
            paths: vec![file.clone()],
        },
        None,
    );
    assert!(!file.exists());
    let restored = client.undo();
    assert!(recycled.arrivals.is_empty() && restored.arrivals.is_empty());
    assert_eq!(fs::read(file).unwrap(), b"source");
}
#[test]
fn changed_copy_is_not_undone() {
    let tmp = Temp::new();
    let source = tmp.0.join("original");
    fs::write(&source, b"apple").unwrap();
    let client = Client::new();
    let duplicate = client
        .success(copy(&source, &tmp.0), None)
        .results
        .remove(0);
    edit(&duplicate, b"peach");
    let result = client.finish(client.actions.undo_latest().unwrap(), None);
    assert_eq!(result.failures[0].reason, Reason::InUse);
    assert_eq!(fs::read(duplicate).unwrap(), b"peach");
}
#[test]
fn pause_resume_and_cancel() {
    let tmp = Temp::new();
    let source = tmp.0.join("block");
    fs::write(&source, b"file").unwrap();
    let dst = dir(tmp.0.join("dst"));
    let (tx, rx) = mpsc::channel();
    let owner = std::sync::Arc::new(std::sync::OnceLock::<Actions>::new());
    let handle = owner.clone();
    let actions = Actions::start(
        move |event| {
            if let ActionEvent::Status(ref s) = event
                && s.state == ActionState::Preparing
            {
                handle.get().unwrap().pause(s.id)
            }
            tx.send(event).unwrap();
        },
        |_| {},
        None,
    );
    owner.set(actions.clone()).ok().unwrap();
    let client = Client { actions, rx };
    for cancel in [true, false] {
        let id = client.actions.run(copy(&source, &dst));
        assert_eq!(client.next(id).state, ActionState::Preparing);
        assert_eq!(client.next(id).state, ActionState::Paused);
        if cancel {
            client.actions.cancel(id)
        } else {
            client.actions.resume(id)
        }
        let result = client.finish(id, None);
        assert_eq!(
            result.state,
            if cancel {
                ActionState::Cancelled
            } else {
                ActionState::Finished
            }
        );
        assert_eq!(dst.join("block").exists(), !cancel);
    }
}

fn set_created(path: &Path, created: std::time::SystemTime) {
    use std::os::windows::fs::FileTimesExt;
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES};
    fs::OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_created(created))
        .unwrap();
    assert_eq!(fs::metadata(path).unwrap().created().unwrap(), created);
}

fn listed(path: &Path) -> Doomed {
    Doomed {
        path: path.to_owned(),
        shown: Some(crate::native::directory_record(path).unwrap()),
    }
}

#[test]
fn delete_forever_checks_each_item_after_make_way() {
    trellis_words::Language::Korean.select();
    let root = Temp::new();
    let [good, folder, changed, missing, unlisted] =
        ["한글", "folder", "changed", "missing", "unlisted"].map(|name| root.0.join(name));
    let old = std::time::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
    for path in [&good, &folder, &changed, &missing, &unlisted] {
        fs::write(path, b"original").unwrap();
        set_created(path, old);
    }
    let items = vec![
        listed(&folder),
        listed(&good),
        listed(&changed),
        listed(&missing),
        Doomed {
            path: unlisted.clone(),
            shown: None,
        },
    ];
    let parent = root.0.clone();
    let (tx, rx) = mpsc::channel();
    let client = Client {
        actions: Actions::start(
            move |event| {
                tx.send(event).unwrap();
            },
            move |path| {
                assert_eq!(path.parent(), Some(parent.as_path()));
                if path.ends_with("folder") {
                    fs::remove_file(path).unwrap();
                    fs::create_dir(path).unwrap();
                    set_created(path, old);
                    fs::write(path.join("keep"), b"inside").unwrap();
                } else if path.ends_with("changed") {
                    set_created(path, old + Duration::from_secs(1));
                } else if path.ends_with("missing") {
                    fs::remove_file(path).unwrap();
                }
            },
            None,
        ),
        rx,
    };
    let status = client.finish(client.actions.run(Request::DeleteForever { items }), None);
    assert_eq!(status.state, ActionState::Finished);
    assert_eq!((status.items_done, status.items_total), (5, 5));
    assert_eq!(status.failures.len(), 3);
    for (failure, path) in status.failures.iter().zip([&folder, &changed]) {
        assert_eq!(&failure.path, path);
        assert_eq!(failure.reason, Reason::Changed);
        assert_eq!(
            failure.message,
            "목록에서 본 것과 다른 항목으로 바뀌어서 지우지 않았습니다."
        );
    }
    assert_eq!(status.failures[2].path, missing);
    assert_eq!(status.failures[2].reason, Reason::NotFound);
    assert!(!good.exists() && !unlisted.exists());
    assert_eq!(fs::read(folder.join("keep")).unwrap(), b"inside");
    assert_eq!(fs::read(changed).unwrap(), b"original");
    assert!(client.actions.undo_latest().is_none());
}

#[test]
fn delete_forever_detects_substitution_before_open() {
    let root = Temp::new();
    let path = root.0.join("selected");
    fs::write(&path, b"original").unwrap();
    let item = listed(&path);
    let (tx, rx) = mpsc::channel();
    let client = Client {
        actions: Actions::start(
            move |event| {
                let _ = tx.send(event);
            },
            |_| {
                crate::operations::BEFORE_DELETE_OPEN.set(Some(|path| {
                    fs::rename(path, path.with_file_name("saved")).unwrap();
                    fs::write(path, b"new").unwrap();
                    // Defeat NTFS creation time tunneling for this substitution.
                    set_created(
                        path,
                        std::time::UNIX_EPOCH + Duration::from_secs(1_500_000_000),
                    );
                }))
            },
            None,
        ),
        rx,
    };
    let id = client
        .actions
        .run(Request::DeleteForever { items: vec![item] });
    let status = client.finish(id, None);
    assert_eq!(status.failures[0].reason, Reason::Changed);
    assert_eq!(fs::read(path).unwrap(), b"new");
    assert_eq!(fs::read(root.0.join("saved")).unwrap(), b"original");
}

#[test]
fn delete_forever_uses_hard_link_directory_record() {
    let root = Temp::new();
    let original = root.0.join("original");
    let link = dir(root.0.join("another")).join("alias");
    fs::write(&original, b"keep").unwrap();
    fs::hard_link(&original, &link).unwrap();
    let item = listed(&link);
    set_created(
        &original,
        std::time::UNIX_EPOCH + Duration::from_secs(1_500_000_000),
    );
    let by_handle = fs::File::open(&original)
        .unwrap()
        .metadata()
        .unwrap()
        .creation_time();
    assert_eq!(listed(&link), item);
    assert_ne!(item.shown.unwrap().1, by_handle);
    Client::new().success(Request::DeleteForever { items: vec![item] }, None);
    assert!(!link.exists());
    assert_eq!(fs::read(original).unwrap(), b"keep");
}

#[test]
fn junction_is_never_walked() {
    let tmp = Temp::new();
    let source = dir(tmp.0.join("source"));
    let link = source.join("junction");
    let inside = dir(tmp.0.join("real"));
    let dest = dir(tmp.0.join("target"));
    fs::write(inside.join("keep"), b"outside").unwrap();
    let result=std::process::Command::new("powershell.exe")
        .args(["-NonInteractive","-NoProfile","-Command","$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:LINK_PATH -Target $env:LINK_TARGET | Out-Null"])
        .env("LINK_PATH",&link).env("LINK_TARGET",&inside)
        .output().unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    let client = Client::new();
    let status = client.success(copy(&source, &dest), None);
    assert_eq!(status.items_total, 2);
    let duplicate = dest.join("source").join("junction");
    assert_eq!(
        fs::read_link(&duplicate).unwrap(),
        fs::read_link(&link).unwrap()
    );
    set_created(
        &inside,
        std::time::UNIX_EPOCH + Duration::from_secs(1_500_000_000),
    );
    let item = listed(&duplicate);
    assert!(item.shown.unwrap().0);
    assert_ne!(item.shown, listed(&inside).shown);
    client.success(Request::DeleteForever { items: vec![item] }, None);
    assert!(fs::symlink_metadata(&duplicate).is_err());
    assert_eq!(fs::read(inside.join("keep")).unwrap(), b"outside");
    let into = client.finish(client.actions.run(copy(&inside, &link)), None);
    assert_eq!(into.failures[0].reason, Reason::IntoItself);
}

#[test]
fn cross_volume_commit_checks_alternate_streams() {
    let tmp = Temp::new();
    let path = tmp.0.join("data");
    let target = tmp.0.join("moved");
    fs::write(&path, b"contents").unwrap();
    fs::write(tmp.0.join("data:info"), b"ads").unwrap();
    crate::transfer::cross_back(
        &path,
        &target,
        crate::native::Stamp::of(&path).unwrap(),
        None,
    )
    .unwrap();
    assert!(!path.exists());
    assert_eq!(fs::read(target).unwrap(), b"contents");
    assert_eq!(fs::read(tmp.0.join("moved:info")).unwrap(), b"ads");
}

#[test]
fn moving_into_merged_folder_and_undo() {
    let tmp = Temp::new();
    let path = dir(tmp.0.join("source"));
    let parent = dir(tmp.0.join("dest"));
    let target = dir(parent.join("source"));
    fs::write(path.join("item"), b"contents").unwrap();
    fs::write(target.join("existing"), b"keep").unwrap();
    let original = fs::metadata(&path).unwrap().last_write_time();
    let client = Client::new();
    let moved = client.success(
        Request::Move {
            sources: vec![path.clone()],
            into: parent,
        },
        Some(Choice::Replace),
    );
    assert!(!path.exists());
    assert_eq!(moved.arrivals, [arrival(&path, &target)]);
    assert_eq!(
        client.undo().arrivals,
        [
            arrival(&target.join("item"), &path.join("item")),
            folder_back(&target, &path),
        ]
    );
    assert_eq!(fs::read(path.join("item")).unwrap(), b"contents");
    assert_eq!(fs::metadata(&path).unwrap().last_write_time(), original);
    assert_eq!(fs::read(target.join("existing")).unwrap(), b"keep");
}

#[test]
fn copying_directory_streams() {
    let tmp = Temp::new();
    let path = dir(tmp.0.join("source"));
    let parent = dir(tmp.0.join("dest"));
    fs::write(tmp.0.join("source:metadata"), b"directory stream").unwrap();
    Client::new().success(copy(&path, &parent), None);
    assert_eq!(
        fs::read(parent.join("source:metadata")).unwrap(),
        b"directory stream"
    );
}

#[test]
fn small_files_batch_reports_complete_results() {
    let temp = Temp::new();
    let source = dir(temp.0.join("small"));
    let into = dir(temp.0.join("target"));
    for i in 0u8..63 {
        fs::write(source.join(i.to_string()), [i; 4096]).unwrap();
    }
    let status = Client::new().success(copy(&source, &into), None);
    assert_eq!(status.items_total, 64);
    assert_eq!(status.bytes_total, 63 * 4096);
    for i in 0u8..63 {
        assert_eq!(
            fs::read(into.join("small").join(i.to_string())).unwrap(),
            [i; 4096]
        );
    }
}

#[test]
fn invalid_names_do_not_escape_parent() {
    let tmp = Temp::new();
    let parent = dir(tmp.0.join("nested"));
    let client = Client::new();
    for name in [r"..\outside", "NUL.txt", "invalid:stream", "name.", ".."] {
        let id = client.actions.run(Request::NewFolder {
            parent: parent.clone(),
            name: name.into(),
        });
        assert_eq!(
            client.finish(id, None).failures[0].reason,
            Reason::NameInvalid
        );
    }
    assert!(!tmp.0.join("outside").exists());
    assert!(client.actions.undo_latest().is_none());
}

#[test]
fn undo_identifies_each_of_the_last_64_same_kind_actions() {
    let tmp = Temp::new();
    let client = Client::new();
    assert!(client.actions.undo_latest().is_none());
    let mut ids = Vec::new();
    for i in 0..65 {
        let status = client.success(
            Request::NewFolder {
                parent: tmp.0.clone(),
                name: format!("folder-{i}").into(),
            },
            None,
        );
        ids.push(status.id);
    }
    assert!(client.actions.undo(ids[63]).is_none());
    for id in ids[1..].iter().rev() {
        let undo = client.actions.undo(*id).unwrap();
        let done = client.finish(undo, None);
        assert!(done.failures.is_empty());
        assert_eq!(done.undoes, Some(*id));
        assert!(client.actions.undo(*id).is_none());
    }
    assert!(client.actions.undo_latest().is_none());
    assert!(tmp.0.join("folder-0").is_dir());
    assert_eq!(fs::read_dir(&tmp.0).unwrap().count(), 1);
}

#[test]
fn chained_undo_of_rename_then_copy() {
    let tmp = Temp::new();
    let source = tmp.0.join("original");
    fs::write(&source, b"data").unwrap();
    let client = Client::new();
    let mut copied = client.success(copy(&source, &tmp.0), None);
    let file = copied.results.remove(0);
    let renamed = client.success(
        Request::Rename {
            path: file.clone(),
            name: "changed".into(),
        },
        None,
    );
    assert_eq!(client.undo().undoes, Some(renamed.id));
    assert_eq!(client.undo().undoes, Some(copied.id));
    assert!(!file.exists());
    let ticket = {
        let mut trash = TRASH.lock().unwrap();
        let index = trash.iter().position(|(p, _)| p == &file).unwrap();
        trash.remove(index).1
    };
    recycle::restore(&file, &ticket).unwrap();
    assert_eq!(fs::read(file).unwrap(), b"data");
}

#[test]
fn relative_symlinks_and_dangling_links_survive() {
    let root = Temp::new();
    let source = dir(root.0.join("links"));
    let target = dir(root.0.join("target"));
    std::os::windows::fs::symlink_file("missing", source.join("file-link")).unwrap();
    std::os::windows::fs::symlink_dir("..", source.join("loop")).unwrap();
    let status = Client::new().success(copy(&source, &target), None);
    assert_eq!(status.items_total, 3);
    let result = target.join("links");
    assert_eq!(
        fs::read_link(result.join("file-link")).unwrap(),
        Path::new("missing")
    );
    assert_eq!(fs::read_link(result.join("loop")).unwrap(), Path::new(".."));
}

#[test]
fn release_handles_before_rename_and_undo() {
    let temp = Temp::new();
    let before = dir(temp.0.join("A"));
    let after = temp.0.join("renamed");
    let nested = dir(before.join("B").join("C"));
    fs::write(nested.join("file"), b"content").unwrap();
    let caller = std::thread::current().id();
    let (tx, rx) = mpsc::channel();
    let (paths, releases) = mpsc::channel();
    let actions = Actions::start(
        move |e| {
            let _ = tx.send(e);
        },
        move |path| {
            assert_ne!(caller, std::thread::current().id());
            paths.send(path.to_owned()).unwrap();
        },
        None,
    );
    let client = Client { actions, rx };
    client.success(
        Request::Rename {
            path: before.clone(),
            name: "renamed".into(),
        },
        None,
    );
    assert_eq!(releases.try_recv().unwrap(), before);
    client.undo();
    assert_eq!(releases.try_recv().unwrap(), after);
    assert!(releases.try_recv().is_err());
    assert_eq!(fs::read(nested.join("file")).unwrap(), b"content");
}

#[test]
fn transient_sharing_violation_recovers_without_replaying_callback() {
    let temp = Temp::new();
    let source = temp.0.join("locked");
    fs::write(&source, b"data").unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&source)
        .unwrap();
    let (tx, rx) = mpsc::channel();
    let (paths, releases) = mpsc::channel();
    let client = Client {
        actions: Actions::start(
            move |e| {
                let _ = tx.send(e);
            },
            move |path| paths.send(path.to_owned()).unwrap(),
            None,
        ),
        rx,
    };
    let id = client.actions.run(Request::Rename {
        path: source.clone(),
        name: "result".into(),
    });
    assert_eq!(
        releases.recv_timeout(Duration::from_secs(3)).unwrap(),
        source
    );
    std::thread::sleep(Duration::from_millis(160));
    assert!(source.exists());
    drop(lock);
    let result = client.finish(id, None);
    assert_eq!(result.failures, Vec::new());
    assert!(releases.try_recv().is_err());
    assert_eq!(fs::read(temp.0.join("result")).unwrap(), b"data");
}

#[test]
fn persistent_sharing_violation_reports_in_use() {
    let temp = Temp::new();
    let source = temp.0.join("locked");
    fs::write(&source, b"data").unwrap();
    let _lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&source)
        .unwrap();
    let client = Client::new();
    let result = client.finish(
        client.actions.run(Request::Rename {
            path: source.clone(),
            name: "blocked".into(),
        }),
        None,
    );
    assert_eq!(result.failures[0].reason, Reason::InUse);
    assert_eq!(fs::read(&source).unwrap(), b"data");
    assert!(client.actions.undo_latest().is_none());
}

#[test]
fn release_existing_items_for_replacement_move_trash_and_delete() {
    let temp = Temp::new();
    let into = dir(temp.0.join("to"));
    let source = temp.0.join("data");
    let target = into.join("data");
    fs::write(&source, b"new").unwrap();
    fs::write(&target, b"old").unwrap();
    let (tx, rx) = mpsc::channel();
    let (paths, releases) = mpsc::channel();
    let client = Client {
        actions: Actions::start(
            move |e| {
                let _ = tx.send(e);
            },
            move |path| paths.send(path.to_owned()).unwrap(),
            None,
        ),
        rx,
    };
    client.success(
        Request::Move {
            sources: vec![source.clone()],
            into,
        },
        Some(Choice::Replace),
    );
    assert_eq!(releases.try_recv().unwrap(), source);
    assert_eq!(releases.try_recv().unwrap(), target);
    assert_eq!(fs::read(&target).unwrap(), b"new");
    client.undo();
    assert_eq!(releases.try_recv().unwrap(), target);
    assert_eq!(fs::read(&target).unwrap(), b"old");
    assert_eq!(fs::read(&source).unwrap(), b"new");
    client.success(
        Request::Recycle {
            paths: vec![source.clone()],
        },
        None,
    );
    assert_eq!(releases.try_recv().unwrap(), source);
    client.undo();
    assert_eq!(fs::read(&source).unwrap(), b"new");
    assert!(
        target
            .canonicalize()
            .unwrap()
            .starts_with(temp.0.canonicalize().unwrap())
    );
    client.success(
        Request::DeleteForever {
            items: vec![Doomed {
                path: target.clone(),
                shown: None,
            }],
        },
        None,
    );
    assert_eq!(releases.try_recv().unwrap(), target);
    assert!(releases.try_recv().is_err());
    assert!(client.actions.undo_latest().is_none());
}

#[test]
fn trailing_dots_and_spaces_cannot_alias_a_different_entry() {
    let temp = Temp::new();
    let victim = temp.0.join("report");
    let into = dir(temp.0.join("target"));
    fs::write(&victim, b"keep").unwrap();
    let client = Client::new();
    for name in ["report.", "report ", "report. "] {
        let path = temp.0.join(name);
        assert_eq!(path.parent(), Some(temp.0.as_path()));
        for request in [
            copy(&path, &into),
            Request::Rename {
                path: path.clone(),
                name: "renamed".into(),
            },
            Request::DeleteForever {
                items: vec![Doomed {
                    path: path.clone(),
                    shown: None,
                }],
            },
        ] {
            let status = client.finish(client.actions.run(request), None);
            assert_eq!(status.failures[0].reason, Reason::NameInvalid);
            assert_eq!(fs::read(&victim).unwrap(), b"keep");
        }
    }
    let path = temp.0.join("target. ");
    let status = client.finish(client.actions.run(copy(&victim, &path)), None);
    assert_eq!(status.failures[0].reason, Reason::NameInvalid);
    assert_eq!(fs::read_dir(into).unwrap().count(), 0);
}

#[test]
fn durable_copy_of_readonly_data_retains_attributes_and_streams() {
    let root = Temp::new();
    let from = root.0.join("original");
    let to = root.0.join("destination");
    fs::write(&from, b"source").unwrap();
    fs::write(root.0.join("original:notes"), b"stream").unwrap();
    let mut permissions = fs::metadata(&from).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&from, permissions).unwrap();
    let before = fs::metadata(&from).unwrap();
    crate::transfer::cross_back(&from, &to, crate::native::Stamp::of(&from).unwrap(), None)
        .unwrap();
    let after = fs::metadata(&to).unwrap();
    assert!(after.permissions().readonly());
    assert_eq!(before.last_write_time(), after.last_write_time());
    assert_eq!(
        fs::read(root.0.join("destination:notes")).unwrap(),
        b"stream"
    );
    assert_eq!(fs::read(to).unwrap(), b"source");
}

fn old_tree(root: &Path) -> PathBuf {
    let tree = dir(root.join("tree"));
    let middle = dir(tree.join("middle"));
    let leaf = dir(middle.join("leaf"));
    fs::write(leaf.join("file.txt"), b"unmoved contents").unwrap();
    for (i, path) in [&tree, &middle, &leaf].into_iter().enumerate() {
        let created = std::time::UNIX_EPOCH + Duration::from_secs(1_500_000_000 + i as u64);
        set_created(path, created);
    }
    tree
}

fn moving_client() -> Client {
    let (tx, rx) = mpsc::channel();
    Client {
        actions: Actions::start(
            move |event| {
                let _ = tx.send(event);
            },
            |_| crate::native::CROSS_VOLUME.set(true),
            None,
        ),
        rx,
    }
}

pub(crate) fn restore_test_copies(temp: &Temp) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let mut tickets = TRASH.lock().unwrap_or_else(|e| e.into_inner());
    let mut tasks = Vec::new();
    let mut index = 0;
    while index < tickets.len() {
        if tickets[index].0.starts_with(&temp.0) {
            let (_, ticket) = tickets.swap_remove(index);
            tasks.push(recycle::Task::Restore(
                temp.0.join(format!(
                    "recovered-{}",
                    NEXT.fetch_add(1, Ordering::Relaxed)
                )),
                ticket,
            ));
        } else {
            index += 1;
        }
    }
    drop(tickets);
    for chunk in tasks.chunks(recycle::CHUNK) {
        for item in recycle::perform(chunk) {
            item.unwrap();
        }
    }
}

#[test]
fn undo_old_nested_copy() {
    let tmp = Temp::new();
    let source = old_tree(&tmp.0);
    let into = dir(tmp.0.join("destination"));
    let client = Client::new();
    client.success(copy(&source, &into), None);
    let result = client.finish(client.actions.undo_latest().unwrap(), None);
    restore_test_copies(&tmp);
    assert_eq!(result.failures, Vec::new());
    let tree = into.join("tree");
    assert_eq!(
        result.removed,
        [
            tree.join(r"middle\leaf\file.txt"),
            tree.join(r"middle\leaf"),
            tree.join("middle"),
            tree,
        ]
    );
    assert_eq!(fs::read_dir(&into).unwrap().count(), 0);
    assert_eq!(
        fs::read(source.join(r"middle\leaf\file.txt")).unwrap(),
        b"unmoved contents"
    );
}

#[test]
fn undo_old_nested_move_across_volumes() {
    let tmp = Temp::new();
    let source = old_tree(&tmp.0);
    let into = dir(tmp.0.join("destination"));
    let client = moving_client();
    let moved = client.success(
        Request::Move {
            sources: vec![source.clone()],
            into: into.clone(),
        },
        None,
    );
    assert!(!source.exists());
    assert_eq!(moved.arrivals, [arrival(&source, &into.join("tree"))]);
    assert_eq!(
        client.undo().arrivals,
        tree_back(&into.join("tree"), &source)
    );
    assert_eq!(fs::read_dir(&into).unwrap().count(), 0);
    assert_eq!(
        fs::read(source.join(r"middle\leaf\file.txt")).unwrap(),
        b"unmoved contents"
    );
    for (i, relative) in ["", "middle", r"middle\leaf"].into_iter().enumerate() {
        assert_eq!(
            fs::metadata(source.join(relative))
                .unwrap()
                .created()
                .unwrap(),
            std::time::UNIX_EPOCH + Duration::from_secs(1_500_000_000 + i as u64)
        );
    }
}

#[test]
fn blocked_tree_undo_continues_on_second_attempt() {
    let tmp = Temp::new();
    let source = old_tree(&tmp.0);
    let other = dir(tmp.0.join("second"));
    fs::write(other.join("sibling"), b"second").unwrap();
    let into = dir(tmp.0.join("destination"));
    let client = moving_client();
    let original = client.success(
        Request::Move {
            sources: vec![source.clone(), other.clone()],
            into: into.clone(),
        },
        None,
    );
    let moved = into.join(r"tree\middle\leaf\file.txt");
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&moved)
        .unwrap();
    let stopped = client.finish(client.actions.undo_latest().unwrap(), None);
    drop(lock);
    assert_eq!(stopped.undoes, Some(original.id));
    let second = into.join("second");
    assert_eq!(
        stopped.arrivals,
        [
            arrival(&second.join("sibling"), &other.join("sibling")),
            folder_back(&second, &other),
        ]
    );
    assert_eq!(stopped.removed, [second]);
    assert_eq!(stopped.failures.len(), 1);
    assert_eq!(stopped.failures[0].reason, Reason::InUse);
    assert!(stopped.items_done > 0);
    assert!(stopped.items_done < stopped.items_total);
    assert_eq!(fs::read(&moved).unwrap(), b"unmoved contents");
    assert_eq!(fs::read(other.join("sibling")).unwrap(), b"second");
    let resumed = client.finish(client.actions.undo_latest().unwrap(), None);
    assert_eq!(resumed.undoes, Some(original.id));
    assert_eq!(resumed.failures, Vec::new());
    let tree = into.join("tree");
    assert_eq!(resumed.arrivals, tree_back(&tree, &source));
    assert_eq!(
        resumed.removed,
        [tree.join(r"middle\leaf"), tree.join("middle"), tree]
    );
    assert_eq!(
        resumed.items_total,
        stopped.items_total - stopped.items_done
    );
    assert_eq!(resumed.items_done, resumed.items_total);
    assert_eq!(fs::read_dir(&into).unwrap().count(), 0);
    assert_eq!(
        fs::read(source.join(r"middle\leaf\file.txt")).unwrap(),
        b"unmoved contents"
    );
    assert!(client.actions.undo_latest().is_none());
}

#[test]
fn undo_cannot_remove_a_foreign_folder_with_the_same_times() {
    let tmp = Temp::new();
    let source = dir(tmp.0.join("empty"));
    let into = dir(tmp.0.join("destination"));
    let client = Client::new();
    let copied = client.success(copy(&source, &into), None).results.remove(0);
    let owned = tmp.0.join("owned");
    fs::rename(&copied, &owned).unwrap();
    fs::create_dir(&copied).unwrap();
    crate::native::set_meta(&copied, &fs::metadata(&owned).unwrap()).unwrap();
    let stopped = client.finish(client.actions.undo_latest().unwrap(), None);
    assert_eq!(stopped.failures[0].reason, Reason::InUse);
    assert!(copied.is_dir());
    assert!(owned.is_dir());
    fs::rename(&copied, tmp.0.join("other")).unwrap();
    fs::rename(owned, &copied).unwrap();
    client.undo();
    assert!(!copied.exists());
}

#[test]
fn undo_cross_move_then_undo_nested_keep_both_copy() {
    let tmp = Temp::new();
    let source = old_tree(&tmp.0);
    let into = dir(tmp.0.join("destination"));
    let client = moving_client();
    let copied = client
        .success(copy(&source, &tmp.0), None)
        .results
        .remove(0);
    assert_eq!(copied, tmp.0.join("tree (2)"));
    client.success(
        Request::Move {
            sources: vec![copied.clone()],
            into: into.clone(),
        },
        None,
    );
    client.undo();
    assert!(copied.is_dir());
    let undo_copy = client.finish(client.actions.undo_latest().unwrap(), None);
    restore_test_copies(&tmp);
    assert_eq!(undo_copy.failures, Vec::new());
    assert!(!copied.exists());
    assert!(source.join(r"middle\leaf\file.txt").is_file());
}

#[test]
fn undo_cross_move_cannot_authorize_recycling_an_edited_copy() {
    let tmp = Temp::new();
    let file = tmp.0.join("data.txt");
    let into = dir(tmp.0.join("destination"));
    fs::write(&file, b"original").unwrap();
    let client = moving_client();
    let copied = client.success(copy(&file, &tmp.0), None).results.remove(0);
    let moved = client
        .success(
            Request::Move {
                sources: vec![copied.clone()],
                into,
            },
            None,
        )
        .results
        .remove(0);
    edit(&moved, b"new edit");
    client.undo();
    let refused = client.finish(client.actions.undo_latest().unwrap(), None);
    restore_test_copies(&tmp);
    assert_eq!(refused.failures[0].reason, Reason::InUse);
    assert_eq!(fs::read(&copied).unwrap(), b"new edit");
}

#[test]
fn undo_cross_move_keeps_merged_folder_and_skipped_file() {
    let tmp = Temp::new();
    let source = old_tree(&tmp.0);
    let into = dir(tmp.0.join("destination"));
    let merged = dir(into.join("tree"));
    fs::write(merged.join("skip.txt"), b"foreign").unwrap();
    fs::write(source.join("skip.txt"), b"original").unwrap();
    let client = moving_client();
    let id = client.actions.run(Request::Move {
        sources: vec![source.clone()],
        into,
    });
    let mut questions = 0;
    loop {
        let status = client.next(id);
        match status.state {
            ActionState::Asking(conflict) => {
                questions += 1;
                client.actions.answer(
                    id,
                    Answer {
                        choice: if conflict.target.folder {
                            Choice::Replace
                        } else {
                            Choice::Skip
                        },
                        for_all: false,
                    },
                );
            }
            ActionState::Finished => {
                assert_eq!(status.failures, Vec::new());
                assert_eq!(status.arrivals, [arrival(&source, &merged)]);
                assert_eq!(status.stayed, [source.join("skip.txt")]);
                break;
            }
            _ => {}
        }
    }
    assert_eq!(questions, 2);
    assert_eq!(fs::read(source.join("skip.txt")).unwrap(), b"original");
    assert!(merged.join(r"middle\leaf\file.txt").is_file());
    assert_eq!(client.undo().arrivals, tree_back(&merged, &source)[..3]);
    assert_eq!(fs::read_dir(&merged).unwrap().count(), 1);
    assert_eq!(fs::read(merged.join("skip.txt")).unwrap(), b"foreign");
    assert_eq!(fs::read(source.join("skip.txt")).unwrap(), b"original");
    assert_eq!(
        fs::read(source.join(r"middle\leaf\file.txt")).unwrap(),
        b"unmoved contents"
    );
}

#[test]
fn undo_retries_empty_folder_only_after_the_added_file_is_gone() {
    let tmp = Temp::new();
    let source = dir(tmp.0.join("empty"));
    let into = dir(tmp.0.join("target"));
    let client = Client::new();
    let copied = client.success(copy(&source, &into), None).results.remove(0);
    let added = copied.join("extra.txt");
    fs::write(&added, b"foreign").unwrap();
    let stopped = client.finish(client.actions.undo_latest().unwrap(), None);
    assert_eq!(stopped.failures.len(), 1);
    assert_eq!(fs::read(&added).unwrap(), b"foreign");
    fs::rename(added, tmp.0.join("saved")).unwrap();
    client.undo();
    assert!(!copied.exists());
    assert_eq!(fs::read(tmp.0.join("saved")).unwrap(), b"foreign");
}

#[test]
fn bulk_recycle_restores_equal_names_and_retries_only_conflicts() {
    let temp = Temp::new();
    let paths = (0..9)
        .map(|i| {
            let path = dir(temp.0.join(i.to_string())).join("same.txt");
            fs::write(&path, [i as u8]).unwrap();
            path
        })
        .collect::<Vec<_>>();
    let client = Client::new();
    let mut sources = paths.clone();
    sources.insert(2, temp.0.join("absent"));
    let result = client.finish(
        client.actions.run(Request::Recycle { paths: sources }),
        None,
    );
    let gone = paths.iter().all(|path| !path.exists());
    let conflict = paths[4].clone();
    if !conflict.exists() {
        fs::write(&conflict, b"other").unwrap();
    }
    let first = client.finish(client.actions.undo_latest().unwrap(), None);
    let kept = fs::read(&conflict).unwrap();
    fs::rename(&conflict, temp.0.join("conflict")).unwrap();
    let second = client.finish(client.actions.undo_latest().unwrap(), None);
    assert_eq!(result.failures.len(), 1);
    assert!(gone);
    assert_eq!(kept, b"other");
    assert_eq!(first.failures.len(), 1);
    assert_eq!(first.items_done, 8);
    assert_eq!(second.items_total, 1);
    assert!(second.failures.is_empty(), "{:?}", second.failures);
    for (i, path) in paths.iter().enumerate() {
        assert_eq!(fs::read(path).unwrap(), [i as u8]);
    }
    assert!(client.actions.undo_latest().is_none());
}

#[test]
fn loose_copy_conflict_and_partial_undo() {
    let temp = Temp::new();
    let into = dir(temp.0.join("dest"));
    let sources = (0..20)
        .map(|i| {
            let path = temp.0.join(format!("{i}.dat"));
            fs::write(&path, [i as u8]).unwrap();
            path
        })
        .collect::<Vec<_>>();
    fs::write(into.join("5.dat"), b"prior").unwrap();
    let client = Client::new();
    let copied = client.success(
        Request::Copy {
            sources,
            into: into.clone(),
        },
        Some(Choice::KeepBoth),
    );
    let changed = into.join("2.dat");
    fs::write(&changed, b"edited").unwrap();
    let undo = client.finish(client.actions.undo_latest().unwrap(), None);
    restore_test_copies(&temp);
    assert_eq!(copied.results[5], into.join("5 (2).dat"));
    assert_eq!(copied.arrivals.len(), 20);
    assert_eq!(
        copied.arrivals[5],
        arrival(&temp.0.join("5.dat"), &copied.results[5])
    );
    assert!(undo.arrivals.is_empty());
    assert_eq!(undo.items_done, 19);
    assert_eq!(
        undo.removed,
        copied
            .results
            .iter()
            .rev()
            .filter(|p| **p != changed)
            .cloned()
            .collect::<Vec<_>>()
    );
    assert_eq!(undo.failures.len(), 1);
    assert_eq!(undo.failures[0].path, changed);
    assert_eq!(fs::read(&changed).unwrap(), b"edited");
    assert_eq!(fs::read(into.join("5.dat")).unwrap(), b"prior");
    assert_eq!(fs::read_dir(&into).unwrap().count(), 2);
    let retry = client.finish(client.actions.undo_latest().unwrap(), None);
    assert!(retry.removed.is_empty());
    assert_eq!(retry.items_total, 1);
    assert_eq!(retry.failures[0].reason, Reason::InUse);
}

#[test]
#[ignore = "Explicit release measurement, creates and restores thousands of temporary files"]
fn measure_bulk() {
    use std::time::Instant;
    let mut samples = Vec::new();
    let counts: &[usize] = if std::env::var_os("TRELLIS_MEASURE_ONCE").is_some() {
        &[300]
    } else {
        &[300, 300, 300, 2000]
    };
    for &count in counts {
        let temp = Temp::new();
        let into = dir(temp.0.join("copy"));
        let paths = (0..count)
            .map(|i| {
                let path = temp.0.join(format!("{i:04}.txt"));
                fs::write(&path, format!("{i:010}")).unwrap();
                path
            })
            .collect::<Vec<_>>();
        let client = Client::new();
        let request = Request::Recycle {
            paths: paths.clone(),
        };
        let start = Instant::now();
        let recycled = client.finish(client.actions.run(request), None);
        let trash = start.elapsed();
        let gone = paths.iter().all(|path| !path.exists());
        let start = Instant::now();
        client.undo();
        let restore = start.elapsed();
        assert!(gone);
        assert_eq!(recycled.failures, Vec::new());
        for (i, path) in paths.iter().enumerate() {
            assert_eq!(fs::read_to_string(path).unwrap(), format!("{i:010}"));
        }
        eprintln!("count {count} recycle {trash:?} restore {restore:?}");
        let request = Request::Copy {
            sources: paths,
            into: into.clone(),
        };
        let start = Instant::now();
        let copied = client.success(request, None);
        let copy = start.elapsed();
        assert_eq!(copied.results.len(), count);
        for (i, path) in copied.results.iter().enumerate() {
            assert_eq!(fs::read_to_string(path).unwrap(), format!("{i:010}"));
        }
        let start = Instant::now();
        let undo = client.finish(client.actions.undo_latest().unwrap(), None);
        let undo_copy = start.elapsed();
        eprintln!("count {count} copy {copy:?} undo copy {undo_copy:?}");
        restore_test_copies(&temp);
        assert!(undo.failures.is_empty(), "{:?}", undo.failures);
        assert_eq!(fs::read_dir(&into).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 2 * count + 1);
        assert_eq!(recycle::ORPHANS.load(Ordering::Relaxed), 0);
        if count == 300 {
            samples.push([trash, restore, copy, undo_copy]);
        }
    }
    if samples.len() == 1 {
        return;
    }
    for index in 0..4 {
        samples.sort_by_key(|row| row[index]);
        eprintln!("300 median [{index}] {:?}", samples[1][index]);
    }
}

#[test]
#[ignore = "Explicit release comparison against one shell operation"]
fn measure_single_shell_operation() {
    use std::time::Instant;
    let temp = Temp::new();
    let mut samples = Vec::new();
    for trial in 0..3 {
        let tasks = (0..300)
            .map(|i| {
                let path = temp.0.join(format!("{trial}-{i:04}.txt"));
                fs::write(&path, format!("{i:010}")).unwrap();
                let stamp = crate::native::Stamp::of(&path).unwrap();
                recycle::Task::Delete(path, stamp)
            })
            .collect::<Vec<_>>();
        let start = Instant::now();
        let results = recycle::perform(&tasks);
        let trash = start.elapsed();
        let mut tickets = Vec::new();
        for (task, entry) in tasks.iter().zip(results) {
            match entry {
                Ok(recycle::Completed::Recycled(ticket)) => {
                    tickets.push(recycle::Task::Restore(task.path().to_owned(), ticket))
                }
                other => eprintln!("Missing ticket {other:?}"),
            }
        }
        let start = Instant::now();
        let restored = recycle::perform(&tickets);
        let restore = start.elapsed();
        eprintln!(
            "one IFileOperation per action, 300 items: recycle {trash:?}, restore {restore:?}"
        );
        assert_eq!(tickets.len(), 300);
        for (i, res) in restored.into_iter().enumerate() {
            res.unwrap();
            assert_eq!(
                fs::read_to_string(tickets[i].path()).unwrap(),
                format!("{i:010}")
            );
        }
        assert_eq!(recycle::ORPHANS.load(Ordering::Relaxed), 0);
        samples.push([trash, restore]);
    }
    for i in 0..2 {
        samples.sort_by_key(|s| s[i]);
        eprintln!("shell median [{i}] {:?}", samples[1][i]);
    }
}

#[test]
fn cancellation_between_bin_batches_can_undo_the_completed_batch() {
    use std::sync::Barrier;
    let temp = Temp::new();
    let paths = (0..=recycle::CHUNK)
        .map(|i| {
            let path = temp.0.join(format!("item{i}"));
            fs::write(&path, format!("{i}")).unwrap();
            path
        })
        .collect::<Vec<_>>();
    let last = paths.last().unwrap().clone();
    let (tx, rx) = mpsc::channel();
    let (ready, wait) = mpsc::sync_channel(0);
    let barrier = std::sync::Arc::new(Barrier::new(2));
    let gate = barrier.clone();
    let undo_gate = barrier.clone();
    let cancel_first_undo = std::sync::atomic::AtomicBool::new(true);
    let client = Client {
        actions: Actions::start(
            move |event| {
                let wait = matches!(&event, ActionEvent::Status(status)
                    if status.kind == ActionKind::Undo && status.state == ActionState::Preparing)
                    && cancel_first_undo.swap(false, Ordering::Relaxed);
                let _ = tx.send(event);
                if wait {
                    undo_gate.wait();
                }
            },
            move |path| {
                if path == last {
                    ready.send(()).unwrap();
                    gate.wait();
                }
            },
            None,
        ),
        rx,
    };
    let id = client.actions.run(Request::Recycle {
        paths: paths.clone(),
    });
    wait.recv_timeout(Duration::from_secs(120)).unwrap();
    client.actions.pause(id);
    barrier.wait();
    loop {
        let status = client.next(id);
        if status.state == ActionState::Paused {
            break;
        }
        assert_ne!(status.state, ActionState::Finished);
    }
    client.actions.cancel(id);
    let cancelled = client.finish(id, None);
    let remaining = fs::read_dir(&temp.0).unwrap().count();
    let undo = client.actions.undo(id).unwrap();
    let preparing = client.next(undo);
    assert!(client.actions.undo(id).is_none());
    client.actions.cancel(undo);
    barrier.wait();
    assert_eq!(preparing.undoes, Some(id));
    let stopped = client.finish(undo, None);
    assert_eq!(stopped.state, ActionState::Cancelled);
    assert_eq!(stopped.undoes, Some(id));
    assert_eq!(stopped.items_done, 0);
    assert_eq!(client.undo().undoes, Some(id));
    assert_eq!(cancelled.state, ActionState::Cancelled);
    assert_eq!(cancelled.items_done, recycle::CHUNK as u64);
    assert_eq!(remaining, 1);
    for (i, path) in paths.iter().enumerate() {
        assert_eq!(fs::read_to_string(path).unwrap(), format!("{i}"));
    }
}

#[test]
fn bulk_recycle_handles_folders_and_unicode_files() {
    let temp = Temp::new();
    let folder = dir(temp.0.join("나무"));
    let source = folder.join("file");
    fs::write(&source, b"nested").unwrap();
    let other = temp.0.join("나무.dat");
    fs::write(&other, b"loose").unwrap();
    let client = Client::new();
    let result = client.finish(
        client.actions.run(Request::Recycle {
            paths: vec![folder.clone(), other.clone()],
        }),
        None,
    );
    let gone = !folder.exists() && !other.exists();
    if let Some(id) = client.actions.undo_latest() {
        assert_eq!(client.finish(id, None).failures, Vec::new());
    }
    assert_eq!(result.failures, Vec::new());
    assert!(gone);
    assert_eq!(fs::read(&source).unwrap(), b"nested");
    assert_eq!(fs::read(&other).unwrap(), b"loose");
}

#[test]
fn cancelled_merge_reports_entered_root_and_unvisited_children() {
    let temp = Temp::new();
    let first = temp.0.join("first");
    fs::write(&first, b"first").unwrap();
    let source = dir(temp.0.join("source"));
    fs::write(source.join("busy"), b"new").unwrap();
    let into = dir(temp.0.join("destination"));
    let merged = dir(into.join("source"));
    fs::write(merged.join("busy"), b"old").unwrap();
    let client = Client::new();
    let id = client.actions.run(Request::Copy {
        sources: vec![first.clone(), source.clone()],
        into: into.clone(),
    });
    loop {
        let status = client.next(id);
        match status.state {
            ActionState::Asking(conflict) if conflict.target.folder => client.actions.answer(
                id,
                Answer {
                    choice: Choice::Replace,
                    for_all: false,
                },
            ),
            ActionState::Asking(_) => client.actions.cancel(id),
            ActionState::Cancelled => {
                assert_eq!(
                    status.arrivals,
                    [
                        arrival(&first, &into.join("first")),
                        arrival(&source, &merged),
                    ]
                );
                assert_eq!(status.stayed, [source.join("busy")]);
                assert_eq!(fs::read(merged.join("busy")).unwrap(), b"old");
                break;
            }
            ActionState::Finished => panic!("expected cancellation"),
            _ => {}
        }
    }
}

#[test]
fn nested_merge_reports_numbered_items_and_skipped_subtrees() {
    let tmp = Temp::new();
    let source = dir(tmp.0.join("source"));
    let into = dir(tmp.0.join("target"));
    let dest = dir(into.join("source"));
    for root in [&source, &dest] {
        let nested = dir(root.join("nested"));
        fs::write(nested.join("data.txt"), b"text").unwrap();
        for name in ["skip", "keep"] {
            fs::write(dir(nested.join(name)).join("child"), b"data").unwrap();
        }
    }
    let client = Client::new();
    let id = client.actions.run(copy(&source, &into));
    let result = loop {
        let status = client.next(id);
        match status.state {
            ActionState::Asking(conflict) => {
                let name = conflict.source.path.file_name().unwrap().to_str().unwrap();
                let choice = match name {
                    "skip" => Choice::Skip,
                    "data.txt" | "keep" => Choice::KeepBoth,
                    _ => Choice::Replace,
                };
                client.actions.answer(
                    id,
                    Answer {
                        choice,
                        for_all: false,
                    },
                );
            }
            ActionState::Finished => break status,
            _ => {}
        }
    };
    assert!(result.failures.is_empty());
    assert_eq!(result.arrivals.len(), 3);
    assert_eq!(result.arrivals[0], arrival(&source, &dest));
    let nested = source.join("nested");
    let target = dest.join("nested");
    assert_eq!(result.stayed, [nested.join("skip")]);
    for (before, after) in [("data.txt", "data (2).txt"), ("keep", "keep (2)")] {
        assert!(
            result
                .arrivals
                .contains(&arrival(&nested.join(before), &target.join(after)))
        );
        assert!(target.join(after).exists());
    }
    assert!(target.join("keep (2)").join("child").is_file());
}

#[test]
fn undo_two_sources_merged_at_the_same_path() {
    let tmp = Temp::new();
    let into = dir(tmp.0.join("target"));
    let target = dir(into.join("same"));
    fs::write(target.join("existing"), b"keep").unwrap();
    let sources = ["one", "two"].map(|name| {
        let root = dir(tmp.0.join(name).join("same"));
        fs::write(root.join(name), name).unwrap();
        root
    });
    let client = moving_client();
    let moved = client.success(
        Request::Move {
            sources: sources.to_vec(),
            into,
        },
        Some(Choice::Replace),
    );
    assert_eq!(
        moved.arrivals,
        sources.each_ref().map(|root| arrival(root, &target))
    );
    let undo = client.undo();
    let mut expected = Vec::new();
    for (name, root) in [("two", &sources[1]), ("one", &sources[0])] {
        expected.push(arrival(&target.join(name), &root.join(name)));
        expected.push(folder_back(&target, root));
        assert_eq!(fs::read_to_string(root.join(name)).unwrap(), name);
    }
    assert_eq!(undo.arrivals, expected);
    assert!(undo.removed.is_empty());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
    assert_eq!(fs::read(target.join("existing")).unwrap(), b"keep");
}

#[test]
fn move_reports_a_link_that_could_be_copied_but_not_deleted() {
    use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    let tmp = Temp::new();
    let source = dir(tmp.0.join("source"));
    let into = dir(tmp.0.join("dest"));
    let link = source.join("link");
    std::os::windows::fs::symlink_file("missing", &link).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(&link)
        .unwrap();
    let client = moving_client();
    let id = client.actions.run(Request::Move {
        sources: vec![source.clone()],
        into: into.clone(),
    });
    let status = client.finish(id, None);
    drop(lock);
    let target = into.join("source");
    assert_eq!(status.failures.len(), 1);
    assert_eq!(status.failures[0].reason, Reason::InUse);
    assert_eq!(status.arrivals, [arrival(&source, &target)]);
    assert_eq!(status.stayed, std::slice::from_ref(&link));
    assert_eq!(fs::read_link(link).unwrap(), Path::new("missing"));
    assert_eq!(
        fs::read_link(target.join("link")).unwrap(),
        Path::new("missing")
    );
}

#[test]
fn failed_parallel_child_is_an_exception_to_its_root() {
    let temp = Temp::new();
    let source = dir(temp.0.join("source"));
    let into = dir(temp.0.join("destination"));
    for i in 0..14 {
        fs::write(source.join(i.to_string()), [i]).unwrap();
    }
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(source.join("7"))
        .unwrap();
    let client = Client::new();
    let result = client.finish(client.actions.run(copy(&source, &into)), None);
    drop(held);
    assert_eq!(result.failures.len(), 1);
    assert_eq!(fs::read_dir(into.join("source")).unwrap().count(), 13);
    assert_eq!(result.arrivals, [arrival(&source, &into.join("source"))]);
    assert_eq!(result.stayed, [source.join("7")]);
}

#[test]
#[ignore = "Uses a unique temporary folder on a second fixed volume (D:)"]
fn arrivals_across_real_volumes() {
    use windows::Win32::{Storage::FileSystem::GetDriveTypeW, System::Com::CoCreateGuid};
    use windows::core::w;

    struct Destination(PathBuf);
    impl Drop for Destination {
        fn drop(&mut self) {
            let actual = self.0.canonicalize().unwrap();
            assert_eq!(
                actual.parent().unwrap(),
                Path::new(r"D:\").canonicalize().unwrap()
            );
            assert_eq!(actual.file_name(), self.0.file_name());
            assert!(
                actual
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("trellis-arrivals-")
            );
            fs::remove_dir_all(actual).unwrap();
        }
    }

    let temp = Temp::new();
    if unsafe { GetDriveTypeW(w!("D:\\")) } != 3 {
        return;
    }
    let root = Path::new(r"D:\");
    if crate::native::Stamp::of(root)
        .unwrap()
        .same_volume(&crate::native::Stamp::of(&temp.0).unwrap())
    {
        return;
    }
    let guid = unsafe { CoCreateGuid() }.unwrap();
    let path = root.join(format!("trellis-arrivals-{guid:?}"));
    fs::create_dir(&path).unwrap();
    let into = Destination(path);
    let source = old_tree(&temp.0);
    let moved = into.0.join("tree");
    let client = Client::new();
    let status = client.success(
        Request::Move {
            sources: vec![source.clone()],
            into: into.0.clone(),
        },
        None,
    );
    assert_eq!(status.arrivals, [arrival(&source, &moved)]);
    assert!(!source.exists() && moved.join(r"middle\leaf\file.txt").is_file());
    assert_eq!(client.undo().arrivals, tree_back(&moved, &source));
    assert_eq!(
        fs::read(source.join(r"middle\leaf\file.txt")).unwrap(),
        b"unmoved contents"
    );
    assert!(fs::read_dir(&into.0).unwrap().next().is_none());
    eprintln!("Verified cross-volume folder arrival and undo on D:");
}

#[test]
#[ignore = "Explicit measurement of the shell delay and an immediate undo"]
fn measure_shell_finish() {
    use std::time::Instant;
    for (count, folders) in [(5, true), (300, false)] {
        let temp = Temp::new();
        let client = Client::new();
        let paths = (0..count)
            .map(|i| {
                let path = temp.0.join(format!("item-{i}"));
                let file = if folders {
                    dir(path.clone()).join("child")
                } else {
                    path.clone()
                };
                fs::write(file, b"contents").unwrap();
                path
            })
            .collect::<Vec<_>>();
        let start = Instant::now();
        let id = client.actions.run(Request::Recycle {
            paths: paths.clone(),
        });
        let first = client.finish(id, None);
        let recycled = start.elapsed();
        let gone = paths.iter().all(|path| !path.exists());
        let start = Instant::now();
        let restored = client.undo();
        let undo = start.elapsed();
        let start = Instant::now();
        drop(client);
        eprintln!(
            "n={count} folders={folders} recycle={recycled:?} undo={undo:?} shutdown={:?}",
            start.elapsed()
        );
        assert!(gone);
        assert!(first.failures.is_empty());
        assert_eq!(restored.results.len(), count);
        for path in paths {
            let file = if folders { path.join("child") } else { path };
            assert_eq!(fs::read(file).unwrap(), b"contents");
        }
        assert_eq!(recycle::ORPHANS.load(Ordering::Relaxed), 0);
    }
}

#[test]
#[ignore = "Explicit resource measurement in one long-lived engine"]
fn shell_resource_loop() {
    let client = Client::new();
    for i in 0..100 {
        let temp = Temp::new();
        let folder = dir(temp.0.join(format!("{i}")));
        let path = folder.join("test.txt");
        fs::write(&path, b"data").unwrap();
        let into = dir(folder.join("dest"));
        client.success(
            Request::Recycle {
                paths: vec![path.clone()],
            },
            None,
        );
        client.undo();
        client.success(copy(&path, &into), None);
        client.undo();
        restore_test_copies(&temp);
        assert_eq!(fs::read(&path).unwrap(), b"data");
        if i == 0 || (i + 1) % 10 == 0 {
            eprintln!("jobs {}", 4 * (i + 1));
        }
    }
    drop(client);
    assert_eq!(recycle::ORPHANS.load(Ordering::Relaxed), 0);
    std::thread::sleep(Duration::from_secs(3));
}

#[test]
fn undo_repeated_destination_preserves_both_move_versions() {
    let tmp = Temp::new();
    let into = dir(tmp.0.join("target"));
    let client = Client::new();
    let existing = into.join("same.txt");
    fs::write(&existing, b"existing").unwrap();
    let files = ["one", "two"].map(|s| dir(tmp.0.join(s)).join("same.txt"));
    for (i, path) in files.iter().enumerate() {
        fs::write(path, [i as u8]).unwrap();
        set_created(
            path,
            std::time::UNIX_EPOCH + Duration::from_secs(1500000000 + i as u64),
        );
    }
    client.success(
        Request::Move {
            sources: files.to_vec(),
            into: into.clone(),
        },
        Some(Choice::Replace),
    );
    let result = client.finish(client.actions.undo_latest().unwrap(), None);
    assert!(result.failures.is_empty(), "{:?}", result.failures);
    for (i, path) in files.iter().enumerate() {
        assert_eq!(fs::read(path).unwrap(), [i as u8]);
        assert_eq!(
            fs::metadata(path).unwrap().created().unwrap(),
            std::time::UNIX_EPOCH + Duration::from_secs(1500000000 + i as u64)
        );
    }
    assert_eq!(fs::read(&existing).unwrap(), b"existing");
    assert_eq!(fs::read_dir(into).unwrap().count(), 1);
}

#[test]
fn undo_replacement_after_recycle_updates_only_the_verified_copy() {
    undo_after_recycle(Reader::Absent);
}

#[test]
fn a_shared_reader_closing_after_recycle_or_restore_is_not_an_edit() {
    undo_after_recycle(Reader::UntilRecycled);
    undo_after_recycle(Reader::UntilRestored);
}

enum Reader {
    Absent,
    UntilRecycled,
    UntilRestored,
}

fn undo_after_recycle(hold: Reader) {
    let tmp = Temp::new();
    let src = tmp.0.join("name");
    let into = dir(tmp.0.join("target"));
    let dest = into.join("name");
    fs::write(&src, b"new").unwrap();
    fs::write(&dest, b"old").unwrap();
    set_created(
        &src,
        std::time::UNIX_EPOCH + Duration::from_secs(1500000000),
    );
    let client = Client::new();
    client.success(copy(&src, &into), Some(Choice::Replace));
    // A previewer can keep a shared handle until after the shell has
    // returned. Move the last close to either side of the first undo.
    let mut reader = (!matches!(hold, Reader::Absent)).then(|| fs::File::open(&dest).unwrap());
    client.success(
        Request::Recycle {
            paths: vec![dest.clone()],
        },
        None,
    );
    if matches!(hold, Reader::UntilRecycled) {
        drop(reader.take());
    }
    client.undo();
    drop(reader);
    assert_eq!(fs::read(&dest).unwrap(), b"new");
    let result = client.finish(client.actions.undo_latest().unwrap(), None);
    restore_test_copies(&tmp);
    assert!(result.failures.is_empty(), "{:?}", result.failures);
    assert_eq!(fs::read(dest).unwrap(), b"old");
}

#[test]
fn rename_into_a_recently_vacated_name_restores_creation_time_in_both_directions() {
    let tmp = Temp::new();
    let before = tmp.0.join("source");
    let after = tmp.0.join("target");
    fs::write(&before, b"contents").unwrap();
    let created = std::time::UNIX_EPOCH + Duration::from_secs(1500000000);
    set_created(&before, created);
    let client = Client::new();
    for path in [&after, &before] {
        fs::write(path, b"transient").unwrap();
        set_created(path, created + Duration::from_secs(900));
        fs::remove_file(path).unwrap();
        if path == &after {
            client.success(
                Request::Rename {
                    path: before.clone(),
                    name: "target".into(),
                },
                None,
            );
            assert_eq!(fs::metadata(&after).unwrap().created().unwrap(), created);
        } else {
            client.undo();
            assert_eq!(fs::metadata(&before).unwrap().created().unwrap(), created);
        }
    }
}

#[test]
fn restore_does_not_authorize_undo_of_an_edited_copy() {
    let temp = Temp::new();
    let source = temp.0.join("source.txt");
    let into = dir(temp.0.join("into"));
    let copy_path = into.join("source.txt");
    fs::write(&source, b"original").unwrap();
    let client = Client::new();
    let copied = client.success(copy(&source, &into), None);
    fs::write(&copy_path, b"modified").unwrap();
    client.success(
        Request::Recycle {
            paths: vec![copy_path.clone()],
        },
        None,
    );
    client.undo();
    let undone = client.finish(client.actions.undo(copied.id).unwrap(), None);
    assert_eq!(undone.failures.len(), 1);
    assert_eq!(undone.failures[0].reason, Reason::InUse);
    assert_eq!(fs::read(&copy_path).unwrap(), b"modified");
}

#[test]
fn selected_files_resolve_dependent_names_before_dispatching_more() {
    let temp = Temp::new();
    let into = dir(temp.0.join("target"));
    let sources = (0..18)
        .map(|i| {
            let name = if i == 2 {
                "1 (2).dat".to_owned()
            } else {
                format!("{i}.dat")
            };
            let file = temp.0.join(name);
            fs::write(&file, [i as u8]).unwrap();
            file
        })
        .collect::<Vec<_>>();
    for i in [1, 3, 7, 8] {
        fs::write(into.join(format!("{i}.dat")), b"old").unwrap();
    }
    let client = Client::new();
    let id = client.actions.run(Request::Copy {
        sources: sources.clone(),
        into: into.clone(),
    });
    for (i, choice) in [
        (1, Choice::KeepBoth),
        (2, Choice::KeepBoth),
        (3, Choice::Replace),
        (7, Choice::Skip),
    ] {
        loop {
            let status = client.next(id);
            if let ActionState::Asking(question) = status.state {
                assert_eq!(question.source.path, sources[i]);
                assert_eq!(status.items_done, i as u64);
                assert!(!into.join("17.dat").exists());
                client.actions.answer(
                    id,
                    Answer {
                        choice,
                        for_all: i == 7,
                    },
                );
                break;
            }
            assert_ne!(status.state, ActionState::Finished);
        }
    }
    let result = client.finish(id, None);
    let expected = sources
        .iter()
        .enumerate()
        .filter(|(i, _)| ![7, 8].contains(i))
        .map(|(i, source)| {
            let dest = match i {
                1 => into.join("1 (2).dat"),
                2 => into.join("1 (2) (2).dat"),
                _ => into.join(source.file_name().unwrap()),
            };
            assert_eq!(fs::read(&dest).unwrap(), [i as u8]);
            arrival(source, &dest)
        })
        .collect::<Vec<_>>();
    let undone = client.undo();
    restore_test_copies(&temp);
    assert!(result.failures.is_empty());
    assert_eq!(result.items_done, 18);
    assert_eq!(result.bytes_done, 18);
    assert_eq!(result.arrivals, expected);
    assert_eq!(
        result.results,
        expected.into_iter().map(|a| a.to).collect::<Vec<_>>()
    );
    assert_eq!(
        undone.removed,
        result.results.into_iter().rev().collect::<Vec<_>>()
    );
    assert_eq!(fs::read_dir(&into).unwrap().count(), 4);
    for i in [1, 3, 7, 8] {
        assert_eq!(fs::read(into.join(format!("{i}.dat"))).unwrap(), b"old");
    }
}

#[test]
fn selected_files_keep_the_first_name_for_the_first_source() {
    let temp = Temp::new();
    let into = dir(temp.0.join("target"));
    let other = dir(temp.0.join("other")).join("0.txt");
    fs::write(&other, b"other").unwrap();
    let mut sources = (0..12)
        .map(|i| {
            let file = temp.0.join(format!("{i}.txt"));
            fs::write(&file, [i as u8]).unwrap();
            file
        })
        .collect::<Vec<_>>();
    let client = Client::new();
    let same = client.success(
        Request::Copy {
            sources: sources.clone(),
            into: temp.0.clone(),
        },
        None,
    );
    for (i, path) in same.results.iter().enumerate() {
        assert_eq!(path, &temp.0.join(format!("{i} (2).txt")));
    }
    sources.insert(1, other);
    let copied = client.success(
        Request::Copy {
            sources,
            into: into.clone(),
        },
        Some(Choice::KeepBoth),
    );
    assert_eq!(copied.results[0], into.join("0.txt"));
    assert_eq!(copied.results[1], into.join("0 (2).txt"));
    assert_eq!(fs::read(&copied.results[0]).unwrap(), [0]);
    assert_eq!(fs::read(&copied.results[1]).unwrap(), b"other");
}
