use crate::screens::Screen;
use crate::settings::ThemeChoice;
use crate::state::{Command, Part};
use crate::words::{self, either};
use std::sync::Arc;
use trellis_actions::desktop::Entry;
use trellis_files::api::Picture;
use tsuta_shell::desk_menu::{Action, Menu, Size, Sort, View};
use tsuta_ui::icons::Icon;

pub(super) enum Choice {
    Run(Box<Command>),
    Verb(&'static str),
    Other(u32),
    More(Arc<[Row]>),
    None,
}

pub(super) struct Row {
    pub text: String,
    pub icon: Option<Icon>,
    pub picture: Option<Arc<Picture>>,
    pub ticked: bool,
    pub apart: bool,
    pub tool: bool,
    pub key: char,
    pub choice: Choice,
}

impl Row {
    fn new(text: &str, icon: Icon, key: char, choice: Choice) -> Self {
        Self { text: text.into(), icon: Some(icon), picture: None, ticked: false, apart: false, tool: false, key, choice }
    }

    fn run(text: &str, icon: Icon, key: char, command: Command) -> Self {
        Self::new(text, icon, key, Choice::Run(Box::new(command)))
    }

    fn more(text: &str, icon: Icon, key: char, rows: Vec<Row>) -> Self {
        let choice = if rows.is_empty() { Choice::None } else { Choice::More(rows.into()) };
        Self::new(text, icon, key, choice)
    }

    fn check(text: &str, key: char, ticked: bool, action: Action) -> Self {
        let row = Self::run(text, Icon::Check, key, Command::DesktopAction(action));
        Self { icon: None, ticked, ..row }
    }

    fn apart(self) -> Self {
        Self { apart: true, ..self }
    }

    pub fn enabled(&self) -> bool {
        !matches!(self.choice, Choice::None)
    }
}

fn view(v: View) -> Vec<Row> {
    let size = |text, key, size| Row::check(text, key, v.size == size, Action::Size(size));
    vec![
        size(either("큰 아이콘", "Large icons"), 'L', Size::Large),
        size(either("보통 아이콘", "Medium icons"), 'M', Size::Medium),
        size(either("작은 아이콘", "Small icons"), 'S', Size::Small),
        Row::check(either("아이콘 자동 정렬", "Auto arrange icons"), 'A', v.auto_arrange, Action::AutoArrange(!v.auto_arrange))
            .apart(),
        Row::check(either("아이콘을 모눈에 맞춤", "Align icons to grid"), 'I', v.align, Action::Align(!v.align)),
        Row::check(either("바탕 화면 아이콘 표시", "Show desktop icons"), 'D', v.icons, Action::Icons(!v.icons)).apart(),
    ]
}

fn sort(v: View) -> Vec<Row> {
    let by = |text, key, order| Row::check(text, key, v.sort == order, Action::Sort(order, v.descending));
    vec![
        by(either("이름", "Name"), 'N', Sort::Name),
        by(either("크기", "Size"), 'S', Sort::Size),
        by(either("유형", "Item type"), 'T', Sort::Type),
        by(either("수정한 날짜", "Date modified"), 'D', Sort::Date),
        Row::check(either("오름차순", "Ascending"), 'A', !v.descending, Action::Sort(v.sort, false)).apart(),
        Row::check(either("내림차순", "Descending"), 'E', v.descending, Action::Sort(v.sort, true)),
    ]
}

fn other(entry: &Entry) -> Row {
    let choice = if !entry.enabled {
        Choice::None
    } else if !entry.children.is_empty() {
        Choice::More(entry.children.iter().map(other).collect())
    } else if entry.id != 0 {
        Choice::Other(entry.id)
    } else {
        Choice::None
    };
    let picture = entry.icon.as_ref().map(|i| Arc::new(Picture { width: i.width, height: i.height, pixels: i.pixels.clone() }));
    Row {
        text: entry.text.clone(),
        key: '\0',
        icon: None,
        picture,
        ticked: entry.checked,
        apart: entry.line_before,
        choice,
        tool: false,
    }
}

fn find<'a>(items: &'a [Entry], verb: &str) -> Option<&'a Entry> {
    items.iter().find(|item| item.standard() == Some(verb))
}

fn standard(items: &[Entry], verb: &'static str, text: &str, icon: Icon, key: char) -> Row {
    let choice = match find(items, verb) {
        Some(item) if item.enabled && matches!(verb, "cut" | "copy") => Choice::Verb(verb),
        Some(item) => other(item).choice,
        None if verb == "undo" || verb == "paste" && !items.is_empty() => Choice::None,
        None => Choice::Verb(verb),
    };
    Row::new(text, icon, key, choice)
}

fn paste(items: &[Entry], files: bool) -> Row {
    let mut row = standard(items, "paste", either("붙여넣기", "Paste"), Icon::Paste, 'P');
    // An unhosted desktop menu can disable Paste even with files on the clipboard.
    if files {
        row.choice = Choice::Verb("paste");
    }
    row
}

fn new(items: &[Entry]) -> Vec<Row> {
    let new = find(items, "new").map_or(items, |item| item.children.as_slice());
    // We need the new path to edit its name on the live desktop.
    let mut folder = standard(new, "newfolder", either("폴더", "Folder"), Icon::FolderLine, 'F');
    if folder.enabled() {
        folder.choice = Choice::Verb("newfolder");
    }
    let mut rows = vec![folder, standard(new, "newlink", either("바로 가기", "Shortcut"), Icon::Link, 'S')];
    if let Some(menu) = find(items, "new") {
        let documents = menu.children.iter().filter(|item| !matches!(item.standard(), Some("newfolder" | "newlink")));
        for item in documents {
            let mut row = other(item);
            row.icon = Some(Icon::Page);
            row.apart |= rows.len() == 2;
            rows.push(row);
        }
    }
    rows
}

fn background(menu: &Menu, items: &[Entry], dark: bool, files: bool) -> Vec<Row> {
    let theme = if dark {
        Row::run(words::to_light(), Icon::Sun, 'L', Command::Theme(ThemeChoice::Light))
    } else {
        Row::run(words::to_dark(), Icon::Moon, 'L', Command::Theme(ThemeChoice::Dark))
    };
    let mut undo = standard(items, "undo", either("실행 취소", "Undo"), Icon::Undo, 'U');
    if let Some(item) = find(items, "undo") {
        undo.text.clone_from(&item.text);
    }
    let mut rows = vec![
        Row::more(either("보기", "View"), Icon::Eye, 'V', view(menu.view)),
        Row::more(either("정렬 기준", "Sort by"), Icon::TextLines, 'O', sort(menu.view)),
        Row::run(either("새로 고침", "Refresh"), Icon::Refresh, 'E', Command::DesktopAction(Action::Refresh)),
        Row::run(either("모두 선택", "Select all"), Icon::Group, 'A', Command::DesktopAction(Action::SelectAll)),
        paste(items, files).apart(),
        undo,
        Row::more(either("새로 만들기", "New"), Icon::Plus, 'W', new(items)),
        Row::run(words::change_wallpaper(), Icon::Picture, 'B', Command::Open(Screen::Walls, Part::Usual)).apart(),
        theme,
        Row::run(
            either("디스플레이 설정", "Display settings"),
            Icon::Monitor,
            'D',
            Command::Open(Screen::Settings, Part::Settings(crate::screens::settings::Page::Display)),
        ),
        Row::run(
            either("개인 설정", "Personalize"),
            Icon::Theme,
            'N',
            Command::Open(Screen::Settings, Part::Settings(crate::screens::settings::Page::Appearance)),
        ),
    ];
    open_folder(&mut rows, &menu.folder);
    rows
}

fn open_folder(rows: &mut Vec<Row>, path: &std::path::Path) {
    rows.push(
        Row::run(either("Trellis에서 열기", "Open in Trellis"), Icon::FolderLine, 'T', Command::OpenFolderOf(path.into()))
            .apart(),
    );
    rows.push(Row::run(
        either("여기서 터미널 열기", "Open terminal here"),
        Icon::Terminal,
        'I',
        Command::TerminalHere(path.into()),
    ));
}

fn selection(menu: &Menu, items: &[Entry], files: bool) -> Vec<Row> {
    let open = standard(items, "open", either("열기", "Open"), Icon::Sharing, 'O');
    if let [one] = menu.items.as_slice()
        && one.virtual_item
        && open.enabled()
        && let Some(path) = one.path.to_str()
        && let Some(action) = crate::engines::virtual_settings(path)
    {
        return vec![Row::run(either("열기", "Open"), Icon::Gear, 'O', Command::System(action))];
    }
    if menu.items.iter().any(|item| item.virtual_item) {
        return vec![open];
    }
    let mut rows = vec![
        standard(items, "cut", either("잘라내기", "Cut"), Icon::Scissors, 'X'),
        standard(items, "copy", either("복사", "Copy"), Icon::Copy, 'C'),
    ];
    if let [one] = menu.items.as_slice() {
        if one.folder {
            rows.push(paste(items, files));
        }
        let rename = Command::DesktopAction(Action::Rename(one.path.clone()));
        rows.push(Row::run(either("이름 바꾸기", "Rename"), Icon::Pencil, 'M', rename));
    }
    rows.push(standard(items, "delete", either("삭제", "Delete"), Icon::Trash, 'D'));
    for button in &mut rows {
        button.tool = true;
    }
    rows.push(open);
    if let [one] = menu.items.as_slice() {
        if one.folder {
            open_folder(&mut rows, &one.path);
        } else {
            rows.push(standard(items, "openas", either("연결 프로그램", "Open with"), Icon::App, 'H'));
            let extension = one.path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
            if matches!(extension.as_str(), "exe" | "msi" | "cmd" | "bat" | "lnk" | "ps1") {
                rows.push(standard(items, "runas", either("관리자 권한으로 실행", "Run as administrator"), Icon::Lock, 'A'));
            }
        }
    }
    rows
}

pub(super) fn rows(menu: &Menu, items: &[Entry], dark: bool, files: bool) -> Arc<[Row]> {
    let background = menu.items.is_empty();
    let mut rows = if background { self::background(menu, items, dark, files) } else { selection(menu, items, files) };
    let virtual_item = menu.items.iter().any(|i| i.virtual_item);
    let extra = items.iter().filter(|item| match item.standard() {
        Some("view" | "sort" | "refresh" | "undo" | "new" | "newfolder" | "newlink" | "display" | "personalize") => !background,
        Some("open" | "properties") => background,
        Some("openas") => !rows.iter().any(|row| row.key == 'H'),
        Some("runas") => background || !rows.iter().any(|row| row.key == 'A'),
        Some("cut" | "copy" | "delete") => background || virtual_item,
        Some("rename") => menu.items.len() != 1 || virtual_item,
        Some("paste") => !background && !rows.iter().any(|row| row.key == 'P'),
        _ => true,
    });
    let mut extra: Vec<Row> = extra.map(other).collect();
    let more = if virtual_item && extra.len() == 1 {
        let mut action = extra.remove(0);
        action.key = 'R';
        if items.iter().any(|item| item.verb == "empty") {
            action.icon = Some(Icon::Trash);
        }
        action
    } else {
        let name = if virtual_item { either("다른 작업", "More actions") } else { either("다른 앱", "Other apps") };
        Row::more(name, Icon::Columns, 'R', extra)
    };
    rows.push(if background { more } else { more.apart() });
    if !background {
        rows.push(if virtual_item {
            standard(items, "properties", either("속성", "Properties"), Icon::Info, 'S')
        } else {
            Row::new(either("속성", "Properties"), Icon::Info, 'S', Choice::Verb("properties"))
        });
    }
    rows.push(
        Row::run(
            either("Windows 메뉴 열기", "Show Windows menu"),
            Icon::Windows,
            'Z',
            Command::DesktopAction(Action::Windows(menu.at)),
        )
        .apart(),
    );
    rows.into()
}
