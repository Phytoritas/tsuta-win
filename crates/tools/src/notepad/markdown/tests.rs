use super::*;
use crate::frame::snapshot;
use crate::notepad::tests::Temp;
use trellis_documents::markup::Markdown;
use trellis_words::Language;

fn fixture(name: &str, ext: &str, contents: impl AsRef<[u8]>) -> Temp {
    let mut file = Temp::file(name);
    file.0.set_extension(ext);
    std::fs::write(&file.0, contents).unwrap();
    file
}

#[test]
fn paths_and_tab_modes_survive_view_changes_and_recovery() {
    let a = fixture("한 글", "MD", "# 제목\r\n새싹");
    let b = fixture("two words", "markdown", "**두 번째**");
    let c = fixture("일반 문서", "txt", "# Plain text");
    let paths = [&a, &b, &c].map(|t| t.0.clone().into_os_string());
    for command in [vec!["notepad"], vec!["--instead", "notepad", r"C:\Windows\notepad.exe"]] {
        let mut args = command.into_iter().map(OsString::from).collect::<Vec<_>>();
        args.extend_from_slice(&paths);
        let start = crate::parse(&args).unwrap();
        assert_eq!(start.args, &paths);
        let mut pad = Notepad::default();
        pad.tabs.clear();
        for path in start.args {
            pad.add(Path::new(path), None).unwrap();
        }
        assert_eq!(pad.tabs.len(), 3);
        assert_eq!(pad.doc().mode(), Mode::Source);
        pad.switch(TOGGLE);
        assert_eq!(pad.doc().mode(), Mode::Source);
        pad.select(0);
        assert_eq!(pad.doc().mode(), Mode::Preview);
        pad.switch(TOGGLE);
        assert_eq!(pad.doc().mode(), Mode::Source);
        pad.text("변경 ").unwrap();
        pad.switch(SPLIT);
        assert_eq!(pad.doc().mode(), Mode::Split);
        pad.select(1);
        assert_eq!(pad.doc().mode(), Mode::Preview);
        pad.select(0);
        assert_eq!(pad.doc().mode(), Mode::Split);
        pad.switch(TOGGLE);
        let draft = Document::restore(pad.doc().draft()).unwrap();
        assert!(draft.dirty());
        assert_eq!(draft.text(0..draft.len()), "변경 # 제목\r\n새싹");
        assert_eq!(std::fs::read_to_string(&a.0).unwrap(), "# 제목\r\n새싹");
    }
}

#[test]
fn inactive_urls_and_markup_never_launch_or_fetch() {
    for blocked in [
        "file:///C:/test.txt",
        "shell:appsFolder",
        "ms-settings:",
        "javascript:alert(1)",
        "data:image/png,",
        "//network/test",
        r"\\network\test",
        r"https:\\server\path",
        "https://",
        "https://a@b/",
        "https://a\nb",
        "https://a/\" --switch",
        r"file.md",
        "#note",
    ] {
        assert!(!web_link(blocked), "{blocked}");
    }
    assert!(web_link("https://example.org/한글?q=a%20b"));
    assert!(web_link("HTTP://example.org/"));
    let text = Markdown::plain(
        "# Title\n\n<script>bad()</script>\n\n![fallback](https://example.invalid/a.png)\n\n[x](javascript:alert)\n\n~~old~~",
    );
    assert!(text.contains("Title") && text.contains("fallback") && text.contains('x') && text.contains("old"));
    assert!(!text.contains("bad()") && !text.contains("javascript:") && !text.contains("~~"));
}

#[test]
fn preview_and_save_preserve_encoded_bytes_and_mixed_endings() {
    let source = "# 한글\r\n\n**단락**\r줄기";
    for enc in [Encoding::Utf8, Encoding::Utf8Bom, Encoding::Le, Encoding::Be, Encoding::Korean] {
        let mut bytes = enc.bom().to_owned();
        bytes.extend(enc.encode(source).unwrap());
        let file = fixture("원문 보존", "md", &bytes);
        let mut pad = Notepad::default();
        pad.add(&file.0, None).unwrap();
        assert!(pad.reading());
        pad.query = "단락".into();
        pad.search(NEXT).unwrap();
        assert_eq!(pad.selection(), "단락");
        assert!(!pad.doc().dirty());
        pad.switch(SPLIT);
        pad.switch(TOGGLE);
        pad.doc_mut().save(&file.0).unwrap();
        assert_eq!(std::fs::read(&file.0).unwrap(), bytes, "{enc:?}");
    }
}

#[test]
fn forced_utf16_without_a_signature_stays_unsigned_after_restoring_a_draft() {
    let encoded = Encoding::Le.encode("# A\r\nB").unwrap();
    let file = fixture("서명 없는 문서", "md", &encoded);
    let mut doc = Document::open(&file.0, Some(Encoding::Le)).unwrap();
    doc.save(&file.0).unwrap();
    assert_eq!(std::fs::read(&file.0).unwrap(), encoded);
    doc.replace(4..6, "새").unwrap();
    let mut restored = Document::restore(doc.draft()).unwrap();
    restored.save(&file.0).unwrap();
    assert_eq!(std::fs::read(&file.0).unwrap(), Encoding::Le.encode("# 새\r\nB").unwrap());
}

fn ready(pad: &mut Notepad, scale: f32, dark: bool, w: u32, h: u32) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let frame = snapshot(pad, w, h, scale, dark).unwrap();
        assert!(!pad.preview.failed);
        if pad.preview.frame.is_some() && pad.preview.presented == pad.preview.requested {
            return frame;
        }
        assert!(Instant::now() < deadline, "preview timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "offscreen renderer, run on its own to select the display language"]
fn pictures() {
    let old = Language::current();
    for language in [Language::Korean, Language::English] {
        language.select();
        let (name, title, intro, first, second, task, quote, item, count, link) = if language == Language::Korean {
            (
                "온실 기록",
                "온실 기록",
                "오늘은 **바질**과 *민트*를 살펴봤어요.",
                "바질",
                "민트",
                "잎 길이 기록",
                "같은 잎을 매주 관찰해요.",
                "작물",
                "길이",
                "자료 보기",
            )
        } else {
            (
                "Greenhouse notes",
                "Greenhouse notes",
                "A closer look at **basil** and *mint*.",
                "Basil",
                "Mint",
                "Measure leaf length",
                "Follow the same leaf each week.",
                "Plant",
                "Length",
                "Field guide",
            )
        };
        let source = format!(
            "# {title}\n\n{intro} [{link}](https://example.org/)\n\n- [x] {task}\n- [ ] {first} · {second}\n\n| {item} | {count} |\n|---|---:|\n|{first}|35 mm|\n|{second}|22 mm|\n\n> {quote}\n\n~~~text\nlength_mm = [35, 22]\n~~~\n"
        );
        let scratch = Temp::file("offscreen");
        std::fs::create_dir_all(&scratch.0).unwrap();
        let file = Temp(scratch.0.join(format!("{name}.md")));
        std::fs::write(&file.0, source).unwrap();
        let mut pad = Notepad::default();
        pad.add(&file.0, None).unwrap();
        for dark in [false, true] {
            for pct in [100, 125, 150, 200] {
                let scale = pct as f32 / 100.;
                let (w, h) = (960 * pct / 100, 680 * pct / 100);
                for (mode, label) in [(Mode::Preview, "preview"), (Mode::Split, "split")] {
                    pad.doc_mut().mode = Some(mode);
                    let pixels = ready(&mut pad, scale, dark, w, h);
                    let preview = &pad.preview;
                    let frame = preview.frame.as_ref().unwrap();
                    let text = &frame.pages[0].text;
                    for word in [title, link, task, "☑", "☐", "35 mm", "length_mm"] {
                        assert!(text.contains(word), "{text}");
                    }
                    let glyph = frame.pages[0].glyphs.iter().find(|g| g.link.is_some() && g.area.w > 0.).unwrap();
                    let origin = preview.origin(frame);
                    let center = glyph.area.center();
                    let at = Point { x: origin.x + center.x * preview.factor, y: origin.y + center.y * preview.factor };
                    assert_eq!(preview.link_at(at).as_deref(), Some("https://example.org/"));
                    if let Some(folder) = std::env::var_os("TSUTA_TOOL_PREVIEWS") {
                        let shade = if dark { "dark" } else { "light" };
                        let image = format!("{label}-{}-{shade}-{pct}-{w}-{h}.bgra", language.code());
                        std::fs::write(PathBuf::from(folder).join(image), pixels).unwrap();
                    }
                }
            }
        }
        drop(pad);
        drop(file);
        std::fs::remove_dir(&scratch.0).unwrap();
    }
    old.select();
}

#[test]
#[ignore = "offscreen search, copy and live navigation"]
fn source_selection_follows_long_links_edits_and_scroll() {
    let long_url = "hidden".repeat(170);
    let mut source = format!("# 제목\r\n[링크](https://example.org/{long_url}) **새싹**\r\n\r\n");
    for i in 0..240 {
        source.push_str(&format!("{}. Weekly note {i}, 잎 길이와 색상.\r\n", i + 1));
    }
    let file = fixture("스크롤", "md", &source);
    let mut pad = Notepad::default();
    pad.add(&file.0, None).unwrap();
    let _ = ready(&mut pad, 1., false, 840, 510);
    pad.query = "새싹".into();
    pad.search(NEXT).unwrap();
    let _ = ready(&mut pad, 1., false, 840, 510);
    assert_eq!(pad.preview.selection(pad.doc().selected()).as_deref(), Some("새싹"));
    assert_eq!(pad.selection(), "새싹");
    pad.scroll_preview(310.);
    let _ = ready(&mut pad, 1., false, 840, 510);
    let down = pad.doc().top;
    assert!(down > long_url.len());
    pad.scroll_preview(-180.);
    let _ = ready(&mut pad, 1., false, 840, 510);
    assert!(pad.doc().top < down);
    pad.switch(SPLIT);
    pad.query = "note 187".into();
    pad.search(NEXT).unwrap();
    let _ = ready(&mut pad, 1.25, true, 1120, 740);
    assert_eq!(pad.preview.selection(pad.doc().selected()).as_deref(), Some("note 187"));
    for ch in "관찰 기록".chars() {
        pad.text(&ch.to_string()).unwrap();
        let _ = snapshot(&mut pad, 1120, 740, 1.25, true).unwrap();
    }
    pad.zoom += 3;
    let _ = ready(&mut pad, 1.25, true, 1120, 740);
    let frame = pad.preview.frame.as_ref().unwrap();
    assert!(frame.pages.iter().any(|p| p.text.contains("관찰 기록")));
    assert!(pad.doc().dirty());
    assert_eq!(std::fs::read_to_string(&file.0).unwrap(), source);
}

#[test]
#[ignore = "10 MiB offscreen input workload"]
fn long_line_edits_are_not_queued_behind_layout() {
    let file = fixture("대용량", "markdown", "a".repeat(10 << 20));
    let mut pad = Notepad::default();
    pad.add(&file.0, None).unwrap();
    pad.switch(SPLIT);
    pad.doc_mut().set(8 << 20, false);
    pad.follow = true;
    let _ = snapshot(&mut pad, 940, 640, 1., false).unwrap();
    let mut elapsed = Vec::new();
    for ch in "한글 입력".chars().cycle().take(100) {
        let start = Instant::now();
        pad.text(&ch.to_string()).unwrap();
        elapsed.push(start.elapsed().as_micros());
    }
    elapsed.sort_unstable();
    println!("10 MiB long line / 100 insertions, us p50={} p95={} max={}", elapsed[49], elapsed[94], elapsed[99]);
    let _ = ready(&mut pad, 1., false, 940, 640);
    let frame = pad.preview.frame.as_ref().unwrap();
    assert!(frame.pages.iter().any(|p| p.text.contains("한글 입력")));
    assert!(pad.doc().dirty());
}
