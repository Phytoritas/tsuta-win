use super::*;
use std::sync::Mutex;

struct TestKey(String);
impl Drop for TestKey {
    fn drop(&mut self) {
        use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};
        if self.0.starts_with(r"Software\Tsuta Test\Tools-") {
            unsafe {
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &windows::core::HSTRING::from(&self.0));
            }
        }
    }
}

#[test]
fn edits_on_a_private_key_round_trip_and_undo() {
    let base = Path::parse(r"HKCU\Software\Tsuta Test").unwrap();
    let key = base
        .child(&format!(
            "Tools-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ))
        .unwrap();
    let child = key.child("한글").unwrap();
    let _cleanup = TestKey(key.sub.clone());
    Journal::default().apply(vec![Edit::Ensure(base)]).unwrap();
    let mut journal = Journal::default();
    let mut edits = vec![Edit::Create(key.clone()), Edit::Create(child.clone())];
    for kind in 0..=11 {
        let value = match kind {
            1 => Value::parse(kind, "가나다", false).unwrap(),
            2 => Value::parse(kind, "%USERPROFILE%", false).unwrap(),
            7 => Value::parse(kind, "가\r\n나", false).unwrap(),
            4 | 5 | 11 => Value::parse(kind, "0x12345678", false).unwrap(),
            _ => Value { kind, bytes: vec![42; 300 + kind as usize] },
        };
        edits.push(Edit::Value(child.clone(), format!("sample-{kind}"), Some(value)));
    }
    let name = "긴".repeat(1024);
    edits.push(Edit::Value(child.clone(), name, Some(Value::parse(1, "테스트", false).unwrap())));
    journal.apply(edits).unwrap();
    let snapshot = child.list().unwrap();
    assert_eq!(snapshot.values.len(), 13);
    let found = Mutex::new(Vec::new());
    let count = find::search(vec![key.clone()], "sample", 640, &AtomicBool::new(false), |hits| {
        found.lock().unwrap().extend(hits);
        true
    });
    assert_eq!(count.keys, 2);
    assert_eq!(found.into_inner().unwrap().len(), 12);
    let stale = Edit::Replace(child.clone(), "sample-0".into(), None, Some(Value::parse(1, "changed", false).unwrap()));
    let temporary = Edit::Replace(child.clone(), "temporary".into(), None, Some(Value::parse(1, "", false).unwrap()));
    assert!(Journal::default().apply(vec![temporary, stale]).is_err());
    let mut rename = Journal::default();
    rename.apply(vec![Edit::Rename(child.clone(), "임시".into())]).unwrap();
    assert!(child.list().is_err());
    rename.undo().unwrap();
    assert_eq!(child.list().unwrap().values, snapshot.values);
    let mut deletion = Journal::default();
    deletion.apply(vec![Edit::Remove(child.clone())]).unwrap();
    assert!(child.list().is_err());
    deletion.undo().unwrap();
    for (name, value) in snapshot.values {
        let handle = child.open(windows::Win32::System::Registry::KEY_QUERY_VALUE).unwrap();
        assert_eq!(handle.get(&name).unwrap(), Some(value));
    }
    journal.undo().unwrap();
    assert!(key.list().is_err());
}

#[test]
#[ignore = "disposable hosted Windows only, needs backup and restore privileges"]
fn hosted_hive() {
    if std::env::var_os("TSUTA_ADMIN_HIVE").is_none() {
        return;
    }
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
    assert_eq!(std::env::var("RUNNER_ENVIRONMENT").as_deref(), Ok("github-hosted"));
    let file = PathBuf::from(std::env::var_os("TSUTA_ADMIN_HIVE").unwrap());
    let path = Path::parse(&format!("HKU\\TsutaToolsTest-{}", std::process::id())).unwrap();
    permissions::hive(&path, Some(&file)).unwrap();
    let contents = path.list();
    permissions::hive(&path, None).unwrap();
    assert!(contents.unwrap().values.iter().any(|v| v.0 == "TestValue"));
    assert!(path.list().is_err());
}
