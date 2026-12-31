//! The state of the window. Input changes it, engines report to it, drawing shows it.

use crate::band::Band;
use crate::choosing::Choosing;
use crate::engine::{Engine, Event};
use crate::geometry::{Color, Glide, Point, Rect};
use crate::glass::Light;
use crate::goal::LookedUp;
use crate::icons::Icon;
use crate::model::{self, Column, Focus, Pane, Reveal, Selection, Tab, same_path};
use crate::paper::Paper;
use crate::settings::{self, Beginning, Favorite, Group, Look, OpenPane, OpenTab, Order, Settings};
use crate::sheet::Sheet;
use crate::tags::{self, Tags};
use crate::text_field::TextField;
use crate::theme::{self, Theme};
use crate::ways::Ways;
use crate::weighing::Weighing;
use files::{Drive, Entry, Facts, FilesEvent, FolderState, Found, PreviewBody, SearchId, Thumbnail, ThumbnailKey};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use trellis_actions::api as actions;
use trellis_files::api as files;
use trellis_words::words;

/// Short waits stay invisible for this long.
pub const QUIET: Duration = Duration::from_millis(180);
/// Hovering this long shows a hint.
pub const TIP: Duration = Duration::from_millis(550);
/// Files held this long over a folder open it.
pub const SPRING: Duration = Duration::from_millis(750);
/// Letters typed within this time belong to one word.
pub const WORD_TIME: Duration = Duration::from_millis(1100);
/// Milliseconds between two states of the caret.
pub const BLINK: u64 = 530;
/// A question that comes up by itself takes no answer before it was on the screen for this long.
const SURPRISE: Duration = Duration::from_millis(250);
/// Work that began within this time is stopped and taken back without another word.
pub const LATELY: Duration = Duration::from_secs(10);
const SAVE_DELAY: Duration = Duration::from_millis(800);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Gives the chosen folder to the program that asked for one.
    GiveFolder,
    Open,
    OpenBelow,
    OpenTab,
    OpenTerminal,
    AdminTerminal,
    OpenCode,
    FolderColour,
    Colour(Option<tsuta_ui::emblems::Tone>),
    Visit(crate::integrations::Place),
    ShowInFolder,
    Cut,
    Copy,
    Paste,
    CopyPath,
    Gather,
    Rename,
    Recycle,
    DeleteForever,
    NewFolder,
    Properties,
    WindowsMenu,
    AddFavorite,
    RemoveFavorite(usize),
    RenameFavorite(usize),
    /// From one place among the favourites to another.
    MoveFavorite(usize, usize),
    /// Opens the list of ways to put files together and to sort them.
    ViewMenu,
    Sort(Order),
    Descending,
    Group(Group),
    /// Chooses the files of a group.
    ChooseGroup(usize),
    /// Folds all groups but this one.
    OnlyGroup(usize),
    FoldGroups,
    UnfoldGroups,
    ShowHidden,
    Details,
    Refresh,
    ChooseAll,
    /// Takes back whatever was done last.
    Undo,
    /// Takes back this work, unless something else was done since then.
    TakeBack(actions::ActionId),
    Back,
    Forward,
    Parent,
    Computer,
    Tiles,
    OneView,
    SplitView,
    Settings,
    Find,
    /// Looks for words in the files, or for their names again.
    FindInside,
    EditPath,
    NewWindow,
    NewTab,
    CloseTab,
    NextTab,
    OtherPane,
    LargePreview,
    PreviewPanel,
    MeasureFolder,
    /// Opens the map of what takes the room in a folder.
    SpaceMap,
    Failures,
    /// Opens the list of tags for the chosen files.
    Tags,
    Tag(u32),
    NewTag,
    ShowTag(u32),
    EditTag(u32),
    RemoveTag(u32),
    RestoreTag,
    /// Closing the window hides it.
    Tray,
    Hotkey,
    /// Trellis starts together with Windows.
    StartWithWindows,
    OpenFolders,
    WinE,
    ExternalTabs,
    /// Ends Trellis, wherever closing only hides it.
    Quit,
}

/// Everything that reacts to the mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    SaveName,
    UseWindows,
    Property(crate::properties::Button),
    Names(crate::names::Button),
    /// Covers what lies below it.
    Blank,
    /// Outside of an open menu or panel.
    Dismiss,
    Title,
    Minimize,
    Maximize,
    Close,
    Command(Command),
    History {
        pane: usize,
        forward: bool,
    },
    Parent(usize),
    Volume {
        pane: usize,
        letter: char,
    },
    ComputerPath(usize),
    VolumeThumb(usize),
    Crumb {
        pane: usize,
        column: usize,
    },
    Field,
    FindBox,
    ClearFind,
    /// Looks into the files, or only at their names.
    FindIn(bool),
    Tab(usize),
    CloseTab(usize),
    /// A folder that the program asking for one used lately.
    Recent(usize),
    Favorite(usize),
    FavoritesSpace,
    Drive(usize),
    Place(crate::integrations::Place),
    Tag(usize),
    SidebarEdge,
    Row {
        pane: usize,
        column: usize,
        row: usize,
    },
    /// Stands above a group of files and folds it.
    Heading {
        pane: usize,
        column: usize,
        section: usize,
    },
    ChooseGroup {
        pane: usize,
        column: usize,
        section: usize,
    },
    Space {
        pane: usize,
        column: usize,
    },
    PaneSpace(usize),
    Retry {
        pane: usize,
        column: usize,
    },
    ColumnEdge {
        pane: usize,
        column: usize,
    },
    ColumnThumb {
        pane: usize,
        column: usize,
    },
    PreviewEdge,
    PreviewPicture,
    /// Text, a table or the pages of a document, which the wheel scrolls.
    PreviewSheet,
    PreviewThumb,
    /// The name of a table in a workbook.
    TableName(usize),
    /// A part of the folder that was weighed.
    Part(usize),
    Found(usize),
    FoundSpace,
    FoundThumb,
    Menu(usize),
    Dialog(usize),
    ForAll,
    TagColor(usize),
    TagDone,
    Look(Look),
    Language(Option<trellis_words::Language>),
    GitHub,
    Glass,
    Compact(bool),
    Group(Group),
    Beginning(Beginning),
    Pause(actions::ActionId),
    Cancel(actions::ActionId),
}

/// Work that has to happen outside of the state, on the window itself.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Drag(Vec<actions::Item>),
    WindowsMenu {
        folder: PathBuf,
        paths: Vec<PathBuf>,
        at: Point,
    },
    CopyFiles {
        items: Vec<actions::Item>,
        cut: bool,
    },
    PasteFiles {
        into: PathBuf,
    },
    CopyText(String),
    PasteText {
        field: u64,
    },
    Minimize,
    ToggleMaximize,
    NewWindow,
    QuitAll,
    Close,
    /// Takes the window out of sight. Trellis stays ready.
    Hide,
    /// The icon beside the clock comes or goes.
    Tray,
    Hotkey,
    /// Ends an unfinished syllable of the input method.
    EndComposition,
    LookChanged,
    /// The text Windows shows for the window.
    Title(String),
    Progress(Progress),
    /// A question waits, which the user may not see.
    Attention,
    /// Something ended while the window was out of sight.
    Tell(String),
}

/// What the button in the taskbar tells about running work, in thousandths.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Progress {
    #[default]
    None,
    /// Not known yet how much there is.
    Counting,
    Part(u32),
    /// It was paused or needs an answer.
    Waiting(u32),
}

/// A file or folder a command works on, as the list showed it then.
#[derive(Clone, Debug, PartialEq)]
pub struct Chosen {
    pub path: PathBuf,
    pub folder: bool,
    /// None when no list showed it.
    pub created: Option<files::FileTime>,
}

impl Chosen {
    pub fn listed(folder: &Path, entry: &Entry) -> Chosen {
        Chosen { path: folder.join(&entry.name), folder: entry.folder, created: Some(entry.created) }
    }

    pub fn item(self) -> actions::Item {
        actions::Item { path: self.path, folder: self.folder }
    }

    /// Right before something is deleted for good, the engine compares it with this.
    pub fn doomed(self) -> actions::Doomed {
        actions::Doomed { path: self.path, shown: self.created.map(|created| (self.folder, created.0)) }
    }
}

/// What a command works on.
#[derive(Clone, Debug, PartialEq)]
pub struct Context {
    pub pane: usize,
    /// Folder that receives new items.
    pub folder: PathBuf,
    /// Folder that holds the chosen items.
    pub parent: PathBuf,
    pub items: Vec<Chosen>,
}

impl Context {
    pub fn paths(&self) -> Vec<PathBuf> {
        self.items.iter().map(|item| item.path.clone()).collect()
    }

    /// Exactly one folder is chosen.
    pub fn one_folder(&self) -> bool {
        matches!(self.items.as_slice(), [only] if only.folder)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Purpose {
    SaveName,
    Names,
    Path,
    Find,
    Rename {
        folder: PathBuf,
        name: OsString,
        is_folder: bool,
    },
    Favorite(usize),
    /// A tag gets its name and colour. A new one goes to the files it was made for.
    Tag {
        id: Option<u32>,
        color: usize,
        paths: Vec<PathBuf>,
        at: Point,
    },
}

pub struct Editing {
    pub purpose: Purpose,
    pub field: TextField,
    pub since: Instant,
    /// Tells this field from those before and after it.
    pub id: u64,
}

#[derive(Clone, Debug)]
pub struct MenuEntry {
    pub command: Command,
    pub text: String,
    pub icon: Option<Icon>,
    /// The colour of a tag.
    pub dot: Option<Color>,
    pub keys: &'static str,
    pub enabled: bool,
    pub checked: bool,
    pub line_before: bool,
}

pub struct Menu {
    pub at: Point,
    pub entries: Vec<MenuEntry>,
    pub lead: Option<usize>,
    pub context: Option<Context>,
    pub opened: Instant,
}

pub enum Dialog {
    Held(Box<crate::held::Held>),
    Delete {
        items: Vec<actions::Doomed>,
        no_bin: bool,
    },
    Conflict {
        id: actions::ActionId,
        conflict: actions::Conflict,
        for_all: bool,
    },
    Failures(Vec<actions::Failure>),
    /// The window is about to close while files are being copied.
    Leave,
}

impl Dialog {
    /// The button that does no harm when Enter comes too early. Whoever asks to delete for good
    /// expects that Enter does it, as in Windows.
    fn first_button(&self) -> usize {
        match self {
            Dialog::Conflict { .. } | Dialog::Delete { no_bin: true, .. } => 1,
            Dialog::Held(h) if !h.enabled(0) => self.last_button(),
            Dialog::Held(_) | Dialog::Delete { .. } | Dialog::Failures(_) | Dialog::Leave => 0,
        }
    }

    /// The button that calls everything off.
    pub fn last_button(&self) -> usize {
        match self {
            Dialog::Conflict { .. } => 3,
            Dialog::Leave => 2,
            Dialog::Delete { .. } => 1,
            Dialog::Failures(_) => 0,
            Dialog::Held(h) => h.labels().len() - 1,
        }
    }
}

/// Whether the window closes by itself once no work is left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Leaving {
    #[default]
    No,
    AfterWork,
    /// The work was called off. Whoever closes again does not want to wait for a dead drive.
    Now,
}

#[derive(Clone, Debug)]
pub struct Notice {
    pub text: String,
    pub action: Option<(&'static str, Command)>,
    pub until: Instant,
    pub bad: bool,
}

pub struct Job {
    pub status: actions::ActionStatus,
    pub since: Instant,
}

impl Job {
    /// How much is done, from 0 to 1.
    pub fn part(&self) -> f32 {
        let status = &self.status;
        let part = if status.bytes_total > 0 {
            status.bytes_done as f32 / status.bytes_total as f32
        } else {
            status.items_done as f32 / status.items_total.max(1) as f32
        };
        part.clamp(0.0, 1.0)
    }
}

/// What was asked of the write engine, for telling and showing the result.
#[derive(Default)]
pub struct Asked {
    pub retry: Option<actions::Request>,
    pub count: usize,
    pub renamed: Option<PathBuf>,
    pub rename_after: bool,
    /// What does not exist any more afterwards.
    pub deleted: Vec<actions::Doomed>,
    /// Letters of the drives whose free space changes.
    pub drives: Vec<char>,
    /// What was chosen in both panes at that moment.
    pub since: [Focus; 2],
    /// The kind of work that this takes back.
    pub undoes: Option<actions::ActionKind>,
    /// The user takes it back already, so it only has to stop.
    pub unwanted: bool,
}

/// How the wheel turned last.
#[derive(Clone, Copy)]
pub struct Spin {
    pub last: Instant,
    /// The earliest time for the next file, while the wheel goes through the files of the preview.
    pub next: Option<Instant>,
    /// The part of a notch since the last file. Fine wheels and touchpads send many small ones.
    pub part: f32,
}

/// What the preview shows.
#[derive(Default)]
pub struct Subject {
    pub path: PathBuf,
    pub entry: Option<Entry>,
    pub id: Option<files::PreviewId>,
    pub edge: u32,
    /// Since when the content is waited for.
    pub asked: Option<Instant>,
    pub facts: Facts,
    pub body: Option<PreviewBody>,
    /// A text or the table in sight, ready for reading.
    pub sheet: Sheet,
    /// Which table of a workbook is in sight.
    pub table: usize,
    /// How far the names of the tables are moved to the left, and how far they can go.
    pub names: Glide,
    pub names_most: f64,
    /// The table whose name was brought into sight last.
    pub named: Option<usize>,
    /// The pages of a document.
    pub paper: Option<Paper>,
    /// How much larger the large view shows pages, in notches of the mouse wheel.
    pub zoom: Glide,
    /// The place in the area that stays where it is while pages grow.
    pub hold: Option<Point>,
    pub due: Option<Instant>,
    pub scroll: Glide,
    /// When the wheel came to the beginning or the end of the content.
    pub ended: Option<Instant>,
    /// How far wide tables are moved to the left.
    pub aside: Glide,
    /// How far both can go, to the side and down.
    pub limits: (f64, f64),
    /// Where the content was drawn, and how high all of it is.
    pub area: Rect,
    pub content: f64,
    /// The page or table that has to come into sight, and the line.
    pub seek: (Option<usize>, Option<usize>),
    /// Which part of a text was above the window before it was written for another width.
    pub read: Option<f64>,
    /// What takes the room in a folder.
    pub weighing: Option<Weighing>,
}

pub struct Find {
    pub id: Option<SearchId>,
    /// The pane that shows the results in place of its columns.
    pub pane: usize,
    /// Shows everything that carries this tag instead of names that match.
    pub tag: Option<u32>,
    /// Looks for words in the files instead of names.
    pub inside: bool,
    pub root: PathBuf,
    pub text: String,
    pub found: Vec<Found>,
    pub folders_read: u64,
    pub complete: bool,
    pub asked: Instant,
    pub selection: Selection,
    pub scroll: Glide,
    pub area: Rect,
    /// How high one result is.
    pub row: f32,
    pub due: Option<Instant>,
}

impl Find {
    /// Nothing is looked for yet.
    pub fn below(pane: usize, root: PathBuf, now: Instant) -> Find {
        Find {
            id: None,
            pane,
            tag: None,
            inside: false,
            root,
            text: String::new(),
            found: Vec::new(),
            folders_read: 0,
            complete: true,
            asked: now,
            selection: Selection::default(),
            scroll: Glide::default(),
            area: Rect::default(),
            row: 32.0,
            due: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Grab {
    /// The press may still become a drag of files.
    Files,
    /// The press was used up by a drag.
    Done,
    /// Pulls a rectangle that chooses files.
    Band,
    Column {
        width: f32,
    },
    Sidebar {
        width: f32,
    },
    Preview {
        width: f32,
    },
    /// Carries a favourite to another place.
    Favorite,
    Thumb {
        scroll: f64,
    },
    /// Moves enlarged pages with the mouse.
    Pages {
        aside: f64,
        scroll: f64,
    },
    Text,
    Glass,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Press {
    pub target: Target,
    pub at: Point,
    pub button: Button,
    pub grab: Option<Grab>,
    /// Several chosen rows stay chosen until the button goes up, so all of them can be dragged.
    pub collapse: bool,
}

/// The first of several quick clicks. The columns may have moved when the second one arrives.
#[derive(Clone, Debug, PartialEq)]
pub struct FirstClick {
    pub target: Target,
    pub file: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DropPlace {
    /// None stands for the recycle bin.
    pub into: Option<PathBuf>,
    pub target: Target,
    pub since: Instant,
    pub effect: actions::DropEffect,
}

/// Letters typed to jump to a name.
#[derive(Default)]
pub struct Typed {
    pub text: String,
    pub composing: String,
    pub at: Option<Instant>,
}

/// A path that was typed, opened or handed over. A server may take long to answer.
pub struct Looking {
    pub path: PathBuf,
    /// As in the answer.
    pub visit: Option<(usize, u64)>,
    pub since: Instant,
}

pub struct App {
    pub engine: Engine,
    pub settings: Settings,
    /// Siblings share user preferences but keep their own placement and open tabs.
    pub(crate) preferences: u64,
    pub(crate) siblings: bool,
    pub save_due: Option<Instant>,
    /// This window is only there to choose a folder for another program.
    pub choosing: Option<Choosing>,
    /// The desktop asked for only the Properties card.
    pub(crate) detached: Option<crate::properties::Detached>,
    /// Closing the window may hide it instead, because it can be called back.
    pub resident: bool,
    /// The window is out of sight. Nothing is drawn until it comes back.
    pub hidden: bool,
    /// As Windows knew it when the settings were opened.
    pub starts_with_windows: bool,
    pub open_folders: bool,
    pub win_e: bool,
    pub changing_associations: bool,
    pub theme: Theme,
    /// What the documents without a ground of their own are written with.
    pub ink: files::Ink,
    pub system_dark: bool,
    /// Windows transparency effects.
    pub see_through: bool,
    /// Physical pixels per device independent pixel.
    pub scale: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
    pub now: Instant,
    pub painted: Instant,
    pub dirty: bool,

    pub tabs: Vec<Tab>,
    pub tab: usize,
    /// Nobody used the folder yet that came with the start.
    pub fresh: bool,
    pub drives: Arc<[Drive]>,
    pub integrations: crate::integrations::Integrations,
    pub sidebar_scroll: Glide,
    pub sidebar_area: Rect,
    pub sidebar_most: f64,
    /// The panel with the preview, while it is in sight.
    pub preview_area: Rect,
    /// The rows of the favourites as they were drawn last.
    pub favorites_area: Rect,
    /// A favourite on its way, and the gap between the others it would go to.
    pub carried: Option<(usize, usize)>,
    pub thumbnails: HashMap<ThumbnailKey, (Thumbnail, u64)>,
    pub wanted: Vec<ThumbnailKey>,
    pub asked_thumbnails: Vec<ThumbnailKey>,
    pub frame: u64,

    pub subject: Subject,
    pub find: Option<Find>,
    pub editing: Option<Editing>,
    pub batch: Option<Box<crate::names::Names>>,
    pub properties: Option<Box<crate::properties::Card>>,
    pub(crate) win: crate::companion::Reports,
    pub(crate) spoken: Option<Vec<crate::aloud::Named>>,
    /// How many fields there were so far.
    pub fields: u64,
    pub looking: Option<Looking>,
    /// A file another program asked for, and the line it is about.
    pub line: Option<(PathBuf, u32)>,
    /// Paths that open as soon as no question, no half typed name and no held mouse button is in the way.
    pub postponed: Vec<LookedUp>,
    /// Grows for a pane whenever another folder comes into sight there or is asked for.
    pub visits: [u64; 2],
    pub typed: Typed,
    pub menu: Option<Menu>,
    pub settings_open: Option<Instant>,
    pub dialogs: VecDeque<Dialog>,
    /// The dialog button the keyboard is on.
    pub dialog_button: usize,
    /// When the dialog in front came up.
    pub dialog_since: Instant,
    pub large: Option<Instant>,

    pub jobs: Vec<Job>,
    pub asked: HashMap<actions::ActionId, Asked>,
    pub notice: Option<Notice>,
    pub failures: Vec<actions::Failure>,
    /// What can be taken back next.
    pub undo: Option<(actions::ActionId, actions::ActionKind)>,
    pub cut: HashSet<PathBuf>,
    /// How often files went to the clipboard from here.
    pub copies: u64,
    pub leaving: Leaving,
    pub tags: Tags,
    /// The tag that was deleted last, with everything that carried it.
    pub removed_tag: Option<tags::Removed>,

    pub areas: Vec<(Rect, Target)>,
    /// Icons and names of the files in sight, without the free rest of their rows.
    pub names: Vec<Rect>,
    pub mouse: Option<Point>,
    pub mouse_moved: Instant,
    pub hover: Option<Target>,
    pub press: Option<Press>,
    pub spin: Option<Spin>,
    pub first_click: Option<FirstClick>,
    pub band: Option<Band>,
    pub drop: Option<DropPlace>,
    /// Files are held over the window.
    pub files_above: bool,
    /// Text and place of the hint under the mouse.
    pub tip: Option<(String, Rect)>,
    pub tip_visible: bool,
    /// Whoever clicks or types needs no hint until the mouse goes to something else.
    pub no_tip: bool,
    /// A column that takes the width of its longest name with the next picture.
    pub fit: Option<(usize, usize)>,
    /// When the choice of a column opens its folder, after a held key.
    pub follow_due: Option<(Instant, usize, usize)>,
    /// Something above covers what is being drawn.
    pub covered: bool,
    /// Something is still gliding or turning.
    pub moving: bool,
    pub title: String,
    pub progress: Progress,
    pub requests: Vec<Request>,
}

impl App {
    pub fn new(engine: Engine, settings: Settings, start: Option<PathBuf>, now: Instant) -> App {
        App::begin(engine, settings, start, None, now)
    }

    pub fn begin(engine: Engine, settings: Settings, start: Option<PathBuf>, choosing: Option<Choosing>, now: Instant) -> App {
        Self::with_tags(engine, settings, start, choosing, now, None)
    }

    pub(crate) fn with_tags(
        engine: Engine,
        settings: Settings,
        start: Option<PathBuf>,
        choosing: Option<Choosing>,
        now: Instant,
        tags: Option<Tags>,
    ) -> Self {
        let mut app = App::empty(engine, settings, choosing, now, tags);
        app.restore(start);
        if !app.engine.store.troubles.is_empty() {
            app.say(app.engine.store.troubles.join(" "), None, true);
        }
        app
    }

    pub fn for_properties(engine: Engine, settings: Settings, paths: Vec<PathBuf>, now: Instant) -> Self {
        let mut app = App::empty(engine, settings, None, now, Some(Tags::default()));
        app.tabs.push(Tab::default());
        app.detached = Some(Default::default());
        app.show_properties(paths);
        app
    }

    fn empty(mut engine: Engine, settings: Settings, choosing: Option<Choosing>, now: Instant, tags: Option<Tags>) -> Self {
        let language = settings.language.unwrap_or_else(trellis_words::Language::windows);
        if language != trellis_words::Language::current() {
            language.select();
            engine.files.refresh_drives();
        }
        let tags = tags.unwrap_or_else(|| Tags::load(&mut engine.store));
        let mut app = App {
            engine,
            settings,
            preferences: 0,
            siblings: false,
            save_due: None,
            choosing,
            detached: None,
            resident: false,
            hidden: false,
            starts_with_windows: false,
            open_folders: false,
            win_e: false,
            changing_associations: false,
            theme: theme::LIGHT,
            ink: files::Ink::default(),
            system_dark: false,
            see_through: true,
            scale: 1.0,
            width: 0.0,
            height: 0.0,
            maximized: false,
            now,
            painted: now,
            dirty: true,
            tabs: Vec::new(),
            tab: 0,
            fresh: false,
            drives: Arc::new([]),
            integrations: Default::default(),
            sidebar_scroll: Glide::default(),
            sidebar_area: Rect::default(),
            sidebar_most: 0.0,
            preview_area: Rect::default(),
            favorites_area: Rect::default(),
            carried: None,
            thumbnails: HashMap::new(),
            wanted: Vec::new(),
            asked_thumbnails: Vec::new(),
            frame: 0,
            subject: Subject::default(),
            find: None,
            editing: None,
            batch: None,
            properties: None,
            win: Default::default(),
            spoken: None,
            fields: 0,
            looking: None,
            line: None,
            postponed: Vec::new(),
            visits: [0; 2],
            typed: Typed::default(),
            menu: None,
            settings_open: None,
            dialogs: VecDeque::new(),
            dialog_button: 0,
            dialog_since: now,
            large: None,
            jobs: Vec::new(),
            asked: HashMap::new(),
            notice: None,
            failures: Vec::new(),
            undo: None,
            cut: HashSet::new(),
            copies: 0,
            leaving: Leaving::No,
            tags,
            removed_tag: None,
            areas: Vec::new(),
            names: Vec::new(),
            mouse: None,
            mouse_moved: now,
            hover: None,
            press: None,
            spin: None,
            first_click: None,
            band: None,
            drop: None,
            files_above: false,
            tip: None,
            tip_visible: false,
            no_tip: false,
            fit: None,
            follow_due: None,
            covered: false,
            moving: false,
            title: String::new(),
            progress: Progress::None,
            requests: Vec::new(),
        };
        app.apply_look();
        app
    }

    pub fn apply_look(&mut self) {
        let dark = match self.settings.look {
            Look::System => self.system_dark,
            Look::Light => false,
            Look::Dark => true,
        };
        let mut theme = if dark { theme::DARK } else { theme::LIGHT };
        let strength = self.settings.glass;
        let milky = |tint: Color| {
            let alpha =
                if strength < 0.5 { tint.a * (0.35 + 1.3 * strength) } else { tint.a + (0.97 - tint.a) * (strength - 0.5) * 2.0 };
            tint.alpha(alpha)
        };
        theme.glass_side = milky(theme.glass_side);
        theme.glass_list = milky(theme.glass_list);
        if self.theme != theme {
            self.theme = theme;
            self.requests.push(Request::LookChanged);
            self.dirty = true;
        }
        self.refresh_ink();
    }

    /// Lets texts without pages of their own be written for the present look and the room they have.
    fn refresh_ink(&mut self) {
        // In the panel their letters get the size of other text there.
        const POINT: f32 = 1.05;
        let room = ((self.settings.preview_width - 24.0) / POINT / 10.0).round() * 10.0;
        let ink = self.theme.page_ink(if self.large.is_some() { files::Ink::default().width } else { room as u16 });
        if self.ink == ink {
            return;
        }
        self.ink = ink;
        self.engine.files.set_ink(ink);
        if let Some(paper) = self.subject.paper.as_mut().filter(|paper| !paper.has_ground()) {
            paper.recolour();
            self.subject.edge = 0;
            self.ask_preview();
        }
    }

    /// What shines through the window, unless Windows shows no transparency.
    pub fn light(&self) -> Option<Light> {
        self.see_through.then_some(self.theme.light)
    }

    fn restore(&mut self, start: Option<PathBuf>) {
        if self.choosing.is_some() {
            let folder = start.unwrap_or_else(|| self.first_place());
            self.tabs.push(Tab::default());
            self.pane_mut().only_folders = self.folders_only();
            let root = self.root_for(&folder, 0);
            self.go_to(0, &root, &folder, false);
            return;
        }
        let saved = std::mem::take(&mut self.settings.tabs);
        let last = self.settings.beginning == Beginning::Last;
        for tab in saved.iter().filter(|_| last) {
            let mut open = Tab { split: tab.split, ..Tab::default() };
            for (pane, place) in [(0, Some(&tab.upper)), (1, tab.lower.as_ref())] {
                if place.is_some_and(|place| place.computer) {
                    open.panes[pane].show_computer(&self.engine.files, None);
                    continue;
                }
                if let Some(place) =
                    place.filter(|place| !place.folder.is_empty() && !trellis_files::is_wsl(Path::new(&place.folder)))
                {
                    let (root, folder) = (Path::new(&place.root), Path::new(&place.folder));
                    open.panes[pane].from_drive = place.from_drive;
                    open.panes[pane].show(&self.engine.files, self.settings.view(), root, folder, self.now);
                    open.panes[pane].at_end = true;
                }
            }
            if !open.panes[0].is_open() && open.panes[1].is_open() {
                open.panes.swap(0, 1);
            }
            if open.panes[0].is_open() {
                open.split &= open.panes[1].is_open();
                self.tabs.push(open);
            }
        }
        self.tab = self.settings.tab.min(self.tabs.len().saturating_sub(1));
        if self.tabs.is_empty() {
            let root = self.first_place();
            self.tabs.push(Tab::default());
            self.go_to(0, &root, &root, false);
            self.fresh = true;
        }
        if let Some(start) = start {
            let root = self.root_for(&start, 0);
            self.go_to(0, &root, &start, false);
        }
    }

    pub fn first_place(&self) -> PathBuf {
        let folders = self.settings.favorites.iter().map(|favorite| PathBuf::from(&favorite.path));
        let first = folders.into_iter().find(|path| path.is_absolute() && !trellis_files::is_wsl(path));
        first.or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("C:\\"))
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.tab]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.tab]
    }

    pub fn pane(&self) -> &Pane {
        self.tab().pane()
    }

    pub fn pane_mut(&mut self) -> &mut Pane {
        self.tab_mut().pane_mut()
    }

    pub fn row_height(&self) -> f32 {
        if self.settings.compact { 30.0 } else { 36.0 }
    }

    /// The search results, while they are the list in focus. The other pane works beside them.
    pub fn found(&self) -> Option<&Find> {
        self.find.as_ref().filter(|find| find.pane == self.tab().active)
    }

    pub fn found_mut(&mut self) -> Option<&mut Find> {
        let active = self.tab().active;
        self.find.as_mut().filter(|find| find.pane == active)
    }

    pub fn focus_of_panes(&self) -> [Focus; 2] {
        self.tab().panes.each_ref().map(Pane::focus_now)
    }

    /// A question is open or a name is half typed, so what is shown has to stay.
    pub fn is_occupied(&self) -> bool {
        let naming = |editing: &Editing| {
            matches!(editing.purpose, Purpose::Names | Purpose::Rename { .. } | Purpose::Favorite(_) | Purpose::Tag { .. })
        };
        !self.dialogs.is_empty() || self.properties.is_some() || self.editing.as_ref().is_some_and(naming)
    }

    /// Whether another folder can come into sight by itself. What lies under a mouse button that is held down
    /// has to stay there too.
    pub fn may_go(&self) -> bool {
        self.press.is_none() && !self.is_occupied()
    }

    /// Keeps what the next start needs.
    pub fn keep(&mut self) {
        self.keep_window(false);
    }

    pub(crate) fn keep_window(&mut self, quitting: bool) {
        if let Some(settings) = self.snapshot(quitting) {
            self.settings.tabs.clone_from(&settings.tabs);
            self.engine.store.write(settings::FILE, settings);
            self.tags.keep(&self.engine.store);
        }
    }

    /// A timed checkpoint goes straight to the writer. It needs neither a second
    /// copy of every path nor another copy of every tag.
    fn snapshot(&mut self, quitting: bool) -> Option<Settings> {
        self.save_due = None;
        if self.choosing.is_some() || self.detached.is_some() {
            return None;
        }
        self.settings.tabs.clear();
        self.settings.tab = self.tab;
        self.settings.resume_tabs = self.resident && self.settings.tray && !quitting;
        let mut settings = self.settings.clone();
        let place = |pane: &Pane| {
            if pane.computer.is_some() {
                return Some(OpenPane { computer: true, ..OpenPane::default() });
            }
            Some(OpenPane {
                computer: false,
                root: pane.root()?.to_str()?.to_owned(),
                folder: pane.folder()?.to_str()?.to_owned(),
                from_drive: pane.from_drive,
            })
        };
        settings.tabs = self
            .tabs
            .iter()
            .filter_map(|tab| Some(OpenTab { upper: place(&tab.panes[0])?, lower: place(&tab.panes[1]), split: tab.split }))
            .collect();
        Some(settings)
    }

    /// Coalesce rapid navigation without postponing the checkpoint indefinitely.
    pub(crate) fn tabs_changed(&mut self) {
        if !self.resident || !(self.settings.tray || self.settings.beginning == Beginning::Last) {
            return;
        }
        self.save_due.get_or_insert(self.now + SAVE_DELAY);
    }

    pub fn settings_changed(&mut self) {
        self.preferences += 1;
        self.save_due = Some(self.now + SAVE_DELAY);
        self.dirty = true;
    }

    pub fn say(&mut self, text: impl Into<String>, action: Option<(&'static str, Command)>, bad: bool) {
        self.drop_notice();
        let seconds = if bad || action.is_some() { 9 } else { 4 };
        let text = text.into();
        if self.hidden {
            self.requests.push(Request::Tell(text.clone()));
        }
        self.notice = Some(Notice { text, action, until: self.now + Duration::from_secs(seconds), bad });
        self.dirty = true;
    }

    /// Takes the sentence away. A press on its button does not count for the button of the next one.
    pub fn drop_notice(&mut self) {
        if let Some(notice) = self.notice.take() {
            let button = notice.action.map(|(_, command)| Target::Command(command));
            self.press.take_if(|press| Some(press.target) == button);
            self.dirty = true;
        }
    }

    pub fn drive_of(&self, path: &Path) -> Option<&Drive> {
        let text = path.to_string_lossy();
        let mut letters = text.chars();
        let letter = letters.next()?.to_ascii_uppercase();
        if letters.next() != Some(':') {
            return None;
        }
        self.drives.iter().find(|drive| drive.letter == letter)
    }

    /// The letter of the drive a path lies on, and the one behind a SUBST letter.
    pub fn letters_of(&self, path: &Path) -> Vec<char> {
        let Some(drive) = self.drive_of(path) else {
            return Vec::new();
        };
        let behind = drive.target.as_deref().and_then(|target| self.drive_of(target)).map(|behind| behind.letter);
        [Some(drive.letter), behind].into_iter().flatten().collect()
    }

    /// How a folder is called at the start of the path and on a tab.
    pub fn label(&self, path: &Path, from_drive: bool) -> String {
        if !from_drive
            && let Some(favorite) = self.settings.favorites.iter().find(|favorite| same_path(Path::new(&favorite.path), path))
        {
            return favorite.name.clone();
        }
        if let Some(drive) = self.drives.iter().find(|drive| same_path(&drive.root, path)) {
            return format!("{} {}:", drive.label, drive.letter);
        }
        path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
    }

    /// The start of the path for a folder that was asked for directly.
    pub fn root_for(&self, folder: &Path, pane: usize) -> PathBuf {
        if let Some(root) = self.tab().panes[pane].root().filter(|root| model::is_within(folder, root)) {
            return root.to_owned();
        }
        let favorites = self.settings.favorites.iter().map(|favorite| Path::new(&favorite.path));
        let around = favorites.filter(|path| path.is_absolute() && model::is_within(folder, path));
        match around.max_by_key(|path| path.as_os_str().len()) {
            Some(nearest) => nearest.to_owned(),
            None => folder.ancestors().last().unwrap_or(folder).to_owned(),
        }
    }

    /// Adds a favourite unless it is there already.
    pub fn add_favorite(&mut self, path: &Path) {
        let known = self.settings.favorites.iter().any(|favorite| same_path(Path::new(&favorite.path), path));
        if let Some(text) = path.to_str().filter(|_| !known) {
            let name = self.label(path, true);
            self.settings.favorites.push(Favorite { name, path: text.to_owned() });
            self.settings_changed();
        }
    }

    /// The user closes the window. Trellis stays ready out of sight, unless it was told not to.
    pub fn close(&mut self) {
        if self.resident && self.settings.tray && self.leaving != Leaving::Now {
            self.requests.push(Request::Hide);
        } else {
            self.quit();
        }
    }

    /// Ends Trellis. Asks first while files are being copied, and ends by itself when the work is done before
    /// an answer.
    pub fn quit(&mut self) {
        if !self.is_busy() || self.leaving == Leaving::Now {
            self.requests.push(Request::Close);
        } else if !self.dialogs.iter().any(|dialog| matches!(dialog, Dialog::Leave)) {
            self.menu = None;
            self.settings_open = None;
            self.leaving = Leaving::AfterWork;
            self.dialogs.push_front(Dialog::Leave);
            self.next_dialog();
        }
    }

    pub fn is_busy(&self) -> bool {
        !self.asked.is_empty() || !self.jobs.is_empty()
    }

    /// The window goes out of sight. What was half done in it ends, and nothing of the user is held any more.
    pub fn hide(&mut self) {
        self.leave_view();
        if self.find.as_ref().is_some_and(|find| !find.complete || find.due.is_some()) {
            self.close_find();
        }
        self.settings_open = None;
        self.press = None;
        self.carried = None;
        self.typed = Typed::default();
        self.mouse_leave();
        if let Some(paper) = &mut self.subject.paper {
            paper.rest();
        }
        self.hidden = true;
        self.engine.files.rest(true);
        // Rest cancels pending decodes. Ask for those same pictures again on return.
        self.asked_thumbnails.clear();
        self.wanted.clear();
    }

    /// The window comes back with everything as it is by now.
    pub fn appear(&mut self) {
        if std::mem::take(&mut self.hidden) {
            self.engine.files.rest(false);
            self.read_places();
            self.dirty = true;
            if self.subject.id.is_some() {
                self.subject.edge = 0;
                self.ask_preview();
            }
            // Counting ended when the window went out of sight.
            if self.subject.weighing.as_ref().is_some_and(|weighing| !weighing.complete) {
                self.weigh();
            }
        }
    }

    /// The user went to another window.
    pub fn left_alone(&mut self) {
        self.dirty |= self.menu.take().is_some();
        self.typed = Typed::default();
    }
}

/// Results of the engines.
impl App {
    pub fn events(&mut self, events: Vec<Event>) {
        for event in events {
            self.dirty = true;
            match event {
                Event::Files(event) => self.files_event(event),
                Event::Windows(result) => self.windows_result(result),
                Event::Properties(id, result) => self.property_result(id, result),
                Event::Unblocked(ok) => {
                    self.refresh_properties(None);
                    self.say(if ok { words().unblocked } else { words().unblock_failed }, None, !ok);
                }
                Event::Names { field, pattern, plan } => self.names_checked(field, pattern, plan),
                Event::Holders(retry, holders) if !holders.is_empty() => {
                    self.ask_user(Dialog::Held(Box::new(crate::held::Held::new(*retry, holders))))
                }
                Event::Holders(_, _) => (),
                Event::Waiting(id, wait) => self.waiting_for(id, wait.0),
                Event::Released(id, release) => self.released(id, release),
                Event::Changed(id) => {
                    if let Some(index) = self.dialogs.iter().position(|d| matches!(d,Dialog::Held(h) if h.retry.id==id)) {
                        self.dialogs.remove(index);
                        if index == 0 {
                            self.next_dialog();
                        }
                        self.say(words().changed, None, true);
                    }
                }
                Event::NoWindow(id, process) => {
                    if let Some(Dialog::Held(held)) = self.dialogs.front_mut()
                        && held.retry.id == id
                        && held.holder().process == process
                        && held.waiting.is_none()
                    {
                        held.message = Some(words().no_window);
                    }
                }
                Event::Actions(actions::ActionEvent::Status(status)) => self.action_status(status),
                Event::Actions(actions::ActionEvent::UndoAvailable(next)) => {
                    self.undo = next;
                    // The button beside an older sentence does nothing any more.
                    if let Some((_, Command::TakeBack(id))) = self.notice.as_ref().and_then(|notice| notice.action)
                        && next.is_none_or(|(next, _)| next != id)
                        && !self.asked.contains_key(&id)
                    {
                        self.drop_notice();
                    }
                }
                Event::Actions(actions::ActionEvent::OpenFailed { message, .. }) => self.say(message, None, true),
                Event::Associations(changed) => {
                    self.changing_associations = false;
                    self.read_associations();
                    if !changed {
                        self.say(words().association_failed, None, true);
                    }
                }
                Event::LookedUp(answer) => self.looked_up(answer),
                Event::Pasted { files, into, copies } => self.pasted(files, into, copies),
                Event::PastedText { text, field } => self.paste_text(text, field),
                Event::NotSaved(file) => {
                    let what = if file == tags::FILE { words().save_tags } else { words().save_settings };
                    self.say((words().save_failed)(what), None, true);
                }
            }
        }
        self.answer_when_ready();
        self.tell_progress();
    }

    /// The taskbar shows the work even while the window is out of sight.
    fn tell_progress(&mut self) {
        let jobs: Vec<&Job> = self.jobs.iter().filter(|job| self.now.duration_since(job.since) >= QUIET).collect();
        let part = jobs.iter().map(|job| job.part()).sum::<f32>() / jobs.len().max(1) as f32;
        let thousandths = (part * 1000.0) as u32;
        let is = |wanted: fn(&actions::ActionState) -> bool| jobs.iter().any(|job| wanted(&job.status.state));
        let progress = if jobs.is_empty() {
            Progress::None
        } else if is(|state| matches!(state, actions::ActionState::Paused | actions::ActionState::Asking(_))) {
            Progress::Waiting(thousandths)
        } else if is(|state| *state == actions::ActionState::Running) {
            Progress::Part(thousandths)
        } else {
            Progress::Counting
        };
        if self.progress != progress {
            self.progress = progress;
            self.requests.push(Request::Progress(progress));
        }
    }

    pub fn ask_user(&mut self, dialog: Dialog) {
        self.menu = None;
        self.settings_open = None;
        self.dialogs.push_back(dialog);
        self.requests.push(Request::Attention);
        if self.dialogs.len() == 1 {
            self.next_dialog();
        }
    }

    /// Call whenever another dialog came to the front.
    pub fn next_dialog(&mut self) {
        self.dialog_button = self.dialogs.front().map_or(0, Dialog::first_button);
        self.dialog_since = self.now;
        // A press belongs to the question it was made on.
        self.press.take_if(|press| matches!(press.target, Target::Dialog(_) | Target::ForAll));
        self.dirty = true;
    }

    /// Whether a click or a key can be meant for the question in front. One that just came up by itself was
    /// not seen yet.
    pub fn takes_answers(&self) -> bool {
        let expected = matches!(self.dialogs.front(), Some(Dialog::Delete { no_bin: false, .. }));
        expected || self.now >= self.dialog_since + SURPRISE
    }

    /// Nothing is deleted for good without this question.
    pub fn ask_to_delete(&mut self, items: Vec<actions::Doomed>, no_bin: bool) {
        self.ask_user(Dialog::Delete { items, no_bin });
    }

    fn files_event(&mut self, event: FilesEvent) {
        match event {
            FilesEvent::Drives(drives) => self.drives = drives,
            FilesEvent::Folder { id, state } => self.folder_state(id, state),
            FilesEvent::Thumbnail { key, result } => {
                if !self.hidden {
                    self.thumbnails.insert(key, (result, self.frame));
                }
            }
            FilesEvent::Preview { id, preview } => {
                if self.subject.id == Some(id) {
                    self.subject.facts = preview.facts;
                    self.subject.receive(preview.body);
                }
            }
            FilesEvent::Page { id, key, picture } => {
                if let Some(paper) = self.subject.paper.as_mut().filter(|_| self.subject.id == Some(id)) {
                    paper.receive(key, picture);
                }
            }
            FilesEvent::Search { id, found, folders_read, complete } => {
                let only_folders = self.folders_only();
                if let Some(find) = self.find.as_mut().filter(|find| find.id == Some(id)) {
                    find.found.extend(found.into_iter().filter(|found| !only_folders || found.entry.folder));
                    find.folders_read = folders_read;
                    find.complete = complete;
                }
            }
            FilesEvent::Weights { id, weights, complete, .. } => self.weighed(id, weights, complete),
        }
    }

    fn folder_state(&mut self, id: files::FolderId, state: FolderState) {
        let place = self.tabs.iter().enumerate().find_map(|(tab, open)| {
            open.panes.iter().enumerate().find_map(|(pane, shown)| {
                shown.columns.iter().position(|column| column.id == id).map(|column| (tab, pane, column))
            })
        });
        let Some((tab, pane, index)) = place else {
            return;
        };
        let row_height = self.row_height();
        let in_front = tab == self.tab;
        let may_choose = self.may_choose();
        let choosing = self.choosing.is_some();
        let mut missing = None;
        let mut listed = None;
        let mut complete = false;
        let shown = &mut self.tabs[tab].panes[pane];
        let column = &mut shown.columns[index];
        match state {
            FolderState::Listing(listing) => {
                // Never back to an older state.
                if listing.revision < column.revision {
                    return;
                }
                let reveal = column.reveal.take().filter(|_| may_choose);
                shown.columns[index].reveal =
                    reveal.filter(|reveal| !reveal.shown.is_empty() || shown.is_still_at(&reveal.since));
                let column = &mut shown.columns[index];
                if in_front {
                    if let Some(band) = self.band.as_mut().filter(|band| band.place == Some((pane, index))) {
                        band.kept.follow(column.entries(), &listing.entries);
                    }
                    follow_press(&mut self.press, (pane, index), column.entries(), &listing.entries);
                }
                complete = listing.complete;
                let received = column.receive(listing);
                column.scroll.to = column.scroll.to.min(column.max_scroll(row_height));
                listed = in_front.then(|| column.path.clone());
                if received.revealed {
                    self.revealed(tab, pane, index, received.rename);
                }
            }
            FolderState::Failed(failure) => {
                if in_front {
                    follow_press(&mut self.press, (pane, index), column.entries(), &[]);
                }
                let vanished = failure.reason == files::Reason::NotFound && (choosing || column.listing.is_some());
                column.fail(failure);
                if vanished && index > 0 {
                    missing = choosing.then(|| column.path.clone());
                    shown.close_behind(&self.engine.files, index - 1);
                    self.tabs_changed();
                }
            }
        }
        if let Some(missing) = missing {
            let name = missing.file_name().unwrap_or(missing.as_os_str()).to_string_lossy();
            self.say((words().parent_opened)(&name), None, false);
        }
        if in_front {
            self.check_rename();
            self.choice_changed(false);
        }
        if let Some(folder) = listed {
            if complete {
                self.refresh_colours(&folder);
            }
            self.listed(&folder);
        }
    }

    /// Nobody renames something that is gone, or that became something else under the same name.
    fn check_rename(&mut self) {
        if self.properties.is_some() {
            return;
        }
        let Some(Editing { purpose: Purpose::Rename { folder, name, is_folder }, .. }) = &self.editing else {
            return;
        };
        let file = (name.as_os_str(), *is_folder);
        let holds = |column: &Column| {
            let listing = column.listing.as_ref().filter(|_| column.path == *folder);
            listing.is_some_and(|listing| !listing.complete || listing.entries.iter().any(|entry| model::identity(entry) == file))
        };
        if !self.tab().panes.iter().flat_map(|pane| &pane.columns).any(holds) {
            self.cancel_editing();
            self.say(words().rename_missing, None, true);
        }
    }

    /// Whether files can be chosen for the user. A menu, a question, a half typed name and a mouse button that
    /// is held down belong to what is chosen now.
    fn may_choose(&self) -> bool {
        self.menu.is_none() && self.may_go()
    }

    /// New items appeared and were chosen.
    fn revealed(&mut self, tab: usize, pane: usize, index: usize, rename: bool) {
        self.go_on_with(tab, pane, index, rename);
        if let Some(column) = self.tabs[tab].panes[pane].columns.get_mut(index) {
            column.seek(false);
        }
    }

    fn go_on_with(&mut self, tab: usize, pane: usize, index: usize, rename: bool) {
        let shown = &mut self.tabs[tab].panes[pane];
        let column = &shown.columns[index];
        let already_open = column.open_row.is_some() && column.open_row == column.selection.lead;
        let first = column.chosen_paths().into_iter().next();
        shown.work_in(index);
        shown.given = Some(shown.focus_now());
        let in_sight = tab == self.tab && (pane == 0 || self.tab().split);
        if !in_sight {
            return;
        }
        let free = pane == self.tab().active && self.editing.is_none();
        if let Some(path) = first.filter(|_| rename && free) {
            self.begin_rename(&path);
        } else if !already_open {
            self.follow_choice(pane, index);
        }
    }

    fn action_status(&mut self, status: actions::ActionStatus) {
        let id = status.id;
        let ended = matches!(status.state, actions::ActionState::Finished | actions::ActionState::Cancelled);
        let place = self.jobs.iter().position(|job| job.status.id == id);
        // Work that has ended does not come back.
        if !self.asked.contains_key(&id) {
            return;
        }
        self.win.status(&status, self.now);
        // A reserved deed is temporarily absent from history. Its own final
        // status tells us whether it was taken back, even when other jobs finish first.
        if ended
            && self.win.connected()
            && (status.undoes.is_some() || !self.asked.iter().any(|(work, asked)| *work != id && asked.undoes.is_some()))
        {
            let success = status.failures.is_empty() && status.state == actions::ActionState::Finished;
            self.win.history(self.engine.actions.history(), status.undoes.map(|id| (id, success)));
        }
        if !matches!(status.state, actions::ActionState::Asking(_)) {
            let obsolete = |dialog: &Dialog| matches!(dialog, Dialog::Conflict { id: asked, .. } if *asked == id);
            let in_front = self.dialogs.front().is_some_and(obsolete);
            self.dialogs.retain(|dialog| !obsolete(dialog));
            if in_front {
                self.next_dialog();
            }
        }
        if ended {
            // After a long wait the user is somewhere else already, so the choice there stays.
            let quick = place.is_none_or(|place| self.now.duration_since(self.jobs[place].since) < Duration::from_secs(5));
            if let Some(place) = place {
                self.jobs.remove(place);
            }
            self.action_ended(status, quick);
            return;
        }
        if let actions::ActionState::Asking(conflict) = &status.state {
            let known = |dialog: &Dialog| matches!(dialog, Dialog::Conflict { id: asked, conflict: shown, .. } if *asked == id && shown == conflict);
            if !self.dialogs.iter().any(known) {
                self.ask_user(Dialog::Conflict { id, conflict: conflict.clone(), for_all: false });
            }
        }
        match place {
            Some(place) => self.jobs[place].status = status,
            None => self.jobs.push(Job { status, since: self.now }),
        }
    }

    fn action_ended(&mut self, status: actions::ActionStatus, quick: bool) {
        let mut asked = self.asked.remove(&status.id).unwrap_or_default();
        let rename = status.kind == actions::ActionKind::Rename || asked.undoes == Some(actions::ActionKind::Rename);
        self.refresh_properties(status.results.first().filter(|_| rename));
        let count = asked.count.max(status.results.len()).max(1);
        if let Some(retry) = crate::held::Retry::of(&status, &mut asked) {
            self.find_holder(retry);
        }
        if let (Some(old), Some(new)) = (&asked.renamed, status.results.first()) {
            self.follow_rename(old, new);
        }
        if !status.failures.is_empty() {
            self.reconsider();
        }
        if let Some(choosing) = self.choosing.as_mut().filter(|_| status.kind == actions::ActionKind::NewFolder) {
            choosing.made.extend_from_slice(&status.results);
        }
        let failed: HashSet<&Path> = status.failures.iter().map(|failure| failure.path.as_path()).collect();
        let deleted = asked.deleted.iter().filter(|item| !failed.contains(item.path.as_path()));
        // Nobody knows how far a cancelled deletion came.
        let deleted = deleted.filter(|_| status.state == actions::ActionState::Finished);
        let deleted: Vec<PathBuf> = deleted.map(|item| item.path.clone()).collect();
        self.tags_follow(&status, &deleted);
        if self.find.is_some() {
            let ways = Ways::of(&status, Path::to_owned);
            let moved =
                |path: &Path| status.kind != actions::ActionKind::Copy && !ways.ends(path).is_empty() && !ways.is_split(path);
            let deleted: HashSet<&Path> = deleted.iter().map(PathBuf::as_path).collect();
            self.leave_found(|path| moved(path) || path.ancestors().any(|step| deleted.contains(step)));
        }
        if quick && !asked.unwanted && status.kind != actions::ActionKind::Attributes {
            self.reveal(&status.results, asked.rename_after, &asked.since);
        }
        let mut drives = std::mem::take(&mut asked.drives);
        if status.kind == actions::ActionKind::Undo
            && let Some(folder) = self.pane().folder()
        {
            drives = self.letters_of(folder);
        }
        drives.sort_unstable();
        drives.dedup();
        drives.into_iter().for_each(|letter| self.engine.files.refresh_drive(letter));

        if self.leaving != Leaving::No && !status.failures.is_empty() {
            self.leaving = Leaving::No;
            self.requests.push(Request::Attention);
            if matches!(self.dialogs.front(), Some(Dialog::Leave)) {
                self.dialogs.pop_front();
                self.next_dialog();
            }
        }
        if !asked.unwanted {
            self.tell_result(status, count, asked);
        } else if !self.take_back(status.id) {
            // Nothing was done yet, or nothing of it comes back.
            let whole = status.state == actions::ActionState::Finished && status.failures.is_empty();
            if whole { self.tell_result(status, count, asked) } else { self.say(words().stopped, None, false) }
        }
        if self.leaving != Leaving::No && !self.is_busy() {
            self.requests.push(Request::Close);
        }
    }

    fn tell_result(&mut self, status: actions::ActionStatus, count: usize, mut asked: Asked) {
        use actions::ActionKind::*;
        let no_bin = |failure: &actions::Failure| status.kind == Recycle && failure.reason == actions::Reason::RecycleUnavailable;
        let (no_bin, failures): (Vec<_>, Vec<_>) = status.failures.into_iter().partition(no_bin);
        if !no_bin.is_empty() {
            // The question is about the files that were chosen then, whatever has their names now.
            let no_bin: HashSet<PathBuf> = no_bin.into_iter().map(|failure| failure.path).collect();
            asked.deleted.retain(|item| no_bin.contains(&item.path));
            self.ask_to_delete(asked.deleted, true);
            if failures.is_empty() {
                return;
            }
        }
        if !failures.is_empty() {
            let text = match failures.as_slice() {
                [only] => only.message.clone(),
                several => (words().failed_count)(several.len() as u64),
            };
            self.failures = failures;
            self.say(text, Some((words().details, Command::Failures)), true);
            return;
        }
        let done = status.undoes.unwrap_or(status.id);
        let undo = self.undo.filter(|(id, _)| *id == done).map(|(id, _)| (words().undo, Command::TakeBack(id)));
        if status.state == actions::ActionState::Cancelled {
            self.say(words().stopped, undo, false);
            return;
        }
        match status.kind {
            Copy => self.say((words().copied)(count as u64), undo, false),
            Attributes => self.say(words().attributes_changed, undo, false),
            Move => self.say((words().moved)(count as u64), undo, false),
            Recycle => self.say((words().recycled)(count as u64), undo, false),
            DeleteForever => self.say((words().deleted)(count as u64), None, false),
            Undo => {
                let text = match asked.undoes {
                    Some(Copy) => words().undo_copy,
                    Some(Move) => words().undo_move,
                    Some(Recycle) => words().undo_recycle,
                    Some(Rename) => words().undo_rename,
                    Some(NewFolder) => words().undo_folder,
                    _ => words().undone,
                };
                self.say(text, None, false);
            }
            Rename if count > 1 => self.say((words().renamed_many)(count as u64), undo, false),
            Rename | NewFolder => {}
        }
    }

    /// Chooses items in every column that shows their folder, unless the user chose something else since then.
    pub fn reveal(&mut self, items: &[PathBuf], rename: bool, since: &[Focus; 2]) {
        let (active, split) = (self.tab().active, self.tab().split);
        for pane in (0..2).filter(|pane| *pane == active || split) {
            if self.tab().panes[pane].is_still_at(&since[pane]) {
                self.reveal_in(pane, items, rename && pane == active);
            }
        }
    }

    /// Chooses items in one pane.
    pub fn reveal_in(&mut self, pane: usize, items: &[PathBuf], rename: bool) {
        let folder = items.first().and_then(|item| item.parent()).filter(|_| self.may_choose());
        let Some(folder) = folder.map(Path::to_owned) else {
            return;
        };
        let shown = &mut self.tab_mut().panes[pane];
        let Some(index) = shown.columns.iter().position(|column| same_path(&column.path, &folder)) else {
            return;
        };
        let here = items.iter().filter(|item| item.parent() == Some(&folder));
        let names: Vec<OsString> = here.filter_map(|item| Some(item.file_name()?.to_owned())).collect();
        let since = shown.focus_now();
        let column = &mut shown.columns[index];
        column.reveal = Some(Reveal { names, rename, since, ..Reveal::default() });
        if let Some(listing) = column.listing.clone() {
            let complete = listing.complete;
            let received = column.receive(listing);
            // A busy watcher can be waiting to merge another burst. Don't leave the old name
            // selected after an action has already returned its new name.
            if complete && column.reveal.is_some() && !trellis_files::is_wsl(&column.path) {
                let id = column.id;
                self.engine.files.refresh_folder(id);
            }
            if received.revealed {
                self.revealed(self.tab, pane, index, received.rename);
            }
        }
    }

    /// Open columns move along when their folder gets another name.
    fn follow_rename(&mut self, old: &Path, new: &Path) {
        let view = self.settings.view();
        let moved = |path: &Path| match path.strip_prefix(old) {
            Ok(rest) if rest.as_os_str().is_empty() => new.to_owned(),
            Ok(rest) => new.join(rest),
            Err(_) => path.to_owned(),
        };
        let mut renamed = false;
        for pane in self.tabs.iter_mut().flat_map(|tab| &mut tab.panes) {
            let (Some(root), Some(folder)) = (pane.root().map(&moved), pane.folder().map(Path::to_owned)) else {
                continue;
            };
            if folder.starts_with(old) {
                let focus = pane.focus;
                pane.show(&self.engine.files, view, &root, &moved(&folder), self.now);
                pane.focus = focus.min(pane.columns.len().saturating_sub(1));
                renamed = true;
            }
        }
        if renamed {
            self.tabs_changed();
        }
        for favorite in &mut self.settings.favorites {
            if Path::new(&favorite.path).starts_with(old)
                && let Some(path) = moved(Path::new(&favorite.path)).to_str()
            {
                favorite.path = path.to_owned();
                self.preferences += 1;
                self.save_due = Some(self.now);
            }
        }
        if let Some(choosing) = &mut self.choosing {
            let known = choosing.wanted.iter_mut().chain(&mut choosing.recent).chain(&mut choosing.made);
            known.for_each(|path| *path = moved(path));
        }
    }
}

/// Keeps a press on its file when the rows move under the mouse, and ends it when the file is gone.
fn follow_press(press: &mut Option<Press>, place: (usize, usize), old: &[Entry], new: &[Entry]) {
    let Some(Press { target: Target::Row { pane, column, row }, grab, .. }) = press else {
        return;
    };
    if (*pane, *column) != place || *grab == Some(Grab::Band) {
        return;
    }
    let file = old.get(*row).map(model::identity);
    match file.and_then(|file| new.iter().position(|entry| model::identity(entry) == file)) {
        Some(next) => *row = next,
        None => *press = None,
    }
}

impl Subject {
    fn receive(&mut self, mut body: PreviewBody) {
        match &mut body {
            PreviewBody::Loading => return,
            PreviewBody::Text { text, truncated } => {
                self.sheet = Sheet::new(self.path.file_name().unwrap_or_default(), &std::mem::take(text), *truncated);
            }
            PreviewBody::Tables(tables) => {
                self.table = self.table.min(tables.len().saturating_sub(1));
                self.sheet = Sheet::of(tables, self.table);
            }
            PreviewBody::Pages(pages) => match &mut self.paper {
                Some(paper) => {
                    let (width, height) = (paper.widest(), paper.height(paper.lay()));
                    paper.update(pages.clone());
                    if !pages.paper && paper.widest() != width {
                        self.read.get_or_insert(self.scroll.at / height.max(1.0));
                    }
                }
                None => self.paper = Some(Paper::new(pages.clone())),
            },
            _ => {}
        }
        if !matches!(body, PreviewBody::Pages(_)) {
            self.paper = None;
            self.read = None;
        }
        self.asked = None;
        self.body = Some(body);
        self.look_for(self.seek);
    }

    /// Brings a page or table into sight and a line on it, as soon as they are there.
    pub fn look_for(&mut self, (page, line): (Option<usize>, Option<usize>)) {
        self.seek = (page, line);
        match &self.body {
            Some(PreviewBody::Tables(tables)) => {
                if let Some(table) = self.seek.0.take().filter(|table| *table != self.table && *table < tables.len()) {
                    self.sheet = Sheet::of(tables, table);
                    self.table = table;
                }
            }
            Some(PreviewBody::Text { .. }) => {}
            _ => return,
        }
        if let Some(line) = line {
            self.sheet.look_for(line);
        }
    }

    /// Whether there is something to scroll through.
    pub fn is_read(&self) -> bool {
        matches!(self.body, Some(PreviewBody::Text { .. } | PreviewBody::Tables(_) | PreviewBody::Pages(_)))
    }

    /// How many tables a workbook has.
    pub fn tables(&self) -> usize {
        if let Some(PreviewBody::Tables(tables)) = &self.body { tables.len() } else { 0 }
    }

    /// Opens another table of a workbook.
    pub fn show_table(&mut self, table: usize) {
        if let Some(PreviewBody::Tables(tables)) = &self.body
            && table != self.table
            && table < tables.len()
        {
            self.sheet = Sheet::of(tables, table);
            self.table = table;
            (self.scroll, self.aside) = Default::default();
        }
    }

    /// How much larger than usual the pages are in the large view.
    pub fn grown(&self) -> f32 {
        1.15f64.powf(self.zoom.at) as f32
    }
}

/// Time.
impl App {
    /// Runs what is due. Call before drawing and when the timer fires.
    pub fn tick(&mut self, now: Instant) {
        self.now = now;
        let due = |time: Option<Instant>| time.is_some_and(|time| time <= now);
        if due(self.typed.at.map(|at| at + WORD_TIME)) {
            if !self.typed.composing.is_empty() {
                self.requests.push(Request::EndComposition);
            }
            self.typed = Typed::default();
        }
        if due(self.subject.due) {
            self.subject.due = None;
            self.ask_preview();
        }
        if self.press.is_none_or(|press| press.target != Target::PreviewEdge) {
            self.refresh_ink();
        }
        if let Some((_, pane, column)) = self.follow_due.take_if(|(time, ..)| *time <= now) {
            self.follow_choice(pane, column);
        }
        if due(self.find.as_ref().and_then(|find| find.due)) {
            self.start_find();
        }
        if due(self.save_due)
            && let Some(settings) = self.snapshot(false)
        {
            self.engine.store.write(settings::FILE, settings);
        }
        if !self.postponed.is_empty() && self.may_go() {
            std::mem::take(&mut self.postponed).into_iter().for_each(|answer| self.looked_up(answer));
        }
        if due(self.notice.as_ref().map(|notice| notice.until)) {
            self.drop_notice();
        }
        if let Some(drop) = &self.drop
            && now >= drop.since + SPRING
            && let Target::Row { pane, column, row } = drop.target
            && self.tab().panes[pane].columns.get(column).is_some_and(|shown| shown.open_row != Some(row))
            && !self.is_occupied()
        {
            self.open_row(pane, column, row);
        }
    }

    /// When something changes by itself next.
    pub fn next_wake(&self) -> Option<Instant> {
        let now = self.now;
        if self.hidden {
            return [self.save_due, self.notice.as_ref().map(|notice| notice.until)].into_iter().flatten().min();
        }
        let later = |time: Instant| Some(time).filter(|time| *time > now);
        let caret = self.editing.as_ref().map(|editing| {
            let blinks = now.duration_since(editing.since).as_millis() as u64 / BLINK + 1;
            editing.since + Duration::from_millis(blinks * BLINK)
        });
        let columns = self.tab().panes.iter().flat_map(|pane| &pane.columns);
        let loading = columns.filter(|column| column.listing.is_none() && column.failure.is_none());
        let times = [
            self.subject.due,
            self.subject.asked.and_then(|asked| later(asked + QUIET)),
            self.subject.paper.as_ref().and_then(Paper::waiting).and_then(|since| later(since + QUIET)),
            self.find.as_ref().and_then(|find| find.due),
            self.follow_due.map(|(time, ..)| time),
            self.save_due,
            self.typed.at.map(|at| at + WORD_TIME),
            self.notice.as_ref().map(|notice| notice.until),
            caret,
            self.drop.as_ref().and_then(|drop| later(drop.since + SPRING)),
            self.jobs.iter().filter_map(|job| later(job.since + QUIET)).min(),
            self.looking.as_ref().and_then(|looking| later(looking.since + QUIET)),
            self.find.as_ref().filter(|find| !find.complete).and_then(|find| later(find.asked + QUIET)),
            later(self.mouse_moved + TIP).filter(|_| self.hover.is_some()),
            loading.filter_map(|column| later(column.asked + QUIET)).min(),
        ];
        times.into_iter().flatten().min()
    }
}
