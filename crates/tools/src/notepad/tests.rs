use super::*;

#[test]
#[ignore = "one process per sample, isolated LOCALAPPDATA required"]
fn blank_first_frame() {
    let base = std::env::var_os("TSUTA_STARTUP_FIXTURE").unwrap();
    assert_eq!(std::env::var_os("LOCALAPPDATA"), Some(base));
    let start = std::time::Instant::now();
    let mut tool = open(&[]).unwrap().unwrap();
    let frame = crate::frame::snapshot(tool.as_mut(), 870, 620, 1., false).unwrap();
    let elapsed = start.elapsed();
    assert_eq!(frame.len(), 870 * 620 * 4);
    println!("blank first frame {} us", elapsed.as_micros());
}

#[test]
fn incomplete_print_commands_never_restore_or_print_an_unrelated_tab() {
    assert!(open(&[OsString::from("/P")]).is_err());
    assert!(open(&[OsString::from("/PT"), OsString::from("input.txt")]).is_err());
    assert!(open(&[OsString::from("/P"), OsString::from("invalid\0name")]).is_err());
}

pub(super) struct Temp(pub(super) PathBuf);
impl Temp {
    pub(super) fn file(label: &str) -> Self {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tools-fixtures");
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder.join(format!("{label}-{}.txt", std::process::id())))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn replacing_across_runs_survives_save_and_recovery() {
    let temp = Temp::file("draft");
    let file = &temp.0;
    std::fs::write(file, b"\xef\xbb\xbfalpha\r\nbeta\ngamma").unwrap();
    let mut doc = Document::open(file, None).unwrap();
    doc.replace(5..5, "!").unwrap();
    let expression = Document::search(r"(?m)^(alpha)!", true, true).unwrap();
    assert_eq!(doc.substitute(&expression, "$1?", true, true).unwrap(), 1);
    doc.save(file).unwrap();
    assert_eq!(std::fs::read(file).unwrap(), b"\xef\xbb\xbfalpha?\r\nbeta\ngamma");
    doc.undo(false);
    doc.replace(0..1, "새").unwrap();
    let draft = doc.draft();
    let recovered = Document::restore(draft).unwrap();
    assert_eq!(recovered.text(0..recovered.len()), "새lpha!\r\nbeta\ngamma");
    assert!(recovered.dirty());
}

#[test]
fn editing_keeps_bom_mixed_endings_and_unicode_boundaries() {
    for codec in [Encoding::Utf8, Encoding::Utf8Bom, Encoding::Le, Encoding::Be, Encoding::Korean] {
        let file = Temp::file(codec.label());
        let text = "새싹\r\n잎\n줄기\r뿌리";
        let mut bytes = codec.bom().to_vec();
        bytes.extend(codec.encode(text).unwrap());
        std::fs::write(&file.0, &bytes).unwrap();
        let mut doc = Document::open(&file.0, None).unwrap();
        assert_eq!(codec, doc.encoding());
        assert_eq!(doc.count_lines(0..doc.len()), 3);
        let first = doc.next(0);
        assert_eq!(doc.previous(first), 0);
        let next_line = doc.next(doc.line_end(0));
        assert_eq!(doc.previous(next_line), doc.line_end(0));
        doc.replace(0..first, "꽃").unwrap();
        doc.undo(false);
        assert!(!doc.dirty());
        doc.undo(true);
        assert_eq!(doc.text(0..doc.len()), "꽃싹\r\n잎\n줄기\r뿌리", "{codec:?} redo");
        doc.save(&file.0).unwrap();
        let mut expected = codec.bom().to_vec();
        expected.extend(codec.encode("꽃싹\r\n잎\n줄기\r뿌리").unwrap());
        assert_eq!(std::fs::read(&file.0).unwrap(), expected, "{codec:?} save");
    }
}

#[test]
#[ignore = "generated sparse fixture, opt in for 64-bit file offsets"]
fn multi_gib_open() {
    use std::os::windows::fs::FileExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_SPARSE},
    };
    let file = Temp::file("large");
    let tail = b"\nlast\n";
    let offset = 5_u64 * 1024 * 1024 * 1024;
    {
        let writable = std::fs::File::create(&file.0).unwrap();
        let mut returned = 0;
        unsafe {
            DeviceIoControl(HANDLE(writable.as_raw_handle()), FSCTL_SET_SPARSE, None, 0, None, 0, Some(&mut returned), None)
        }
        .unwrap();
        writable.seek_write(tail, offset).unwrap();
    }
    let start = std::time::Instant::now();
    let mut doc = Document::open(&file.0, None).unwrap();
    let opened = start.elapsed();
    let offset = offset as usize;
    assert_eq!(doc.text(offset..doc.len()), "\nlast\n");
    doc.replace(offset + 1..offset + 5, "끝").unwrap();
    assert_eq!(doc.text(offset..doc.len()), "\n끝\n");
    doc.undo(false);
    assert_eq!(doc.len(), offset + tail.len());
    println!("5 GiB sparse file open, {} µs", opened.as_micros());
}

#[test]
fn changed_source_cannot_silently_replay_draft_offsets() {
    let file = Temp::file("conflict");
    std::fs::write(&file.0, b"abc").unwrap();
    let mut doc = Document::open(&file.0, None).unwrap();
    doc.replace(1..2, "X").unwrap();
    let draft = doc.draft();
    drop(doc);
    std::fs::write(&file.0, b"other bytes").unwrap();
    assert!(Document::restore(draft).is_err());
}

#[test]
fn locked_and_unavailable_tabs_do_not_hide_untitled_edits() {
    let scratch = Temp::file("session");
    let folder = scratch.0.with_extension(format!(
        "journal-{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir(&folder).unwrap();
    let missing = Temp::file("removed");
    std::fs::write(&missing.0, b"will move").unwrap();
    let mut first = Journal::in_folder(folder.clone()).unwrap();
    let mut second = Journal::in_folder(folder.clone()).unwrap();
    let mut note = Document::default();
    note.replace(0..0, "새싹🌿").unwrap();
    first.write(&[Document::open(&missing.0, None).unwrap(), note], 1).unwrap();
    let mut tabs = Vec::new();
    let mut active = 0;
    second.reopen(&mut tabs, &mut active).unwrap();
    assert!(tabs.is_empty());
    drop(first);
    std::fs::remove_file(&missing.0).unwrap();
    assert!(second.reopen(&mut tabs, &mut active).is_err());
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[active].text(0..tabs[active].len()), "새싹🌿");
    second.write(&tabs, active).unwrap();
    drop(second);
    std::fs::write(&missing.0, b"returned").unwrap();
    tabs.clear();
    let mut third = Journal::in_folder(folder.clone()).unwrap();
    third.reopen(&mut tabs, &mut active).unwrap();
    assert_eq!(tabs.len(), 2);
    assert!(tabs[active].dirty());
    drop(third);
    for entry in std::fs::read_dir(&folder).unwrap() {
        std::fs::remove_file(entry.unwrap().path()).unwrap();
    }
    std::fs::remove_dir(folder).unwrap();
}

#[test]
fn distant_line_numbers_count_split_crlf_once() {
    let mut doc = Document::default();
    let mut source = "A".repeat(1024 * 1024 - 1);
    source.push_str("\r\nB\nC");
    doc.replace(0..0, &source).unwrap();
    doc.top = doc.len();
    let mut lines = lines::Lines::default();
    assert_eq!(lines.number(&doc, 0), None);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let number = loop {
        if let Some(line) = lines.number(&doc, 0) {
            break line;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert_eq!(number, 2);
    doc.top = 0;
    assert_eq!(lines.number(&doc, 0), Some(0));
}

#[test]
fn empty_regex_matches_advance_and_wrap() {
    let mut note = Notepad { regex: true, query: "^".into(), ..Default::default() };
    note.text("A\r\nB").unwrap();
    note.search(NEXT).unwrap();
    assert_eq!(note.doc().caret, 0);
    note.search(NEXT).unwrap();
    assert_eq!(note.doc().caret, 3);
    note.search(NEXT).unwrap();
    assert_eq!(note.doc().caret, 0);
}

#[test]
fn words_coalesce_without_crossing_a_save_or_a_move() {
    let file = Temp::file("typing");
    let mut doc = Document::default();
    doc.replace(0..0, "()").unwrap();
    doc.set(1, false);
    for ch in ["새", "싹"] {
        doc.replace(doc.caret..doc.caret, ch).unwrap();
    }
    doc.save(&file.0).unwrap();
    for ch in ["이", "다"] {
        doc.replace(doc.caret..doc.caret, ch).unwrap();
    }
    assert_eq!(doc.text(0..doc.len()), "(새싹이다)");
    doc.undo(false);
    assert_eq!(doc.text(0..doc.len()), "(새싹)");
    assert!(!doc.dirty());
    doc.undo(false);
    assert_eq!(doc.text(0..doc.len()), "()");
    doc.undo(true);
    doc.undo(true);
    assert_eq!(doc.text(0..doc.len()), "(새싹이다)");
}

#[test]
fn edits_across_fragments_keep_offsets_and_line_breaks() {
    let mut doc = Document::default();
    let mut text = String::new();
    let mut states = vec![text.clone()];
    for (range, replacement) in [(0..0, "abc\r\ndef"), (1..1, "12"), (5..5, "!"), (2..7, "XYZ\r"), (3..4, ""), (0..2, "한글")] {
        doc.replace(range.clone(), replacement).unwrap();
        text.replace_range(range, replacement);
        states.push(text.clone());
    }
    let check = |doc: &Document, expected: &str| {
        assert_eq!(doc.text(0..doc.len()), expected);
        for i in 0..=expected.len() {
            let bytes = expected.as_bytes();
            let newline = |c: &u8| matches!(*c, b'\r' | b'\n');
            assert_eq!(doc.line_start(i), bytes[..i].iter().rposition(newline).map_or(0, |p| p + 1));
            assert_eq!(doc.line_end(i), bytes[i..].iter().position(newline).map_or(bytes.len(), |p| i + p));
        }
    };
    check(&doc, &text);
    for expected in states.iter().rev().skip(1) {
        doc.undo(false);
        check(&doc, expected);
    }
    for expected in states.iter().skip(1) {
        doc.undo(true);
        check(&doc, expected);
    }
}

#[test]
fn transcode_and_fragmented_search_keep_file_offsets() {
    for codec in [Encoding::Utf8, Encoding::Le, Encoding::Be, Encoding::Korean] {
        let mut doc = Document::default();
        let prefix = "잎".repeat(65535);
        doc.replace(0..0, &prefix).unwrap();
        doc.convert(codec).unwrap();
        let mark = doc.len();
        doc.replace(mark..mark, "꽃\r\n하나\n꽃\r\n둘").unwrap();
        let pattern = Document::search(r"(꽃)\r\n(하나|둘)", true, true).unwrap();
        let first = doc.find(&pattern, mark).unwrap().unwrap();
        assert_eq!(first.start, mark);
        let last = doc.find(&pattern, first.end).unwrap().unwrap();
        assert_eq!(last.end, doc.len());
        assert_eq!(doc.substitute(&pattern, "$2 $1", true, true).unwrap(), 2);
        assert_eq!(doc.text(mark..doc.len()), "하나 꽃\n둘 꽃");
    }
}

#[test]
#[ignore = "offscreen renderer"]
fn preview() {
    let mut pad = Notepad::default();
    pad.text("식물의 잎과 줄기\r\nA line with Unicode 🌿 and\ta tab.\n").unwrap();
    pad.text("iiii  잎의 길이\t12.50 mm\nWWWW  잎의 너비\t08.20 mm\n").unwrap();
    pad.text(&"Word wrap keeps this line visible. ".repeat(12)).unwrap();
    pad.finding = true;
    pad.query = "잎".to_owned();
    pad.replacement = "꽃".to_owned();
    pad.search(NEXT).unwrap();
    crate::frame::preview(&mut pad, "notepad", 870, 620);
}
