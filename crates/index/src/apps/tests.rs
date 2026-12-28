use super::*;
use crate::{Ask, Commands, Kind, finder::answer, index::Index, local_now, search::Search};
use discovery::Origin;
use std::ffi::OsStr;

fn add(apps: &mut Found, name: &str, opens: &str, target: Option<&Path>) {
    apps.add(name.into(), opens.into(), target, OsString::new(), None);
}

#[test]
fn the_same_app_is_listed_once_with_all_its_names() {
    let mut apps = Found::default();
    let word = Path::new(r"C:\Office\WINWORD.EXE");
    add(&mut apps, "Word", r"shell:AppsFolder\Word", Some(word));
    add(&mut apps, "Word", r"C:\Menu\Word.lnk", Some(word));
    add(
        &mut apps,
        "Microsoft Word",
        r"C:\Desktop\Word.lnk",
        Some(Path::new(r"c:\office\winword.exe")),
    );
    add(&mut apps, "Uninstall Word", "x", None);
    add(
        &mut apps,
        "계산기",
        r"shell:AppsFolder\Calculator!App",
        None,
    );
    assert_eq!(apps.list.len(), 2);
    assert_eq!(
        apps.list[0].names,
        ["Word", "WINWORD", "워드", "WINWORD.EXE", "Microsoft Word"]
    );
    assert_eq!(apps.list[0].opens, r"shell:AppsFolder\Word");
    assert_eq!(apps.list[1].names, ["계산기", "calculator"]);
    // Removing something can be the purpose of the app.
    add(&mut apps, "배경 제거: Photos", "x", None);
    for name in ["카카오톡 제거", "Uninstall", "ReadMe", "Uninstaller"] {
        add(&mut apps, name, "y", None);
    }
    add(
        &mut apps,
        "Setup options",
        "z",
        Some(Path::new(r"C:\Office\unins000.exe")),
    );
    assert_eq!(apps.list.len(), 3);
}

#[test]
fn namesakes_and_profiles_keep_their_own_launchers_without_indexing_arguments() {
    let mut apps = Found::default();
    for (opens, path, args) in [
        ("school.lnk", r"C:\One\Browser.exe", "--profile School"),
        ("school copy.lnk", r"C:\One\Browser.exe", "--profile School"),
        ("home.lnk", r"C:\One\Browser.exe", "--profile Home"),
        ("another.lnk", r"C:\Two\Browser.exe", "--profile School"),
    ] {
        apps.add(
            "Browser".into(),
            opens.into(),
            Some(Path::new(path)),
            args.into(),
            None,
        );
    }
    assert_eq!(apps.list.len(), 3);
    assert_eq!(apps.list[0].opens, "school.lnk");
    assert_eq!(apps.list[1].opens, "home.lnk");
    assert_eq!(apps.list[2].opens, "another.lnk");
    assert!(
        apps.list
            .iter()
            .all(|app| app.names == ["Browser", "Browser.exe"])
    );
}

#[test]
fn shell_tools_keep_the_identity_recognized_by_the_open_handler() {
    for (id, name, file) in [
        ("Microsoft.Windows.ControlPanel", "제어판", "control.exe"),
        ("Microsoft.Windows.Explorer", "파일 탐색기", "explorer.exe"),
    ] {
        let mut apps = Found::default();
        let opens = format!(r"shell:AppsFolder\{id}");
        apps.add(
            name.into(),
            opens.clone().into(),
            None,
            OsString::new(),
            Some(OsStr::new(id)),
        );
        let hits = query(&index_of(&apps.list), file).hits;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, Path::new(&opens));
    }
}

#[test]
fn program_notices_cover_exactly_the_depth_that_is_discovered() {
    let notice = |place: Place, name: &str| place.notices(&name.encode_utf16().collect::<Wide>());
    assert!(notice(Place::Desktop, r"\editor.lnk"));
    assert!(!notice(Place::Desktop, r"\report.docx"));
    assert!(notice(Place::Programs, r"\New.App"));
    assert!(notice(Place::Programs, r"\New.App\editor.EXE"));
    assert!(!notice(Place::Programs, r"\New.App\output.log"));
    assert!(!notice(Place::Programs, r"\New.App\internal\helper.exe"));
}

#[test]
fn packaged_entries_do_not_collapse_on_a_shared_host_or_translated_name() {
    let mut apps = Found::default();
    for id in [
        "Microsoft.WindowsCalculator_1234!App",
        "Demo.Tools_9876!Basic",
    ] {
        apps.add(
            "계산기".into(),
            format!(r"shell:AppsFolder\{id}").into(),
            Some(Path::new(r"C:\Shared\Host.exe")),
            OsString::new(),
            Some(OsStr::new(id)),
        );
    }
    assert_eq!(apps.list.len(), 2);
    assert!(apps.list[0].names.iter().any(|n| n == "calc.exe"));
    assert!(apps.list[0].names.iter().any(|n| n == "WindowsCalculator"));
    assert!(!apps.list[0].names.iter().any(|n| n.contains("1234")));
}

fn index_of(apps: &[App]) -> Index {
    let mut index = Index::new();
    let root = index.put_root(&[], &APPS.encode_utf16().collect::<Wide>(), 0);
    for app in apps {
        let names: Vec<_> = app.names.iter().map(String::as_str).collect();
        let opens = app.opens.encode_wide().collect::<Wide>();
        index.put_app(root, &names, &opens);
    }
    index
}

fn query(index: &Index, text: &str) -> crate::Answer {
    let ask = Ask {
        text: text.into(),
        now: local_now(),
        near: None,
        limit: 12,
    };
    answer(
        index,
        &mut Search::default(),
        &Commands::default(),
        &ask,
        &|| true,
    )
    .unwrap()
}

#[test]
fn localized_system_tools_and_executable_aliases_reach_the_normal_search_reader() {
    let path = PathBuf::from(r"C:\Windows\System32\UserAccountControlSettings.exe");
    for korean in [false, true] {
        let mut apps = Found::default();
        apps.include(
            Entry {
                source: Origin::Tool("사용자 계정 컨트롤 설정", "User Account Control settings"),
                path: path.clone(),
                changed: None,
            },
            korean,
        );
        let mut index = index_of(&apps.list);
        let root = index.put_root(&["Files"], &r"C:\Files".encode_utf16().collect::<Wide>(), 0);
        index.put(
            root,
            &"UserAccountControlSettings.exe.notes"
                .encode_utf16()
                .collect::<Wide>(),
            false,
            1,
            10,
        );
        for text in [
            "UserAccountControlSettings.exe",
            "UserAccountControlSettings",
            "UAC",
            "사용자 계정 컨트롤 설정",
            "User Account Control settings",
        ] {
            let result = query(&index, text);
            assert_eq!(result.hits[0].kind, Kind::App, "{text}");
            assert_eq!(result.hits[0].path, path);
        }
    }
}

#[test]
#[ignore = "opt-in read-only inventory of installed apps, with only aggregate counts"]
fn installed_app_coverage() {
    use crate::source::Signals;
    use std::sync::mpsc;
    let desk = Desk {
        source: 0,
        signals: Signals::default().into(),
        keeper: mpsc::sync_channel(1).0,
        fresh: true,
        bookmark: None,
    };
    let start = Instant::now();
    let places = discovery::places();
    let entries = discovery::snapshot(&places, &desk).unwrap();
    let paths = entries
        .iter()
        .filter(|entry| matches!(entry.source, Origin::Registered(_)))
        .count();
    let portable = entries
        .iter()
        .filter(|entry| entry.source == Origin::Portable)
        .count();
    let _ = fingerprint(&places, &entries);
    let elapsed = start.elapsed();
    let (apps, whole) = read(&desk, entries).unwrap();
    let by_file = apps
        .iter()
        .filter(|app| {
            app.names
                .iter()
                .any(|n| discovery::executable(Path::new(n)))
        })
        .count();
    let modern = apps
        .iter()
        .filter(|app| app.opens.to_string_lossy().contains('!'))
        .count();
    let index = index_of(&apps);
    let matches = query(&index, "UserAccountControlSettings.exe");
    eprintln!(
        "snapshot={elapsed:?}, cold={:?}, App Paths={paths}, loose candidates={portable}, apps={}, packaged={modern}, with executable alias={by_file}, UAC hits={}",
        start.elapsed(),
        apps.len(),
        matches.total
    );
    assert!(whole);
    assert!(matches.hits.iter().any(|hit| {
        hit.kind == Kind::App
            && hit
                .path
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("UserAccountControlSettings.exe"))
    }));
}
