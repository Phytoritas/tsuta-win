//! Individual user settings with documented scalar payloads. Not all SPI
//! actions take the value in the same parameter, even for boolean choices.
//! https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-systemparametersinfow
use super::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Preference {
    Pointer,
    Lines,
    HideTyping,
    Locate,
    SnapToButton,
    ClickLock,
    Delay,
    Rate,
    KeyCues,
    Caret,
    Animations,
    FullWindows,
    Notification,
    Horizontal,
    Trails,
    KeyboardUi,
    SmoothText,
    Beep,
    PointerShadow,
    MenuDelay,
    MenuAnimation,
    TooltipAnimation,
    SmoothLists,
    DropShadow,
    ShowSounds,
}

use Preference::*;

#[derive(Clone, Copy)]
enum Value {
    Ui,
    Parameter,
}

impl Preference {
    fn actions(self) -> (SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_ACTION, Value) {
        use Value::*;
        match self {
            Pointer => (SPI_GETMOUSESPEED, SPI_SETMOUSESPEED, Parameter),
            Lines => (SPI_GETWHEELSCROLLLINES, SPI_SETWHEELSCROLLLINES, Ui),
            HideTyping => (SPI_GETMOUSEVANISH, SPI_SETMOUSEVANISH, Parameter),
            Locate => (SPI_GETMOUSESONAR, SPI_SETMOUSESONAR, Parameter),
            SnapToButton => (SPI_GETSNAPTODEFBUTTON, SPI_SETSNAPTODEFBUTTON, Ui),
            ClickLock => (SPI_GETMOUSECLICKLOCK, SPI_SETMOUSECLICKLOCK, Parameter),
            Delay => (SPI_GETKEYBOARDDELAY, SPI_SETKEYBOARDDELAY, Ui),
            Rate => (SPI_GETKEYBOARDSPEED, SPI_SETKEYBOARDSPEED, Ui),
            KeyCues => (SPI_GETKEYBOARDCUES, SPI_SETKEYBOARDCUES, Parameter),
            Caret => (SPI_GETCARETWIDTH, SPI_SETCARETWIDTH, Parameter),
            Animations => (SPI_GETCLIENTAREAANIMATION, SPI_SETCLIENTAREAANIMATION, Parameter),
            FullWindows => (SPI_GETDRAGFULLWINDOWS, SPI_SETDRAGFULLWINDOWS, Ui),
            Notification => (SPI_GETMESSAGEDURATION, SPI_SETMESSAGEDURATION, Parameter),
            Horizontal => (SPI_GETWHEELSCROLLCHARS, SPI_SETWHEELSCROLLCHARS, Ui),
            Trails => (SPI_GETMOUSETRAILS, SPI_SETMOUSETRAILS, Ui),
            KeyboardUi => (SPI_GETKEYBOARDPREF, SPI_SETKEYBOARDPREF, Ui),
            SmoothText => (SPI_GETFONTSMOOTHING, SPI_SETFONTSMOOTHING, Ui),
            Beep => (SPI_GETBEEP, SPI_SETBEEP, Ui),
            PointerShadow => (SPI_GETCURSORSHADOW, SPI_SETCURSORSHADOW, Parameter),
            MenuDelay => (SPI_GETMENUSHOWDELAY, SPI_SETMENUSHOWDELAY, Ui),
            MenuAnimation => (SPI_GETMENUANIMATION, SPI_SETMENUANIMATION, Parameter),
            TooltipAnimation => (SPI_GETTOOLTIPANIMATION, SPI_SETTOOLTIPANIMATION, Parameter),
            SmoothLists => (SPI_GETLISTBOXSMOOTHSCROLLING, SPI_SETLISTBOXSMOOTHSCROLLING, Parameter),
            DropShadow => (SPI_GETDROPSHADOW, SPI_SETDROPSHADOW, Parameter),
            ShowSounds => (SPI_GETSHOWSOUNDS, SPI_SETSHOWSOUNDS, Ui),
        }
    }

    pub(super) fn details(self) -> (Page, &'static str, &'static str) {
        use Page::*;
        match self {
            Pointer => (Mouse, "마우스 포인터 속도", "Pointer speed"),
            Lines => (Mouse, "휠을 한 번 돌릴 때 스크롤할 줄 수", "Lines per wheel notch"),
            HideTyping => (Mouse, "입력할 때 포인터 숨기기", "Hide the pointer while typing"),
            Locate => (Mouse, "Ctrl 키로 포인터 위치 표시", "Show pointer location with Ctrl"),
            SnapToButton => (Mouse, "포인터를 기본 단추로 자동 이동", "Move pointer to the default button"),
            ClickLock => (Mouse, "클릭 잠금", "ClickLock"),
            Delay => (Keyboard, "키 반복 대기 시간", "Key repeat delay"),
            Rate => (Keyboard, "키 반복 속도", "Key repeat rate"),
            KeyCues => (Keyboard, "메뉴 바로 가기 키에 밑줄 표시", "Underline access keys"),
            Caret => (Access, "텍스트 커서 두께", "Text cursor thickness"),
            Animations => (Access, "창 안의 애니메이션 효과", "Animation effects in windows"),
            FullWindows => (Access, "창을 끌 때 내용 표시", "Show window contents while dragging"),
            Notification => (Access, "알림 표시 시간", "Notification duration"),
            Horizontal => (Mouse, "가로 휠을 한 번 돌릴 때 이동할 글자 수", "Characters per horizontal wheel notch"),
            Trails => (Mouse, "포인터 자국 길이", "Pointer trail length"),
            KeyboardUi => (Keyboard, "키보드 탐색용 컨트롤 표시", "Show keyboard navigation controls"),
            SmoothText => (Access, "화면 글꼴 가장자리 다듬기", "Smooth screen fonts"),
            Beep => (Access, "시스템 경고음", "System warning beep"),
            PointerShadow => (Mouse, "마우스 포인터 그림자", "Pointer shadow"),
            MenuDelay => (Access, "하위 메뉴 열기 지연 시간", "Submenu delay"),
            MenuAnimation => (Access, "메뉴 애니메이션", "Menu animations"),
            TooltipAnimation => (Access, "도구 설명 애니메이션", "Tooltip animations"),
            SmoothLists => (Access, "목록 부드럽게 스크롤", "Smooth scrolling in list boxes"),
            DropShadow => (Access, "창 아래 그림자 표시", "Show shadows under windows"),
            ShowSounds => (Access, "지원 앱에 소리 설명 요청", "Request captions for sounds in supported apps"),
        }
    }

    fn choices(self) -> Vec<u32> {
        match self {
            Pointer => (1..=20).collect(),
            Lines => (0..=100).chain([u32::MAX]).collect(),
            Delay => (0..=3).collect(),
            Rate => (0..=31).collect(),
            Caret => (1..=20).collect(),
            Notification => vec![5, 7, 15, 30, 60, 300],
            Horizontal => (0..=100).collect(),
            Trails => [0].into_iter().chain(2..=7).collect(),
            MenuDelay => (0..=1000).step_by(100).collect(),
            _ => vec![],
        }
    }
    fn label(self, n: u32) -> String {
        match self {
            Delay => format!("≈ {} ms", 250 * (u64::from(n) + 1)),
            Pointer => format!("{n} / 20"),
            Rate => format!("{n} / 31"),
            Lines if n == u32::MAX => either("한 화면씩", "One screen at a time").to_string(),
            Lines | Horizontal if n == 0 => either("스크롤 안 함", "Do not scroll").to_string(),
            Trails if n < 2 => either("꺼짐", "Off").to_string(),
            Caret => format!("{n} px"),
            Notification => format!("{n} s"),
            MenuDelay => format!("{n} ms"),
            _ => n.to_string(),
        }
    }

    fn read(self) -> Option<u32> {
        let mut value = 0u32;
        // The allowlist only includes actions that read a BOOL, DWORD or int.
        unsafe { SystemParametersInfoW(self.actions().0, 0, Some((&raw mut value).cast()), Default::default()) }.ok()?;
        Some(if self == Trails && value == 1 { 0 } else { value })
    }

    fn valid(self, to: u32) -> bool {
        let choices = self.choices();
        if choices.is_empty() { to <= 1 } else { choices.contains(&to) }
    }

    pub(super) fn change(self, from: u32, to: u32) -> bool {
        if !self.valid(to) || self.read() != Some(from) {
            return false;
        }
        let (_, action, location) = self.actions();
        let (ui, pv) = match location {
            Value::Ui => (to, None),
            Value::Parameter => (0, Some(std::ptr::without_provenance_mut(to as usize))),
        };
        unsafe { SystemParametersInfoW(action, ui, pv, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE) }.is_ok() && self.read() == Some(to)
    }
}

const ALL: [Preference; 25] = [
    Pointer,
    Lines,
    HideTyping,
    Locate,
    SnapToButton,
    ClickLock,
    Delay,
    Rate,
    KeyCues,
    Caret,
    Animations,
    FullWindows,
    Notification,
    Horizontal,
    Trails,
    KeyboardUi,
    SmoothText,
    Beep,
    PointerShadow,
    MenuDelay,
    MenuAnimation,
    TooltipAnimation,
    SmoothLists,
    DropShadow,
    ShowSounds,
];

#[derive(Default)]
pub(super) struct Values(Vec<(Preference, u32)>);

impl Values {
    pub(super) fn read() -> Self {
        Self(ALL.into_iter().filter_map(|setting| Some((setting, setting.read()?))).collect())
    }
    pub(super) fn sample() -> Self {
        Self(ALL.into_iter().zip([10, 3, 1, 0, 0, 0, 1, 24, 0, 1, 1, 1, 5, 3, 0, 0, 1, 1, 0, 400, 1, 1, 1, 1, 0]).collect())
    }

    pub(super) fn controls(&self, rows: &mut Vec<Row>, wanted: &[Preference]) {
        for &setting in wanted {
            if let Some(&(_, n)) = self.0.iter().find(|&&(key, _)| key == setting) {
                let (parent, ko, en) = setting.details();
                let icon = parent.info().0;
                let name = either(ko, en);
                if setting.choices().is_empty() {
                    rows.push(Row::new(icon, name, Act::Set(setting, n, u32::from(n == 0))).face(Face::Switch(n != 0)));
                } else {
                    rows.push(Row::new(icon, name, Act::Go(Page::Choose(setting))).note(setting.label(n)));
                }
            }
        }
    }

    pub(super) fn append(&self, rows: &mut Vec<Row>, page: Page) {
        for &(setting, n) in &self.0 {
            let (parent, _, _) = setting.details();
            let icon = parent.info().0;
            if page == parent {
                self.controls(rows, &[setting]);
            }
            if page == Page::Choose(setting) {
                let mut choices = setting.choices();
                // Keep a nonstandard current value visible. Do not authorize
                // writing that value unless it is one of our allowed choices.
                if !choices.is_empty() && !choices.contains(&n) {
                    choices.push(n);
                    choices.sort_unstable();
                }
                for value in choices {
                    let action = if value == n { Act::None } else { Act::Set(setting, n, value) };
                    rows.push(Row::new(icon, setting.label(value), action).face(Face::Choice(n == value)));
                }
            }
        }
    }
}

pub(super) fn search_names() -> impl Iterator<Item = (Page, [&'static str; 2])> {
    ALL.into_iter().map(|setting| {
        let (page, ko, en) = setting.details();
        (page, [ko, en])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_numeric_choice_has_bounds_and_exactly_one_native_target() {
        assert_eq!(ALL.len(), Values::sample().0.len());
        for (setting, value) in Values::sample().0 {
            assert!(setting.valid(value));
            assert!(!setting.valid(301));
            assert_eq!(ALL.iter().filter(|s| s.actions().1 == setting.actions().1).count(), 1);
        }
        assert!(!Pointer.valid(0) && !Pointer.valid(21));
        assert!(!Rate.valid(32) && !Delay.valid(4));
        assert!(Lines.valid(u32::MAX));
        assert!(MenuDelay.valid(0) && MenuDelay.valid(1000));
        assert!(!MenuDelay.valid(401) && !MenuDelay.valid(1100));
        assert!(matches!(MenuDelay.actions().2, Value::Ui));
        assert!(matches!(ShowSounds.actions().2, Value::Ui));
        assert!(matches!(PointerShadow.actions().2, Value::Parameter));
    }

    #[test]
    fn a_custom_menu_delay_remains_selected_but_cannot_be_written() {
        let mut rows = Vec::new();
        Values(vec![(MenuDelay, 425)]).append(&mut rows, Page::Choose(MenuDelay));
        let current: Vec<_> = rows.iter().filter(|r| r.face == Face::Choice(true)).collect();
        assert_eq!(current.len(), 1);
        assert_eq!(current[0].name, "425 ms");
        assert!(!current[0].enabled());
        assert!(rows.iter().all(|r| !matches!(r.act, Act::Set(_, _, 425))));
    }
}
