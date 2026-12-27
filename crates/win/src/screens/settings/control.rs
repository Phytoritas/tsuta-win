//! The control panel keeps the same commands as search. Only the
//! presentation changes, including the path back to Windows itself.
use super::*;
use crate::session::Action;

pub(super) fn append(rows: &mut Vec<Row>) {
    use Page::*;
    let pages: [&[Page]; 8] = [
        &[Power, About],
        &[Mouse, Keyboard],
        &[Sound, Display],
        &[Network],
        &[Software, Apps],
        &[Storage],
        &[Accounts],
        &[Time, Access],
    ];
    let labels = [
        either("시스템 및 보안", "System & security"),
        either("하드웨어", "Hardware"),
        either("소리 및 화면", "Sound & display"),
        either("네트워크", "Network"),
        either("프로그램", "Programs"),
        either("파일 및 복구", "Files & recovery"),
        either("사용자 계정", "User accounts"),
        either("시간 및 접근성", "Time & access"),
    ];
    let mut sections = pages.map(|group| group.iter().map(|&p| Row::page(p, "")).collect::<Vec<_>>());
    let mut links = Vec::new();
    catalog::links(&mut links, Control);
    let mut rest = Vec::new();
    for row in links {
        if row.face == Face::Caption {
            continue;
        }
        let target = match &row.act {
            Act::Send(cmd) => match **cmd {
                Command::System(Action::Applet(item)) => match item {
                    "sysdm.cpl" | "Microsoft.WindowsFirewall" | "Microsoft.AdministrativeTools" => Some(0),
                    "Microsoft.DevicesAndPrinters" | "joy.cpl" => Some(1),
                    "Microsoft.ColorManagement" | "Microsoft.Fonts" | "Microsoft.AutoPlay" => Some(2),
                    "ncpa.cpl"
                    | "Microsoft.NetworkAndSharingCenter"
                    | "Microsoft.InternetOptions"
                    | "Microsoft.RemoteAppAndDesktopConnections"
                    | "Microsoft.PhoneAndModem" => Some(3),
                    "Microsoft.ProgramsAndFeatures" | "Microsoft.IndexingOptions" => Some(4),
                    "Microsoft.FolderOptions"
                    | "Microsoft.FileHistory"
                    | "Microsoft.StorageSpaces"
                    | "Microsoft.Recovery"
                    | "Microsoft.SyncCenter"
                    | "Microsoft.WorkFolders" => Some(5),
                    "Microsoft.UserAccounts" | "Microsoft.CredentialManager" | "Microsoft.BitLockerDriveEncryption" => Some(6),
                    "Microsoft.DateAndTime" | "Microsoft.RegionAndLanguage" | "Microsoft.EaseOfAccessCenter" => Some(7),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        };
        if let Some(i) = target {
            sections[i].push(row);
        } else {
            rest.push(row);
        }
    }
    for (title, section) in labels.into_iter().zip(sections) {
        rows.push(Row::caption(title).face(Face::Group));
        rows.extend(section.into_iter().map(|item| item.face(Face::Item)));
    }
    if !rest.is_empty() {
        rows.push(Row::caption(either("Windows 제어판과 시스템 도구", "Windows Control Panel & system tools")));
        rows.extend(rest);
    }
}

/// A group is a heading followed by all its entries. Cards on the
/// same line use the tallest group's height, without spacer controls.
pub(super) fn arrange(rows: &mut [Row], width: f32, y: &mut f32) -> usize {
    let across = if width >= 776. {
        4
    } else if width >= 380. {
        2
    } else {
        1
    };
    let mut groups = Vec::with_capacity(8);
    let mut start = 0;
    while start < rows.len() && rows[start].face == Face::Group {
        let end = start + 1 + rows[start + 1..].iter().take_while(|r| r.face == Face::Item).count();
        groups.push(start..end);
        start = end;
    }
    let across = across.min(groups.len()).max(1);
    let gap = 11.;
    let step = (width + gap) / across as f32;
    for line in groups.chunks(across) {
        let count = line.iter().map(|r| r.len()).max().unwrap_or(1);
        let height = 16. + count as f32 * 32.;
        for (col, range) in line.iter().enumerate() {
            let x = col as f32 * step;
            let w = step - gap;
            rows[range.start].area = Rect::new(x, *y, w, height);
            for (n, row) in rows[range.start + 1..range.end].iter_mut().enumerate() {
                row.area = Rect::new(x + 5., *y + 40. + n as f32 * 32., w - 10., 31.);
            }
        }
        *y += height + gap;
    }
    start
}
