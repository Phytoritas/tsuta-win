//! Separate the switches the user is trying from the ones Windows has accepted.

use crate::panel::*;
use crate::parts::{self, body, fact, strong};
use crate::state::{Command, State, What};
use crate::words::{self, either};
use std::time::Duration;
use tsuta_takeover::settings::{NOTEPAD_EXTENSIONS, NOTEPAD_PAGE, notepad_defaults};
use tsuta_takeover::{PARTS, Part, Tool};
use tsuta_ui::canvas::{Align, Canvas};
use tsuta_ui::desk::{BELOW_BAR, BUTTON_HEIGHT, BUTTON_RADIUS, ROW_RADIUS};
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::icons::Icon;

const COUNT: usize = PARTS.len();
const ROW: f32 = 33.0;
const TOP: f32 = 77.0;
const BOTTOM: f32 = 95.0;
const GAP: f32 = 8.0;
const SHELL_NOTE: f32 = 46.0;

fn shell_note() -> &'static str {
    either(
        "가상 데스크톱과 일부 Store 앱을 쓸 수 없어요. Windows 설정은 탐색기로 전환해 열어요.",
        "Virtual desktops and some Store apps won’t work. To open Windows Settings, switch to Explorer.",
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Choice(usize),
    Defaults,
    NotepadDefaults,
    Restore,
    Apply,
    Close,
}

fn choice(part: Part) -> (Icon, &'static str) {
    match part {
        Part::Shell => (Icon::Desktop, either("탐색기 대신 바탕 화면과 작업 표시줄", "Replace the Explorer desktop and taskbar")),
        Part::WindowsSearch => (Icon::Search, either("모든 사용자의 Windows 검색 끄기", "Turn off Windows Search for all users")),
        Part::FileTables => (Icon::FolderLine, either("NTFS 파일 테이블로 검색", "Search NTFS file tables")),
        Part::Tool(Tool::Notepad) => (Icon::Edit, either("메모장", "Notepad")),
        Part::Tool(Tool::Registry) => (Icon::Group, either("레지스트리 편집기", "Registry Editor")),
        Part::Tool(Tool::Tasks) => (Icon::Monitor, either("작업 관리자", "Task Manager")),
        Part::Tool(Tool::Calculator) => (Icon::Calculator, either("계산기", "Calculator")),
        Part::Tool(Tool::Events) => (Icon::TextLines, either("이벤트 뷰어", "Event Viewer")),
        Part::Tool(Tool::Devices) => (Icon::Computer, either("장치 관리자", "Device Manager")),
        Part::Tool(Tool::Disks) => (Icon::Disk, either("디스크 관리", "Disk Management")),
        Part::Tool(Tool::Player) => (Icon::Play, either("미디어 플레이어", "Media Player")),
    }
}

#[derive(Default)]
pub struct Pane {
    before: Option<tsuta_takeover::State>,
    on: [bool; COUNT],
    pane: Rect,
    first: usize,
    rows: usize,
    wheel: f32,
    hot: Option<Spot>,
    down: Option<Spot>,
    focus: Option<Spot>,
    confirm: bool,
    defaults: String,
}

impl Pane {
    fn read(&mut self, state: &State) {
        self.before = state.takeover;
        self.on = PARTS.map(|part| self.before.is_some_and(|before| before.enabled(part)));
        self.defaults.clear();
        if self.before.is_some_and(|state| state.enabled(Part::Tool(Tool::Notepad))) {
            let status = std::iter::zip(NOTEPAD_EXTENSIONS, notepad_defaults())
                .map(|(ext, active)| {
                    format!(
                        "{ext} {}",
                        match active {
                            Some(true) => "✓",
                            Some(false) => "–",
                            None => "?",
                        }
                    )
                })
                .collect::<Vec<_>>();
            self.defaults = format!("{}\n{}", either("메모장이 기본 앱인 형식", "Notepad defaults"), status.join("   "));
        }
        self.confirm = false;
    }

    fn show_defaults(&self) -> bool {
        !self.defaults.is_empty() && !self.confirm && !self.dirty()
    }

    fn changes(&self) -> Vec<(Part, bool)> {
        PARTS.into_iter().zip(self.on).filter(|&(part, on)| self.before.is_some_and(|s| s.enabled(part) != on)).collect()
    }

    fn dirty(&self) -> bool {
        self.before.is_some_and(|before| {
            before.needs_repair() || PARTS.into_iter().zip(self.on).any(|(part, on)| before.enabled(part) != on)
        })
    }

    fn details(&self, state: &State) -> &str {
        if state.changing_windows {
            return either("설정을 바꾸고 있어요", "Applying changes…");
        }
        let Some(before) = self.before else {
            return either("Windows 설정을 확인할 수 없어요", "Windows settings are unavailable");
        };
        if self.confirm {
            let shell = self.on[0] && !before.enabled(Part::Shell);
            let search = self.on[1] && !before.enabled(Part::WindowsSearch);
            if !shell && !self.on[1] && before.enabled(Part::WindowsSearch) && before.shared_search() {
                return either(
                    "다른 계정에서 Windows 검색을 꺼 두었어요. 이 계정의 설정만 해제할까요?",
                    "Another account also turned off Windows Search. Clear just this account’s choice?",
                );
            }
            return match (shell, search) {
                (true, true) => either(
                    "탐색기 바탕 화면과 이 PC의 Windows 검색을 종료할까요?",
                    "Stop the Explorer desktop and Windows Search on this PC?",
                ),
                (true, false) => {
                    either("탐색기 바탕 화면을 닫고 Tsuta Win으로 바꿀까요?", "Close the Explorer desktop and start Tsuta Win?")
                }
                (false, true) => either(
                    "이 PC의 Windows 검색 서비스를 끄고 검색 화면을 제한할까요?",
                    "Stop the search service and restrict the Windows search interface on this PC?",
                ),
                (false, false) if self.on[2] && !before.enabled(Part::FileTables) => either(
                    "내 계정에서 NTFS 드라이브를 검색하도록 파일 목록을 읽는 작업을 등록할까요?",
                    "Register a task to read NTFS file lists for searches by this account?",
                ),
                (false, false) => either(
                    "선택한 설정을 적용하고 해제한 항목을 되돌릴까요?",
                    "Apply these choices and restore the items switched off?",
                ),
            };
        }
        if before.needs_repair() {
            return either(
                "마치지 못한 변경이 있어요. 적용을 눌러 다시 시도해요.",
                "A change is incomplete. Select Apply to retry.",
            );
        }
        if self.dirty() {
            either("적용할 때 관리자 승인이 필요할 수 있어요.", "Windows may ask for administrator approval.")
        } else if before.shared_search() {
            either("다른 계정에서도 Windows 검색을 꺼 두었어요.", "Another account has turned off Windows Search on this PC.")
        } else if self.show_defaults() {
            &self.defaults
        } else {
            either(
                "메모장을 켜고 적용하면 Windows 기본 앱에서 텍스트와 마크다운 파일을 연결할 수 있어요.",
                "Turn on Notepad and select Apply to choose it for text and Markdown files in Windows Default apps.",
            )
        }
    }

    fn name(&self, spot: Spot) -> &'static str {
        match spot {
            Spot::Choice(i) => choice(PARTS[i]).1,
            Spot::Defaults => either("기본 앱", "Default apps"),
            Spot::NotepadDefaults => either("메모장 기본 앱", "Notepad defaults"),
            Spot::Restore => either("모두 끄기", "Turn all off"),
            Spot::Apply if self.confirm => either("확인", "Confirm"),
            Spot::Apply => either("적용", "Apply"),
            Spot::Close => either("닫기", "Close"),
        }
    }

    fn area(&self, spot: Spot) -> Rect {
        let pane = self.pane;
        let bottom = pane.bottom() - BUTTON_HEIGHT - 15.0;
        let width = (pane.w - 42.0) / 3.0;
        match spot {
            Spot::Choice(i) => {
                let gap = if i >= 3 && self.first < 3 { GAP } else { 0.0 };
                let extra = if self.first == 0 && i > 0 { SHELL_NOTE } else { 0.0 };
                let height = if i == 0 { ROW + SHELL_NOTE } else { ROW };
                let y = pane.y + TOP + ROW * (i as f32 - self.first as f32) + gap + extra;
                Rect::new(pane.x + 10.0, y, pane.w - 20.0, height - 1.0)
            }
            Spot::Defaults => Rect::new(pane.x + 14.0, bottom, width, BUTTON_HEIGHT),
            Spot::NotepadDefaults => Rect::new(pane.right() - 14.0 - width, bottom - 43.0, width, BUTTON_HEIGHT),
            Spot::Restore => Rect::new(pane.x + 21.0 + width, bottom, width, BUTTON_HEIGHT),
            Spot::Apply => Rect::new(pane.right() - 14.0 - width, bottom, width, BUTTON_HEIGHT),
            Spot::Close => Rect::new(pane.right() - 40.0, pane.y + 10.0, 28.0, 28.0),
        }
    }

    fn spots(&self) -> impl Iterator<Item = Spot> {
        (self.first..self.first + self.rows)
            .map(Spot::Choice)
            .chain([Spot::Defaults, Spot::Restore, Spot::Apply, Spot::Close])
            .chain(self.show_defaults().then_some(Spot::NotepadDefaults))
    }

    fn enabled(&self, spot: Spot, state: &State) -> bool {
        match spot {
            Spot::Close | Spot::Defaults => true,
            Spot::NotepadDefaults => self.show_defaults() && !state.changing_windows,
            _ if state.changing_windows || self.before.is_none() => false,
            Spot::Restore => self.on.contains(&true),
            Spot::Apply => self.dirty(),
            Spot::Choice(_) => true,
        }
    }

    fn hit(&self, at: Point, state: &State) -> Option<Spot> {
        self.spots().find(|&spot| self.area(spot).contains(at) && self.enabled(spot, state))
    }

    fn act(&mut self, spot: Spot, cx: &mut Cx) {
        if !self.enabled(spot, cx.state) {
            return;
        }
        let confirmed = std::mem::take(&mut self.confirm);
        match spot {
            Spot::Choice(index) => self.on[index] = !self.on[index],
            Spot::Close => cx.orders.close(),
            Spot::Defaults => cx.send(Command::System(crate::session::Action::Page("defaultapps"))),
            Spot::NotepadDefaults => cx.send(Command::System(crate::session::Action::Page(NOTEPAD_PAGE))),
            Spot::Restore => self.on.fill(false),
            Spot::Apply if !confirmed => self.confirm = true,
            Spot::Apply => cx.send(Command::Takeover(self.changes())),
        }
        cx.orders.repaint();
    }

    fn step(&mut self, back: bool, cx: &mut Cx) {
        let choices =
            (0..COUNT).map(Spot::Choice).chain([Spot::Defaults, Spot::Restore, Spot::Apply, Spot::Close, Spot::NotepadDefaults]);
        let spots: Vec<_> = choices.filter(|&spot| self.enabled(spot, cx.state)).collect();
        let from = self.focus.and_then(|at| spots.iter().position(|&spot| spot == at));
        let next = if back { from.unwrap_or(0) + spots.len() - 1 } else { from.map_or(0, |i| i + 1) };
        self.focus = Some(spots[next % spots.len()]);
        if let Some(Spot::Choice(i)) = self.focus {
            self.first = self.first.clamp((i + 1).saturating_sub(self.rows), i);
        }
        cx.orders.repaint();
    }
}

impl Panel for Pane {
    fn place(&mut self, room: &Room, _: &State, _: &mut Canvas) -> Rect {
        let free = room.free();
        self.rows = (((free.h - 16.0 - TOP - BOTTOM - GAP - SHELL_NOTE) / ROW) as usize).clamp(1, COUNT);
        self.first = self.first.min(COUNT - self.rows);
        let height = TOP + ROW * self.rows as f32 + GAP + SHELL_NOTE + BOTTOM;
        let area = parts::around(Room { anchor: None, ..*room }.beside_bar(418.0_f32.min(free.w - 16.0), height, BELOW_BAR));
        self.pane = parts::inner(Rect { x: 0.0, y: 0.0, ..area });
        area
    }

    fn manners(&self) -> Manners {
        Manners { leaves: false, ..Manners::SCREEN }
    }

    fn holds(&self, at: Point) -> bool {
        self.pane.contains(at)
    }

    fn backdrop(&self, view: &View) -> Backdrop {
        parts::pane_backdrop(view)
    }

    fn opened(&mut self, cx: &mut Cx) {
        self.read(cx.state);
        self.first = 0;
        self.focus = None;
        parts::appear(cx.stage);
        cx.orders.repaint();
    }

    fn changed(&mut self, what: What, cx: &mut Cx) {
        if what == What::Screens {
            if cx.state.takeover != self.before {
                self.read(cx.state);
            }
            cx.orders.repaint();
        }
    }

    fn closing(&mut self, cx: &mut Cx) -> Duration {
        parts::vanish(cx.stage)
    }

    fn confirming(&self) -> bool {
        self.confirm
    }

    fn paint(&mut self, canvas: &mut Canvas, _: Rect, view: &View) {
        parts::floating(canvas, view);
        let (pane, desk, dark) = (self.pane, view.desk, view.state.dark);
        let title = Rect::new(pane.x + 20.0, pane.y + 11.0, pane.w - 66.0, 26.0);
        canvas.text(words::takeover(), title, parts::bold(18.0), desk.ink);
        let text = either(
            "선택한 도구는 Tsuta Win과 Trellis에서 대신 열려요.",
            "Use these tools when launching from Tsuta Win or Trellis.",
        );
        let story = Rect::new(title.x, title.bottom() + 4.0, pane.w - 40.0, TOP - 41.0);
        canvas.paragraph(text, story, fact(dark), desk.ink_soft);
        let width = if self.show_defaults() { self.area(Spot::NotepadDefaults).x - title.x - 5.0 } else { pane.w - 40.0 };
        let note = Rect::new(title.x, pane.bottom() - BOTTOM + 7.0, width, 38.0);
        canvas.paragraph(self.details(view.state), note, fact(dark), if self.confirm { desk.accent } else { desk.ink_soft });
        for spot in self.spots() {
            let area = self.area(spot);
            let enabled = self.enabled(spot, view.state);
            let ink = if enabled { desk.ink } else { desk.ink_faint };
            let hovered = self.hot == Some(spot) && enabled;
            let pressed = self.down == Some(spot) && enabled;
            match spot {
                Spot::Choice(index) => {
                    let on = self.on[index];
                    if index == 3 && self.first < 3 {
                        canvas.fill(Rect::new(area.x + 9.0, area.y - 5.0, area.w - 18.0, 1.0), desk.line);
                    }
                    if on {
                        canvas.round(area, ROW_RADIUS, desk.band);
                    }
                    parts::touch(canvas, area, ROW_RADIUS, hovered, pressed, view);
                    if index == 0 {
                        let note = Rect::new(area.x + 37.0, area.y + ROW - 2.0, area.w - 49.0, SHELL_NOTE);
                        canvas.paragraph(shell_note(), note, fact(dark), desk.ink_soft);
                    }
                    let area = Rect { h: ROW - 1.0, ..area };
                    let sign = Rect::new(area.x + 10.0, area.center().y - 8.5, 17.0, 17.0);
                    parts::sign(canvas, choice(PARTS[index]).0, sign, ink);
                    let line = Rect::new(area.x + 37.0, area.y, area.w - 87.0, area.h);
                    canvas.text(self.name(spot), line, if on { strong() } else { body(dark) }, ink);
                    let track = Rect::new(area.right() - 42.0, area.center().y - 9.0, 32.0, 18.0);
                    canvas.round(track, 9.0, if on { desk.chosen } else { desk.fill_strong });
                    canvas.outline(track, 9.0, 1.0, desk.line);
                    let x = if on { track.right() - 9.0 } else { track.x + 9.0 };
                    canvas.circle(Point { x, y: track.center().y }, 6.0, if on { desk.chosen_ink } else { desk.ink_soft });
                }
                Spot::Close => {
                    parts::touch(canvas, area, BUTTON_RADIUS, hovered, pressed, view);
                    parts::sign(canvas, Icon::Close, area.centered(13.0, 13.0), ink);
                }
                _ => {
                    let primary = spot == Spot::Apply && enabled;
                    let text = if primary { desk.chosen_ink } else { ink };
                    canvas.round(area, BUTTON_RADIUS, if primary { desk.chosen } else { desk.fill_strong });
                    parts::touch(canvas, area, BUTTON_RADIUS, hovered, pressed, view);
                    canvas.text(self.name(spot), area, strong().aligned(Align::Center), text);
                }
            }
            if self.focus == Some(spot) {
                canvas.outline(area.inset(-1.0, -1.0), BUTTON_RADIUS, 1.5, desk.accent);
            }
        }
        if self.rows < COUNT {
            let step = ROW * self.rows as f32 / COUNT as f32;
            let bar = Rect::new(pane.right() - 6.0, pane.y + TOP + step * self.first as f32, 2.5, step * self.rows as f32);
            canvas.round(bar, 1.25, desk.ink_faint);
        }
    }

    fn pointer(&mut self, pointer: Pointer, _: Mods, cx: &mut Cx) {
        self.hot = match pointer {
            Pointer::Move(at) | Pointer::Down(at, ..) | Pointer::Up(at, _) => self.hit(at, cx.state),
            Pointer::Leave => None,
            Pointer::Wheel(at, steps) => {
                self.wheel -= steps * 2.0;
                let count = self.wheel.round() as isize;
                self.wheel -= count as f32;
                self.first = self.first.saturating_add_signed(count).min(COUNT - self.rows);
                self.down = None;
                self.hit(at, cx.state)
            }
        };
        if self.hot.is_some() {
            cx.orders.cursor(Cursor::Hand);
        }
        match pointer {
            Pointer::Down(_, Button::Left, _) => {
                self.focus = None;
                self.down = self.hot;
            }
            Pointer::Up(_, Button::Left) => {
                if let Some(spot) = self.down.take().filter(|down| Some(*down) == self.hot) {
                    self.act(spot, cx);
                }
            }
            Pointer::Leave => self.down = None,
            _ => {}
        }
        cx.orders.repaint();
    }

    fn key(&mut self, key: Key, mods: Mods, cx: &mut Cx) -> bool {
        match key {
            Key::Tab => self.step(mods.shift, cx),
            Key::Down => self.step(false, cx),
            Key::Up => self.step(true, cx),
            Key::Enter | Key::Space => {
                if let Some(spot) = self.focus {
                    self.act(spot, cx);
                }
            }
            Key::Escape if self.confirm => {
                self.confirm = false;
                cx.orders.repaint();
            }
            Key::Escape => cx.orders.close(),
            _ => return false,
        }
        true
    }

    fn names(&self, _: &View) -> Vec<Named> {
        self.spots()
            .map(|spot| Named {
                area: self.area(spot),
                name: if spot == Spot::Choice(0) {
                    format!("{}. {}", self.name(spot), shell_note())
                } else if spot == Spot::NotepadDefaults {
                    self.defaults.clone()
                } else {
                    self.name(spot).into()
                },
                role: if let Spot::Choice(i) = spot { Role::Switch(self.on[i]) } else { Role::Button },
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::Screen;
    use crate::shown::Shown;
    use crate::state::Part as Page;
    use tsuta_ui::graphics::Device;
    use tsuta_ui::layers::Stage;

    #[test]
    fn defaults_are_distinct_from_apply_and_never_overwrite_a_confirmation() {
        let _language = words::speak(trellis_words::Language::English);
        let state = crate::demo::state_of(Some(Screen::Takeover), Page::Usual, false);
        let mut pane = Pane {
            before: state.takeover,
            pane: Rect::new(0., 0., 418., 590.),
            ..Default::default()
        };
        assert!(pane.details(&state).contains("Turn on Notepad"));
        assert!(!pane.show_defaults());
        pane.defaults = format!("Notepad defaults\n{}", NOTEPAD_EXTENSIONS.join(" "));
        let open = pane.area(Spot::NotepadDefaults);
        assert!(open.bottom() < pane.area(Spot::Apply).y);
        assert_eq!(pane.hit(open.center(), &state), Some(Spot::NotepadDefaults));
        for ext in NOTEPAD_EXTENSIONS {
            assert!(pane.details(&state).contains(ext));
        }
        pane.on[3] = true;
        assert!(!pane.show_defaults());
        pane.confirm = true;
        assert!(!pane.details(&state).contains(".txt"));
        assert_eq!(pane.hit(open.center(), &state), None);
    }

    #[test]
    fn a_single_confirmation_sends_only_requested_changes() {
        let _language = words::speak(trellis_words::Language::Korean);
        let mut canvas = crate::assets::canvas(Device::quick().unwrap()).unwrap();
        let state = crate::demo::state_of(Some(Screen::Takeover), Page::Usual, false);
        for height in [420.0, 720.0] {
            let screen = Rect::new(0.0, 0.0, 1280.0, height);
            let room = Room { screen, work: screen, bar: Rect { h: tsuta_ui::desk::BAR_HEIGHT, ..screen }, ..Room::default() };
            let stage = Stage::without_window(&canvas.device, 1.0);
            let mut shown = Shown::new(Some(Screen::Takeover), Screen::Takeover.panel(), stage, room, 1.0, Page::Usual);
            shown.place(&state, &mut canvas);
            shown.layers(&state, &mut canvas);
            shown.ask(&state, &mut canvas, |pane, cx| {
                pane.opened(cx);
                let names = pane.names(cx);
                assert!(names[0].name.contains(shell_note()));
                assert!(names[0].area.bottom() <= names[1].area.y);
                let press = |pane: &mut dyn Panel, key, cx: &mut Cx| assert!(pane.key(key, Mods::default(), cx));
                press(pane, Key::Tab, cx);
                press(pane, Key::Space, cx);
                press(pane, Key::Down, cx);
                press(pane, Key::Space, cx);
                for _ in 0..COUNT + 1 {
                    press(pane, Key::Tab, cx);
                }
                press(pane, Key::Enter, cx);
                assert!(pane.confirming());
                assert!(cx.orders.commands.is_empty());
                press(pane, Key::Escape, cx);
                assert!(!pane.confirming());
                assert!(cx.orders.commands.is_empty());
                press(pane, Key::Enter, cx);
                press(pane, Key::Enter, cx);
                let [Command::Takeover(wishes)] = cx.orders.commands.as_slice() else { panic!("expected one batch") };
                assert_eq!(wishes.as_slice(), &[(Part::Shell, true), (Part::WindowsSearch, true)]);
                let names = pane.names(cx);
                assert!(names.iter().any(|n| n.name == choice(Part::Tool(Tool::Player)).1));
                assert!(names.iter().all(|n| parts::inner(cx.area).contains(n.area.center())));
            });
        }
    }
}
