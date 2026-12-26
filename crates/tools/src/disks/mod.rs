//! Disk Management. Only a freshly verified basic data partition may be changed.
mod provider;
mod storage;

use crate::{admin::*, frame::*};
use std::ffi::OsString;
use storage::{Action, Disk, Partition};

const MENU: u64 = 1;
const REFRESH: u64 = 2;
const INFO: u64 = 3;
const INITIALIZE: u64 = 4;
const CREATE: u64 = 5;
const RESIZE: u64 = 6;
const LETTER: u64 = 7;
const FORMAT: u64 = 8;
const LABEL: u64 = 9;
const DELETE: u64 = 10;
const COPY: u64 = 11;
const MIB: u64 = 1024 * 1024;

pub fn open(_args: &[OsString]) -> Result<Option<Box<dyn Tool>>> {
    Ok(Some(Box::<Manager>::default()))
}

enum Reply {
    Listed(Result<Vec<Disk>>),
    Changed(Result<()>),
}

#[derive(Default)]
struct Manager {
    disks: Vec<Disk>,
    lines: Vec<(usize, Option<usize>)>,
    rows: Rows,
    busy: bool,
    changing: bool,
    info: String,
    work: Work<Reply>,
}

fn bytes(n: u64) -> String {
    let mut value = n as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        if value < 1024.0 {
            return format!("{value:.1} {unit}");
        }
        value /= 1024.0;
    }
    n.to_string()
}

fn size(text: &str) -> Result<u64> {
    text.trim()
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(MIB))
        .filter(|n| *n > 0)
        .ok_or_else(|| tr("크기를 MiB 단위로 입력해 주세요", "Enter a positive size in MiB").into())
}

fn health(d: &Disk) -> &'static str {
    match d.health {
        0 => tr("정상", "Healthy"),
        1 => tr("경고", "Warning"),
        2 => tr("오류", "Unhealthy"),
        _ => tr("알 수 없음", "Unknown"),
    }
}

fn summary(d: &Disk, p: Option<&Partition>) -> String {
    let mut text = format!("{}\n{}   {}   {}", d.title(), d.layout(), bytes(d.size), health(d));
    if let Some(p) = p {
        text.push_str(&format!(
            "\n{}   {}   {}\n{}    {}",
            p.title(),
            p.role.label(),
            bytes(p.size),
            tr("오프셋", "Offset"),
            p.offset
        ));
        if let Some(v) = &p.volume {
            text.push_str(&format!("\n{}    {}\n{}", v.system, v.free.map(bytes).unwrap_or_default(), v.device));
        }
    } else {
        text.push_str(&format!("\n{}    {}", tr("가장 큰 빈 공간", "Largest free extent"), bytes(d.available)));
    }
    text
}

impl Manager {
    fn load(&mut self, cx: &Context) {
        self.busy = true;
        self.work.run(cx, || Reply::Listed(storage::list()));
    }

    fn set(&mut self, disks: Vec<Disk>) {
        self.lines.clear();
        for (i, d) in disks.iter().enumerate() {
            self.lines.push((i, None));
            self.lines.extend((0..d.partitions.len()).map(|n| (i, Some(n))));
        }
        self.disks = disks;
        self.info.clear();
    }

    fn replies(&mut self, cx: &Context) {
        while let Some(reply) = self.work.receive() {
            self.busy = false;
            match reply {
                Reply::Listed(Ok(disks)) => self.set(disks),
                Reply::Listed(Err(e)) => {
                    self.set(Vec::new());
                    self.info = e;
                }
                Reply::Changed(result) => {
                    self.changing = false;
                    if let Err(e) = result {
                        failed(cx, &e);
                    }
                    self.load(cx);
                }
            }
        }
    }

    fn selected(&self) -> Option<(&Disk, Option<usize>)> {
        let &(index, part) = self.lines.get(self.rows.selected)?;
        Some((&self.disks[index], part))
    }

    fn command(&mut self, cx: &Context, id: u64) -> Result<()> {
        if self.busy {
            return Ok(());
        }
        if id == REFRESH {
            self.load(cx);
            return Ok(());
        }
        let Some((disk, index)) = self.selected() else {
            if id == MENU && command_menu(cx, Window::Disks, vec![(REFRESH, tr("새로 고침", "Refresh"))]) == Some(REFRESH) {
                self.load(cx);
            }
            return Ok(());
        };
        let part = index.map(|i| &disk.partitions[i]);
        let description = summary(disk, part);
        if id == MENU {
            let mut entries = vec![(INFO, tr("속성", "Properties")), (COPY, tr("정보 복사", "Copy details"))];
            if let Some(p) = part {
                if p.writable {
                    entries.push((RESIZE, tr("크기 변경", "Resize")));
                    entries.push((
                        LETTER,
                        if p.letter.is_some() {
                            tr("드라이브 문자 제거", "Remove drive letter")
                        } else {
                            tr("드라이브 문자 지정", "Assign drive letter")
                        },
                    ));
                    if p.volume.is_some() {
                        entries.push((LABEL, tr("볼륨 이름 변경", "Rename volume")));
                        entries.push((FORMAT, tr("포맷", "Format")));
                    }
                    entries.push((DELETE, tr("파티션 삭제", "Delete partition")));
                }
            } else if disk.writable && !disk.system {
                if disk.style == 0 && disk.partitions.is_empty() {
                    entries.push((INITIALIZE, tr("디스크 초기화", "Initialize disk")));
                } else if matches!(disk.style, 1 | 2) && disk.available > 0 {
                    entries.push((CREATE, tr("새 파티션", "New partition")));
                }
            }
            if let Some(choice) = command_menu(cx, Window::Disks, entries) {
                self.command(cx, choice)?;
            }
            return Ok(());
        }
        if id == INFO {
            cx.notice(&self.title(), &description);
            return Ok(());
        }
        if id == COPY {
            cx.copy(&description);
            return Ok(());
        }
        if !disk.writable || part.map_or(disk.system, |p| !p.writable) {
            return Err(storage::protected());
        }
        let (action, title, change) = match (id, part) {
            (INITIALIZE, None) => {
                let Some(style) = cx.menu(&[(2, "GPT"), (1, "MBR")]) else { return Ok(()) };
                (
                    Action::Initialize(style as u16),
                    tr("디스크를 초기화할까요?", "Initialize this disk?"),
                    if style == 2 { "GPT".into() } else { "MBR".into() },
                )
            }
            (CREATE, None) => {
                let Some(value) =
                    cx.prompt(tr("새 크기 · MiB, 최대 크기는 비워 두세요", "Size in MiB · leave blank for maximum"), "", false)
                else {
                    return Ok(());
                };
                let n = if value.trim().is_empty() { None } else { Some(size(&value)?) };
                (Action::Create(n), tr("파티션을 만들까요?", "Create a partition?"), bytes(n.unwrap_or(disk.available)))
            }
            (RESIZE, Some(p)) => {
                let Some(value) = cx.prompt(tr("새 크기 · MiB", "New size in MiB"), &(p.size / MIB).to_string(), false)
                else {
                    return Ok(());
                };
                let n = size(&value)?;
                (
                    Action::Resize(n),
                    tr("파티션 크기를 바꿀까요?", "Resize this partition?"),
                    format!("{} → {}", bytes(p.size), bytes(n)),
                )
            }
            (LETTER, Some(p)) => {
                if let Some(c) = p.letter {
                    (Action::RemoveLetter(c), tr("드라이브 문자를 제거할까요?", "Remove the drive letter?"), format!("{c}:"))
                } else {
                    let Some(s) = cx.prompt(tr("드라이브 문자", "Drive letter"), "", false) else { return Ok(()) };
                    let letter = s.trim().trim_end_matches(':').to_ascii_uppercase();
                    let c =
                        letter.parse::<char>().ok().filter(char::is_ascii_uppercase).ok_or_else(|| {
                            tr("A부터 Z까지 한 글자를 입력해 주세요", "Enter one letter from A to Z").to_owned()
                        })?;
                    (Action::AddLetter(c), tr("드라이브 문자를 지정할까요?", "Assign this drive letter?"), format!("{c}:"))
                }
            }
            (FORMAT | LABEL, Some(p)) => {
                let v = p.volume.as_ref().ok_or_else(provider::incomplete)?;
                let Some(label) = cx.prompt(tr("볼륨 이름", "Volume label"), &v.label, false) else { return Ok(()) };
                if id == LABEL {
                    (Action::Label(label.clone()), tr("볼륨 이름을 바꿀까요?", "Rename this volume?"), label)
                } else {
                    let Some(n) = cx.menu(&[(1, "NTFS"), (2, "exFAT"), (3, "FAT32"), (4, "ReFS")]) else { return Ok(()) };
                    let system = ["NTFS", "exFAT", "FAT32", "ReFS"][n as usize - 1];
                    let Some(mode) = cx.menu(&[(1, tr("빠른 포맷", "Quick format")), (2, tr("전체 포맷", "Full format"))])
                    else {
                        return Ok(());
                    };
                    let full = mode == 2;
                    let change = format!(
                        "{} · {system} · {label}",
                        if full { tr("전체 포맷", "Full format") } else { tr("빠른 포맷", "Quick format") }
                    );
                    (
                        Action::Format { system, label, full },
                        tr("모든 데이터를 지우고 포맷할까요?", "Erase all data and format this volume?"),
                        change,
                    )
                }
            }
            (DELETE, Some(_)) => (
                Action::Delete,
                tr("파티션과 모든 데이터를 삭제할까요?", "Delete this partition and all its data?"),
                String::new(),
            ),
            _ => return Ok(()),
        };
        if cx.confirm(title, &format!("{description}\n\n{change}")) {
            let expected = disk.clone();
            self.busy = true;
            self.changing = true;
            self.work.run(cx, move || Reply::Changed(storage::change(expected, index, action)));
        }
        Ok(())
    }

    fn map(&self, ui: &mut Ui<'_>, area: Rect) {
        let Some((disk, selected)) = self.selected() else { return };
        if disk.size == 0 || area.w <= 0.0 {
            return;
        }
        ui.label(
            Rect::new(area.x, area.y, area.w, ROW),
            &format!("{}  ·  {}  ·  {}", disk.title(), disk.layout(), bytes(disk.size)),
        );
        let band = Rect::new(area.x, area.y + ROW + 4.0, area.w, 30.0);
        ui.canvas.round(band, 5.0, ui.theme.line);
        let scale = band.w as f64 / disk.size as f64;
        let first = self.rows.selected - selected.map_or(0, |n| n + 1);
        for (i, p) in disk.partitions.iter().enumerate() {
            let x = band.x + (p.offset as f64 * scale) as f32;
            let w = ((p.size as f64 * scale) as f32 - 1.0).max(1.0).min((band.right() - x).max(0.0));
            if w <= 0.0 {
                continue;
            }
            let block = Rect::new(x, band.y, w, band.h);
            let active = selected == Some(i);
            let fill = if active {
                ui.theme.chosen
            } else if p.writable {
                ui.theme.accent_soft
            } else {
                ui.theme.off
            };
            ui.canvas.round(block, 3.0, fill);
            let label = format!("{}   {}", p.title(), bytes(p.size));
            if w > 40.0 {
                ui.canvas.text(
                    if w < 135.0 { p.role.label() } else { &label },
                    block.inset(6.0, 0.0),
                    Style::new(13.0, Weight::Regular),
                    if active { ui.theme.chosen_ink } else { ui.theme.ink },
                );
            }
            ui.hit(block, SECOND + (first + 1 + i) as u64, &label);
        }
        let tail = Rect::new(area.x, band.bottom() + 3.0, area.w, ROW);
        ui.label(tail, &format!("{}   {}", tr("가장 큰 빈 공간", "Largest free extent"), bytes(disk.available)));
    }
}

impl Tool for Manager {
    fn title(&self) -> String {
        tr("디스크 관리", "Disk Management").into()
    }
    fn can_close(&mut self, _: &mut Context) -> bool {
        !self.changing
    }
    fn draw(&mut self, ui: &mut Ui<'_>) {
        let area = ui.area.inset(10.0, 6.0);
        bar(
            ui,
            area,
            &[
                (MENU, tr("작업", "Actions"), 85.0),
                (REFRESH, tr("새로 고침", "Refresh"), 84.0),
                (INFO, tr("속성", "Properties"), 92.0),
            ],
        );
        let mut list = body(area);
        if list.h > 220.0 {
            list.h -= 104.0;
            self.map(ui, Rect::new(list.x, list.bottom() + 5.0, list.w, 98.0));
        }
        let w = (list.w - 11.0).max(0.0);
        let widths = [w * 0.36, w * 0.14, w * 0.15, w * 0.17, w * 0.18];
        let mut x = list.x;
        for (label, width) in [
            tr("디스크와 파티션", "Disk and partition"),
            tr("형식", "Format"),
            tr("용량", "Capacity"),
            tr("여유 공간", "Free space"),
            tr("상태", "Status"),
        ]
        .into_iter()
        .zip(widths)
        {
            ui.label(Rect::new(x + 7.0, list.y, width, ROW), label);
            x += width;
        }
        list.y += ROW;
        list.h -= ROW;
        self.rows.draw(ui, list, self.lines.len(), SCROLL, |ui, r, i, selected| {
            let (di, pi) = self.lines[i];
            let disk = &self.disks[di];
            let cells = if let Some(index) = pi {
                let p = &disk.partitions[index];
                let v = p.volume.as_ref();
                [
                    format!("      {}", p.title()),
                    v.map_or_else(String::new, |v| v.system.clone()),
                    bytes(p.size),
                    v.and_then(|v| v.free).map(bytes).unwrap_or_default(),
                    p.role.label().to_owned(),
                ]
            } else {
                [disk.title(), disk.layout().into(), bytes(disk.size), bytes(disk.available), health(disk).into()]
            };
            ui.columns(r, FIRST + i as u64, &std::array::from_fn::<_, 5, _>(|j| (cells[j].as_str(), widths[j])), selected);
        });
        let summary;
        status(
            ui,
            area,
            if self.changing {
                tr("변경을 적용하는 중", "Applying change")
            } else if self.busy {
                tr("저장소를 읽는 중", "Reading storage")
            } else if self.info.is_empty() {
                summary = format!(
                    "{}    {}",
                    quantity(self.disks.len(), "디스크", "disk"),
                    quantity(self.lines.len() - self.disks.len(), "파티션", "partition"),
                );
                &summary
            } else {
                &self.info
            },
        );
    }

    fn event(&mut self, cx: &mut Context, event: Event) {
        use Event::*;
        let double = matches!(event, Double(_));
        let right = matches!(event, Right(_));
        let id = match event {
            Start => REFRESH,
            Tick => {
                self.replies(cx);
                return;
            }
            Click(id) | Double(id) | Right(id) if id >= FIRST => {
                let index = (id % FIRST) as usize;
                if index >= self.lines.len() {
                    return;
                }
                self.rows.show(index);
                if right {
                    MENU
                } else if double {
                    INFO
                } else {
                    return;
                }
            }
            Click(id) => id,
            Wheel(n) => {
                self.rows.wheel(n);
                return;
            }
            Scroll(SCROLL, n) => {
                self.rows.first = n;
                return;
            }
            Key(0x74) => REFRESH,
            Key(13) => INFO,
            Key(0x2e) => DELETE,
            Key(0x43) if cx.ctrl => COPY,
            Key(code) => {
                self.rows.key(code, self.lines.len());
                return;
            }
            _ => return,
        };
        if let Err(e) = self.command(cx, id) {
            failed(cx, &e);
        }
    }
}

#[cfg(test)]
pub(crate) fn fixture() -> Box<dyn Tool> {
    let mut view = Manager::default();
    let disk = Disk {
        number: 1,
        name: "Example".into(),
        size: 1024 * MIB,
        available: 128 * MIB,
        style: 2,
        health: 0,
        writable: true,
        partitions: vec![
            Partition { number: 1, offset: MIB, size: 127 * MIB, role: storage::Role::Efi, ..Default::default() },
            Partition {
                number: 2,
                offset: 128 * MIB,
                size: 768 * MIB,
                role: storage::Role::Data,
                letter: Some('T'),
                writable: true,
                volume: Some(storage::Volume {
                    label: "Projects".into(),
                    system: "NTFS".into(),
                    free: Some(200 * MIB),
                    ..Default::default()
                }),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    view.set(vec![disk]);
    Box::new(view)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sizes_never_wrap_or_round_to_zero() {
        assert_eq!(size("4096").unwrap(), 4096 * MIB);
        assert!(size("0").is_err());
        assert!(size("18446744073709551615").is_err());
    }
}
