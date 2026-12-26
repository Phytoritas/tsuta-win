//! Types shared by the write engine and the screens.
//!
//! Contract
//! - Every method on [`crate::Actions`] returns at once. The work runs on engine threads.
//! - Nothing is ever overwritten, merged or deleted for good without an explicit answer or request.
//! - A cancelled or failed copy leaves no partial file behind and never touches the source.
//! - Results arrive through the event sink, called from engine threads. The sink is cheap and never blocks.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ActionId(pub u64);

/// Something to delete for good, as the list showed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doomed {
    pub path: PathBuf,
    /// Whether it was a folder, and its creation time as a Windows file time, both from the directory
    /// record. None when no list showed it.
    pub shown: Option<(bool, u64)>,
}

/// The new name of one entry, for [`Request::RenameMany`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewName {
    pub path: PathBuf,
    pub name: OsString,
}

/// The directory record shown in Properties. A later selection may differ.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attributes {
    pub path: PathBuf,
    pub created: u64,
    pub flags: u32,
}

/// Whether the contents of an archive get a folder of their own, named after the archive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Gather {
    /// Only when the archive has several entries at the top.
    #[default]
    Several,
    Always,
    Never,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Attributes {
        items: Vec<Attributes>,
        read_only: Option<bool>,
        hidden: Option<bool>,
    },
    Copy {
        sources: Vec<PathBuf>,
        into: PathBuf,
    },
    Move {
        sources: Vec<PathBuf>,
        into: PathBuf,
    },
    /// Fails with [`Reason::RecycleUnavailable`] where Windows has no recycle bin. It never deletes instead.
    Recycle {
        paths: Vec<PathBuf>,
    },
    /// The screen sends this only after the user confirmed it.
    DeleteForever {
        items: Vec<Doomed>,
    },
    Rename {
        path: PathBuf,
        name: OsString,
    },
    /// Adds a number when the name is taken.
    NewFolder {
        parent: PathBuf,
        name: OsString,
    },
    /// Renames all of them or none. Names may be exchanged among them. What stands in the way is
    /// named in the failures, one for each entry. Reports as [`ActionKind::Rename`].
    RenameMany {
        items: Vec<NewName>,
    },
    /// Packs files and folders into a new ZIP archive. Adds a number when its name is taken. Links to
    /// folders are left out and named in `stayed`. Reports as [`ActionKind::Copy`].
    Pack {
        sources: Vec<PathBuf>,
        archive: PathBuf,
    },
    /// Unpacks a ZIP archive. Adds a number to names that are taken. Links are left out and named in
    /// `stayed`, as if the archive were a folder. Reports as [`ActionKind::Copy`].
    Unpack {
        archive: PathBuf,
        into: PathBuf,
        gather: Gather,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionKind {
    Attributes,
    Copy,
    Move,
    Recycle,
    DeleteForever,
    Rename,
    NewFolder,
    /// Takes back an earlier action of this kind.
    Undo,
}

/// What an action does, finer than its [`ActionKind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Deed {
    Attributes,
    Copy,
    Move,
    Recycle,
    DeleteForever,
    Rename,
    RenameMany,
    NewFolder,
    Pack,
    Unpack,
    Undo,
}

/// An action that can still be undone, in short.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Past {
    pub id: ActionId,
    pub kind: ActionKind,
    pub deed: Deed,
    /// When it ended.
    pub time: SystemTime,
    /// How many entries it was about. For an archive, what was packed or how many files came out.
    pub items: u64,
    /// The first three of them where the action left them, or where they were before the recycle bin.
    /// For packing, the archive.
    pub names: Vec<PathBuf>,
    /// The folder they came from, or the archive.
    pub from: Option<PathBuf>,
    /// The folder they went to.
    pub into: Option<PathBuf>,
    /// An undo stopped halfway. The rest can be undone again.
    pub partly: bool,
}

/// Why a single action cannot be undone now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hindrance {
    /// Undone already, too old, or it left nothing to undo.
    Unknown,
    /// Another undo is running.
    Busy,
    /// This newer action touched the same entries, or folders around or inside them. It is the newest of
    /// those. After deleting for good it cannot be undone itself.
    Newer {
        id: ActionId,
        deed: Deed,
        path: PathBuf,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Side {
    pub path: PathBuf,
    pub folder: bool,
    pub size: u64,
    /// Windows file time, zero when unknown.
    pub modified: u64,
}

/// The name is already taken in the target folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub source: Side,
    pub target: Side,
    /// True when Replace puts the replaced file into the recycle bin, so undo can bring it back.
    pub recoverable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Replaces a file. For two folders, merges the source into the target.
    Replace,
    /// Gives the arriving item a numbered name.
    KeepBoth,
    Skip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    pub choice: Choice,
    /// Use the same choice for every later conflict of this action.
    pub for_all: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionState {
    /// Counting files and bytes.
    Preparing,
    Running,
    Paused,
    /// Waits for [`crate::Actions::answer`].
    Asking(Conflict),
    /// Done. `failures` lists items that did not work.
    Finished,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    NotFound,
    Changed,
    AccessDenied,
    InUse,
    DiskFull,
    NameInvalid,
    NameTaken,
    /// The target lies inside the source, or both are the same.
    IntoItself,
    RecycleUnavailable,
    /// The archive is incomplete or its contents do not match their checksums.
    Damaged,
    /// The archive wants a password.
    Encrypted,
    /// The archive uses a method that only other programs know.
    Unsupported,
    /// The archive tries to leave its folder or to fill the drive.
    Unsafe,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub path: PathBuf,
    /// Win32 error code or HRESULT.
    pub code: u32,
    pub reason: Reason,
    /// Short sentence that can be shown as it is.
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrival {
    pub from: PathBuf,
    pub to: PathBuf,
    /// Everything below it went along. Exceptions are named in other arrivals and in stayed.
    pub whole: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionStatus {
    pub id: ActionId,
    /// The original action being undone, including on retries. None for other actions.
    pub undoes: Option<ActionId>,
    pub kind: ActionKind,
    pub state: ActionState,
    pub items_done: u64,
    pub items_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// Smoothed over the last seconds.
    pub bytes_per_second: u64,
    pub remaining: Option<Duration>,
    pub current: Option<PathBuf>,
    pub into: Option<PathBuf>,
    /// Top level items that now exist because of this action, for selecting them.
    pub results: Vec<PathBuf>,
    /// Top-level arrivals and renamed descendants, or the steps undone in this run. Final only.
    pub arrivals: Vec<Arrival>,
    /// Sources below an arrived folder that did not arrive, each with its subtree. Final only.
    pub stayed: Vec<PathBuf>,
    /// Copies and new folders removed by this undo, one by one. Final only.
    pub removed: Vec<PathBuf>,
    pub failures: Vec<Failure>,
}

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // The app consumes ActionStatus by value.
pub enum ActionEvent {
    /// At most about 20 per second for one action. The final state is always sent.
    Status(ActionStatus),
    /// What undo would take back next.
    UndoAvailable(Option<(ActionId, ActionKind)>),
    OpenFailed {
        path: PathBuf,
        message: String,
    },
}

/// A file or folder as the list shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub path: PathBuf,
    pub folder: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardFiles {
    pub paths: Vec<PathBuf>,
    /// True after cut, so paste moves.
    pub cut: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropEffect {
    None,
    Copy,
    Move,
}

/// Files held over the window. Positions are physical screen pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drag {
    pub paths: Vec<PathBuf>,
    pub x: i32,
    pub y: i32,
    pub control: bool,
    pub shift: bool,
    pub can_copy: bool,
    pub can_move: bool,
    /// The drag started in this process.
    pub own: bool,
}

/// Called on the window thread.
pub trait DropHandler {
    /// Files entered or moved. Returns what a drop here would do.
    fn over(&self, drag: &Drag) -> DropEffect;
    /// The last answer of `over` in words, for the label beside the mouse. The name takes the place of %1.
    fn words(&self) -> Option<(&'static str, String)> {
        None
    }
    fn leave(&self);
    /// The effect is the last answer of `over`. The handler starts the action itself.
    fn dropped(&self, drag: &Drag, effect: DropEffect);
}
