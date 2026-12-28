//! Installed desktop apps. The list, the selection and the question asked
//! before an app's own setup opens live here. Only a worker reads or opens anything.
use super::*;
use std::{cmp::Reverse, io};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum Order {
    #[default]
    Name,
    Publisher,
    Size,
    Recent,
}

impl Order {
    const ALL: [Self; 4] = [Self::Name, Self::Publisher, Self::Size, Self::Recent];

    fn label(self) -> &'static str {
        match self {
            Self::Name => either("이름순", "By name"),
            Self::Publisher => either("게시자순", "By publisher"),
            Self::Size => either("크기순", "By size"),
            Self::Recent => either("최근 설치순", "Newest first"),
        }
    }

    // Entries without the value in question come last.
    fn sort(self, apps: &mut [&pc::Software]) {
        match self {
            Self::Name => apps.sort_by_cached_key(|app| app.name.to_lowercase()),
            Self::Publisher => {
                apps.sort_by_cached_key(|app| (app.publisher.is_empty(), app.publisher.to_lowercase(), app.name.to_lowercase()))
            }
            Self::Size => apps.sort_by_cached_key(|app| (Reverse(kib(app)), app.name.to_lowercase())),
            Self::Recent => apps.sort_by_cached_key(|app| (Reverse(app.installed.clone()), app.name.to_lowercase())),
        }
    }

    /// The value the list is sorted by leads the line below the name.
    fn line(self, app: &pc::Software) -> String {
        let lead = match self {
            Self::Size => kib(app).map(size),
            Self::Recent => Some(app.installed.clone()),
            _ => None,
        };
        lead.into_iter().chain([app.detail.clone()]).filter(|text| !text.is_empty()).collect::<Vec<_>>().join(" · ")
    }
}

/// Windows writes 0 when an installer gave no estimate.
fn kib(app: &pc::Software) -> Option<u64> {
    app.size_kib.filter(|&kib| kib > 0)
}

pub(super) fn size(kib: u64) -> String {
    match kib {
        0..1_024 => format!("{kib} KB"),
        1_024..1_048_576 => format!("{:.1} MB", kib as f64 / 1_024.),
        _ => format!("{:.1} GB", kib as f64 / 1_048_576.),
    }
}

pub(super) fn facts(app: &pc::Software) -> [(&'static str, String); 4] {
    let known = |text: &str| if text.is_empty() { either("정보 없음", "Not provided").to_owned() } else { text.to_owned() };
    [
        (either("게시자", "Publisher"), known(&app.publisher)),
        (either("버전", "Version"), known(&app.version)),
        (either("크기", "Size"), known(&kib(app).map(size).unwrap_or_default())),
        (either("설치 날짜", "Installed on"), known(&app.installed)),
    ]
}

fn matches(app: &pc::Software, query: &str) -> bool {
    query.is_empty()
        || [&app.name, &app.detail, &app.publisher, &app.version].into_iter().any(|text| text.to_lowercase().contains(query))
}

/// What Windows offers for an installed app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Task {
    Change,
    Repair,
    Remove,
    /// One setup where the user chooses between both.
    RemoveOrChange,
}

impl Task {
    fn all(app: &pc::Software) -> impl Iterator<Item = Self> {
        let remove = if app.combined { Self::RemoveOrChange } else { Self::Remove };
        [(app.can_change, Self::Change), (app.can_repair, Self::Repair), (app.can_remove, remove)]
            .into_iter()
            .filter_map(|(can, task)| can.then_some(task))
    }

    fn info(self) -> (Icon, &'static str) {
        match self {
            Self::Change => (Icon::Pencil, either("변경", "Change")),
            Self::Repair => (Icon::Refresh, either("복구", "Repair")),
            Self::Remove => (Icon::Trash, either("제거", "Uninstall")),
            Self::RemoveOrChange => (Icon::Trash, either("제거/변경", "Uninstall/Change")),
        }
    }

    fn removes(self) -> bool {
        matches!(self, Self::Remove | Self::RemoveOrChange)
    }

    fn title(self) -> &'static str {
        match self {
            Self::Change => either("이 앱의 설치를 변경할까요?", "Change this app's installation?"),
            Self::Repair => either("이 앱을 복구할까요?", "Repair this app?"),
            Self::Remove => either("이 앱을 제거할까요?", "Uninstall this app?"),
            Self::RemoveOrChange => either("이 앱을 제거하거나 변경할까요?", "Uninstall or change this app?"),
        }
    }

    fn start(self, app: &pc::Software) -> io::Result<()> {
        match self {
            Self::Change => pc::manage_software(app, true),
            Self::Repair => pc::repair_software(app),
            Self::Remove | Self::RemoveOrChange => pc::manage_software(app, false),
        }
    }
}

/// For offscreen pictures and tests. Their buttons lead to the question, and
/// nothing can be opened from there.
pub(super) fn samples() -> Vec<pc::Software> {
    let mut paint = pc::Software::sample("Paint", "Microsoft", "11.2");
    paint.size_kib = Some(24 << 10);
    paint.installed = "2026-10-02".into();
    paint.can_remove = true;
    let mut own = pc::Software::sample("Tsuta Win", "Phytoritas", env!("CARGO_PKG_VERSION"));
    own.size_kib = Some(38 << 10);
    own.installed = "2026-12-27".into();
    own.can_remove = true;
    own.can_change = true;
    own.can_repair = true;
    vec![paint, pc::Software::sample("Studio Fonts", "", ""), own]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Problem {
    Gone,
    Busy,
    Unavailable,
    Denied,
    Cancelled,
    Failed,
}

impl Problem {
    fn of(error: &io::Error) -> Self {
        // ERROR_CANCELLED, plain or as an HRESULT, after the user declined elevation.
        const CANCELLED: [i32; 2] = [1223, 0x8007_04C7_u32 as i32];
        match error.kind() {
            _ if error.raw_os_error().is_some_and(|code| CANCELLED.contains(&code)) => Self::Cancelled,
            io::ErrorKind::NotFound => Self::Gone,
            io::ErrorKind::WouldBlock | io::ErrorKind::ResourceBusy => Self::Busy,
            io::ErrorKind::Unsupported => Self::Unavailable,
            io::ErrorKind::PermissionDenied => Self::Denied,
            _ => Self::Failed,
        }
    }

    fn text(self) -> &'static str {
        match self {
            Self::Gone => {
                either("앱 등록 정보가 바뀌어 목록을 다시 읽었어요.", "This app's entry changed. The list was read again.")
            }
            Self::Unavailable => either("이 앱은 Windows에서 관리해 주세요.", "Please manage this app in Windows."),
            Self::Busy => either("다른 앱의 설치 프로그램을 여는 중이에요.", "Another app's setup is still opening."),
            Self::Denied => either("Windows가 권한을 허용하지 않았어요.", "Windows did not give permission."),
            Self::Cancelled => either("취소했어요. 앱은 그대로 있어요.", "Cancelled. The app was not changed."),
            Self::Failed => either("앱의 설치 프로그램을 열지 못했어요.", "Could not open the app's setup."),
        }
    }
}

struct Question {
    app: pc::Software,
    task: Task,
    scroll: f32,
}

struct Read {
    request: u64,
    apps: Vec<pc::Software>,
}

struct Managed {
    request: u64,
    result: io::Result<()>,
}

/// Independent of device snapshots. Opening Win+I never enumerates applications.
#[derive(Default)]
pub(super) struct Programs {
    list: Option<Vec<pc::Software>>,
    order: Order,
    chosen: Option<pc::Software>,
    question: Option<Question>,
    /// The question was answered and the worker is opening the setup.
    managing: bool,
    problem: Option<Problem>,
    reading: bool,
    request: u64,
}

impl Programs {
    pub(super) fn list(&self) -> &[pc::Software] {
        self.list.as_deref().unwrap_or_default()
    }

    pub(super) fn chosen(&self) -> Option<&pc::Software> {
        self.chosen.as_ref()
    }

    pub(super) fn reading(&self) -> bool {
        self.reading
    }

    pub(super) fn modal(&self) -> bool {
        self.question.is_some()
    }

    /// Once the setup is on its way, Escape only closes the panel.
    pub(super) fn can_dismiss(&self) -> bool {
        self.question.is_some() && !self.managing
    }

    #[cfg(test)]
    pub(super) fn unfold(&mut self, app: pc::Software) {
        self.chosen = Some(app);
    }

    pub(super) fn known_size(&self) -> Option<String> {
        let sum = self.list().iter().filter_map(kib).fold(0u64, u64::saturating_add);
        (sum > 0).then(|| size(sum))
    }

    /// Answers to earlier requests no longer count.
    fn next(&mut self) -> u64 {
        self.request = self.request.wrapping_add(1);
        self.reading = false;
        self.request
    }

    /// The panel opens, or gets another page while it is open. A setup on its
    /// way keeps the panel, and a list being read already is not read twice.
    pub(super) fn open(&mut self) {
        if !self.managing {
            *self = Self { order: self.order, request: self.request, reading: self.reading, ..Self::default() };
        }
    }

    /// Only the order of the list stays.
    pub(super) fn close(&mut self) {
        let request = self.next();
        *self = Self { order: self.order, request, ..Self::default() };
    }

    /// Another page or a new search.
    pub(super) fn leave(&mut self) {
        self.chosen = None;
        self.problem = None;
    }

    /// An app that a search hides is not the chosen one any more.
    pub(super) fn narrow(&mut self, query: &str) {
        if self.chosen.as_ref().is_some_and(|app| !matches(app, query)) {
            self.leave();
        }
    }

    /// An app that was updated or removed meanwhile is not the chosen one any more.
    pub(super) fn accept(&mut self, apps: Vec<pc::Software>) {
        self.reading = false;
        self.chosen = self.chosen.take().filter(|app| apps.contains(app));
        self.list = Some(apps);
    }

    pub(super) fn title(&self) -> Option<&'static str> {
        self.question.as_ref().map(|question| question.task.title())
    }

    pub(super) fn question(&self) -> Option<Vec<Row>> {
        let Question { app, task, .. } = self.question.as_ref()?;
        let mut rows = vec![Row::new(Icon::App, &app.name, Act::None).note(&app.detail)];
        if self.managing {
            rows.push(Row::caption(either("앱의 설치 프로그램을 여는 중이에요", "Opening the app's setup…")));
            return Some(rows);
        }
        rows.push(Row::caption(either("앱의 설치 프로그램이 열려요.", "The app's own setup will open.")));
        if task.removes() {
            rows.push(Row::caption(either(
                "다시 묻지 않고 제거할 수도 있어요.",
                "It may not ask again before removing the app.",
            )));
        }
        let (icon, name) = task.info();
        rows.push(Row::new(Icon::Close, either("취소", "Cancel"), Act::Answer(false)).face(Face::Button(false)));
        rows.push(Row::new(icon, name, Act::Answer(true)).note(&app.name).face(Face::Button(task.removes())));
        Some(rows)
    }

    /// What unfolds below the chosen app.
    fn unfolded(&self, app: &pc::Software) -> Vec<Row> {
        let mut rows: Vec<_> = facts(app)
            .into_iter()
            .map(|(name, value)| Row::new(Icon::Info, name, Act::None).note(value).face(Face::Fact))
            .collect();
        if let Some(problem) = self.problem {
            rows.push(Row::caption(problem.text()));
        }
        let before = rows.len();
        for task in Task::all(app) {
            let (icon, name) = task.info();
            rows.push(Row::new(icon, name, Act::Ask(task)).note(&app.name).face(Face::Button(task.removes())));
        }
        if rows.len() == before {
            let settings = Command::System(crate::session::Action::NativePage("appsfeatures"));
            rows.push(Row::send(Icon::Windows, either("Windows 설정에서 관리", "Manage in Windows Settings"), settings).note(
                either("이 앱은 여기에서 바로 변경하거나 제거할 수 없어요", "This app can't be changed or removed from here"),
            ));
        }
        rows
    }

    pub(super) fn append(&self, rows: &mut Vec<Row>, query: &str, real: bool) {
        if self.chosen.is_none()
            && let Some(problem) = self.problem
        {
            rows.push(Row::caption(problem.text()));
        }
        let Some(list) = &self.list else {
            if self.reading {
                rows.push(Row::caption(either("앱 목록을 읽고 있어요", "Reading installed apps…")));
            } else if !real {
                rows.push(Row::caption(either("체험 중에는 앱 목록을 읽지 않아요", "Installed apps are not read in a trial")));
            }
            return;
        };
        let mut found: Vec<_> = list.iter().filter(|app| matches(app, query)).collect();
        self.order.sort(&mut found);
        if found.len() > 1 {
            for order in Order::ALL {
                rows.push(Row::new(Icon::Columns, order.label(), Act::Sort(order)).face(Face::Chip(order == self.order)));
            }
        }
        rows.push(Row::caption(match found.len() {
            0 => either("표시할 앱이 없어요", "No matching apps").to_owned(),
            count if words::is_korean() => format!("데스크톱 앱 {count}개"),
            count => format!("Desktop apps · {count}"),
        }));
        for app in found {
            let chosen = self.chosen.as_ref() == Some(app);
            rows.push(
                Row::new(Icon::App, &app.name, Act::App(Box::new(app.clone())))
                    .note(self.order.line(app))
                    .face(Face::Entry(chosen)),
            );
            if chosen {
                rows.extend(self.unfolded(app));
            }
        }
    }
}

impl Pane {
    pub(super) fn load_software(&mut self, again: bool, cx: &mut Cx) {
        if self.page != Page::Software || self.software.reading || (self.software.list.is_some() && !again) {
            return;
        }
        self.software.problem = None;
        if cx.window.0 == 0 {
            self.software.accept(samples());
        } else if cx.state.session.real {
            let request = self.software.next();
            self.software.reading = true;
            cx.orders.work(move || Read { request, apps: pc::software() });
        }
    }

    pub(super) fn sort(&mut self, order: Order, cx: &mut Cx) {
        self.software.order = order;
        self.rebuild(cx);
    }

    /// Unfolds an app, or folds it when it is open already.
    pub(super) fn choose(&mut self, app: pc::Software, cx: &mut Cx) {
        let open = self.software.chosen.as_ref() != Some(&app);
        self.software.chosen = open.then(|| app.clone());
        self.software.problem = None;
        self.hovered = None;
        self.rebuild(cx);
        self.show_app(&app);
    }

    fn show_app(&mut self, app: &pc::Software) {
        // Keep both the name and what unfolds below it in view.
        let Some(i) = self.rows.iter().position(|row| row.app() == Some(app)) else { return };
        if self.software.chosen.as_ref() == Some(app) {
            self.select(Spot::Row(i + self.software.unfolded(app).len()));
        }
        self.select(Spot::Row(i));
    }

    pub(super) fn fold(&mut self, cx: &mut Cx) {
        if let Some(app) = self.software.chosen.clone() {
            self.choose(app, cx);
        }
    }

    pub(super) fn ask(&mut self, task: Task, cx: &mut Cx) {
        if self.software.reading || self.software.modal() {
            return;
        }
        let Some(app) = self.software.chosen.clone() else { return };
        if !Task::all(&app).any(|known| known == task) {
            return;
        }
        self.software.problem = None;
        self.software.question = Some(Question { app, task, scroll: self.scroll });
        self.scroll = 0.;
        self.hovered = None;
        self.rebuild(cx);
        // Cancel comes first.
        self.focus = self.first().unwrap_or(Spot::Close);
    }

    pub(super) fn answer(&mut self, go: bool, cx: &mut Cx) {
        if self.software.managing {
            return;
        }
        let Some(Question { app, task, .. }) = &self.software.question else { return };
        if go && cx.window.0 != 0 && cx.state.session.real {
            let (app, task) = (app.clone(), *task);
            let request = self.software.next();
            self.software.managing = true;
            cx.orders.work(move || Managed { request, result: task.start(&app) });
            self.rebuild(cx);
            self.focus = Spot::Close;
            return;
        }
        if go {
            cx.send(Command::Say(either("체험 중에는 앱을 바꿀 수 없어요", "Apps stay unchanged in a trial").into()));
        }
        self.dismiss(None, cx);
    }

    /// Back to the list at the same place.
    fn dismiss(&mut self, problem: Option<Problem>, cx: &mut Cx) {
        self.software.managing = false;
        let Some(Question { app, task, scroll }) = self.software.question.take() else { return };
        self.software.problem = problem;
        self.hovered = None;
        self.rebuild(cx);
        self.scroll = scroll.clamp(0., self.limit());
        match self.rows.iter().position(|row| matches!(row.act, Act::Ask(known) if known == task)) {
            Some(i) => self.select(Spot::Row(i)),
            None => self.show_app(&app),
        }
    }

    /// Gives back what belongs to another part of the panel.
    pub(super) fn software_done(&mut self, result: Box<dyn Any + Send>, cx: &mut Cx) -> Result<(), Box<dyn Any + Send>> {
        let result = match result.downcast::<Read>() {
            Ok(read) => {
                if read.request == self.software.request {
                    let chosen = self.software.chosen.is_some();
                    self.software.accept(read.apps);
                    if self.page == Page::Software {
                        if chosen && self.software.chosen.is_none() {
                            self.scroll = 0.;
                        }
                        self.rebuild(cx);
                    }
                }
                return Ok(());
            }
            Err(other) => other,
        };
        let managed = result.downcast::<Managed>()?;
        if managed.request != self.software.request {
            return Ok(());
        }
        match managed.result {
            // The setup stands in front now. This panel would cover it, and
            // reads the list again when it is opened the next time.
            Ok(()) => {
                self.software.managing = false;
                if let Some(Question { app, .. }) = self.software.question.take() {
                    let name = app.name;
                    cx.send(Command::Say(if words::is_korean() {
                        format!("{name} 설치 프로그램을 열었어요")
                    } else {
                        format!("Opened setup for {name}")
                    }));
                }
                cx.orders.close();
            }
            Err(error) => {
                self.load_software(true, cx);
                self.dismiss(Some(Problem::of(&error)), cx);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(programs: &Programs, query: &str) -> Vec<String> {
        let mut rows = Vec::new();
        programs.append(&mut rows, query, true);
        rows.iter().filter_map(Row::app).map(|app| app.name.clone()).collect()
    }

    #[test]
    fn every_order_keeps_entries_without_a_value_last() {
        let mut programs = Programs::default();
        programs.accept(samples());
        for (order, sorted) in [
            (Order::Name, ["Paint", "Studio Fonts", "Tsuta Win"]),
            (Order::Publisher, ["Paint", "Tsuta Win", "Studio Fonts"]),
            (Order::Size, ["Tsuta Win", "Paint", "Studio Fonts"]),
            (Order::Recent, ["Tsuta Win", "Paint", "Studio Fonts"]),
        ] {
            programs.order = order;
            assert_eq!(names(&programs, ""), sorted, "{order:?}");
        }
        assert_eq!(names(&programs, "phytoritas"), ["Tsuta Win"]);
        assert!(names(&programs, "nothing like this").is_empty());
    }

    #[test]
    fn sizes_have_units_and_missing_values_are_said() {
        let _turn = words::speak(trellis_words::Language::English);
        assert_eq!([size(640), size(1_024), size(1_048_575), size(1_572_864)], ["640 KB", "1.0 MB", "1024.0 MB", "1.5 GB"]);
        let mut app = pc::Software::sample("Atlas", "", "");
        app.size_kib = Some(0);
        assert!(facts(&app).iter().all(|(_, value)| value == "Not provided"));
    }

    #[test]
    fn a_selection_ends_when_its_registration_changes() {
        let mut programs = Programs::default();
        programs.accept(samples());
        programs.chosen = programs.list().first().cloned();
        programs.accept(samples());
        assert!(programs.chosen().is_some());
        let mut updated = samples();
        updated[0].version = "11.3".into();
        programs.accept(updated);
        assert!(programs.chosen().is_none());
    }

    #[test]
    fn closing_forgets_the_visit_and_outdates_its_requests() {
        let mut programs = Programs { order: Order::Size, ..Programs::default() };
        programs.accept(samples());
        programs.chosen = programs.list().first().cloned();
        programs.reading = true;
        let request = programs.request;
        programs.close();
        assert!(programs.list.is_none() && programs.chosen().is_none() && !programs.reading() && !programs.modal());
        assert_ne!(programs.request, request);
        assert_eq!(programs.order, Order::Size);
    }

    #[test]
    fn opening_again_keeps_a_running_setup_and_a_running_read_but_not_an_open_question() {
        let ask = || Some(Question { app: samples().remove(0), task: Task::Remove, scroll: 0. });
        let mut programs = Programs { question: ask(), reading: true, request: 7, ..Programs::default() };
        programs.open();
        assert!(!programs.modal() && programs.reading() && programs.request == 7);
        programs = Programs { question: ask(), managing: true, request: 8, ..Programs::default() };
        programs.open();
        assert!(programs.modal() && !programs.can_dismiss() && programs.request == 8);
        programs.close();
        assert!(!programs.modal() && programs.request == 9);
    }

    #[test]
    fn failures_are_told_apart() {
        assert_eq!(Task::all(&samples()[0]).collect::<Vec<_>>(), [Task::Remove]);
        assert_eq!(Task::all(&samples()[2]).collect::<Vec<_>>(), [Task::Change, Task::Repair, Task::Remove]);
        let mut joint = pc::Software::sample("Atlas", "", "");
        assert_eq!(Task::all(&joint).count(), 0);
        (joint.can_remove, joint.combined) = (true, true);
        assert_eq!(Task::all(&joint).collect::<Vec<_>>(), [Task::RemoveOrChange]);
        for (error, problem) in [
            (io::ErrorKind::NotFound.into(), Problem::Gone),
            (io::ErrorKind::WouldBlock.into(), Problem::Busy),
            (io::ErrorKind::Unsupported.into(), Problem::Unavailable),
            (io::ErrorKind::PermissionDenied.into(), Problem::Denied),
            (io::Error::from_raw_os_error(1223), Problem::Cancelled),
            (io::Error::other("setup"), Problem::Failed),
        ] {
            assert_eq!(Problem::of(&error), problem);
        }
    }
}
