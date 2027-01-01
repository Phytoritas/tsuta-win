use super::*;

#[test]
fn whale_may_run_from_its_registered_folder_or_one_version_below_it() {
    let app = Image::new(r"C:\Naver Whale\Application\whale.exe").unwrap();
    for relative in [r"Whale.exe", r"5.41.429.7\whale.exe"] {
        assert!(whale_image(
            &Path::new(r"C:\Naver Whale\Application").join(relative),
            &app
        ));
    }
    for other in [
        r"C:\Elsewhere\whale.exe",
        r"C:\Naver Whale\Application\5.41.429.7\other.exe",
        r"C:\Naver Whale\Application\temp\whale.exe",
        r"C:\Naver Whale\Application\5..429.7\whale.exe",
    ] {
        assert!(!whale_image(Path::new(other), &app));
    }
}

#[test]
fn matches_whole_image_in_windows_spelling_only() {
    let mut browsers = Browsers::default();
    browsers.add(Image::command(
        r#" "C:\Program Files\브라우저\Écran.exe" -- "%1""#,
    ));
    browsers.add(Image::command(r#""c:\PROGRAM FILES\브라우저\écran.EXE""#));
    assert_eq!(browsers.0.len(), 1);
    for image in [
        r"C:\Program Files\브라우저\Écran.exe",
        r"c:/program files/브라우저/éCRAN.EXE",
        r"\\?\C:\PROGRAM FILES\브라우저\écran.exe",
    ] {
        assert!(browsers.contains(Path::new(image)), "{image}");
    }
    for other in [
        r"Écran.exe",
        r"D:\Program Files\브라우저\Écran.exe",
        r"C:\Elsewhere\Écran.exe",
        r"C:\Program Files\브라우저\Écran.exe.bak",
        r"C:\Program Files\브라우저\Écran-helper.exe",
        r"C:\Program Files\브라우저\Écran.exe --app",
    ] {
        assert!(!browsers.contains(Path::new(other)), "{other}");
    }
}

#[test]
fn both_protocols_must_resolve_to_the_same_direct_executable() {
    let first = r#"C:\New\App.exe --url "%1""#;
    let second = r#""c:\new\APP.EXE""#;
    let mut browsers = Browsers::default();
    browsers.add(web_pair(|protocol| match protocol {
        "http" => Some(first.into()),
        "https" => Some(second.into()),
        _ => None,
    }));
    assert!(browsers.contains(Path::new(r"C:\New\App.exe")));
    for protocol in ["http", "https"] {
        assert!(web_pair(|name| (name == protocol).then(|| first.into())).is_none());
    }
    assert!(
        web_pair(|name| Some(
            if name == "http" {
                first
            } else {
                r"C:\Old\App.exe"
            }
            .into()
        ))
        .is_none()
    );
}

#[test]
fn no_search_path_or_guessing_at_ambiguous_commands() {
    for bad in [
        "",
        "app.exe",
        r".\app.exe",
        r"C:app.exe",
        r"C:\Program Files\New\App.exe --open",
        r#""C:\New\App.exe"#,
        r#""C:\New\App.exe"more"#,
        r#"C:\New\App.exe:"helper.exe""#,
        r"C:\New\..\other.exe",
        r"\\server\share\app.exe",
        r"\\?\UNC\server\share\app.exe",
        r"\\.\pipe\app.exe",
        r"%unexpanded%\app.exe",
        r"C:\New\%1.exe",
        r"C:\New\App.cmd",
        r"C:\Windows\System32\cmd.exe /c C:\New\App.exe",
        r#""C:\Windows\explorer.exe" "C:\New\App.exe""#,
        r#"C:\Windows\System32\RunDLL32.exe handler.dll,Open "%1""#,
    ] {
        assert!(Image::command(bad).is_none(), "{bad}");
    }
}

#[test]
fn strict_registry_strings_cannot_hide_a_second_value() {
    assert_eq!(terminated(&[65, 0]).as_deref(), Some("A"));
    for bad in [&[][..], &[0], &[65], &[65, 0, 66, 0], &[0xd800, 0]] {
        assert!(terminated(bad).is_none());
    }
}
