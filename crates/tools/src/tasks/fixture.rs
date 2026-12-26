//! Offscreen only. None of the labels or readings are taken from the PC.
use super::sample::Process;
use super::*;
use std::time::{Duration, Instant};
use tsuta_shell::{system::programs::Id, windows::Program};
use windows::Win32::System::RemoteDesktop::WTSActive;
use windows::Win32::System::Services::SERVICE_RUNNING;

fn fixture() -> Tasks {
    let mut tasks = Tasks::new(Monitor::idle(), Page::Processes);
    let sample = &mut tasks.sample;
    sample.cores = 8;
    for (i, name) in
        ["Sketch.exe", "Letter.exe", "Letter.exe", "Canvas.exe", "Camera.exe", "Photos.exe", "Map.exe", "Journal.exe"]
            .into_iter()
            .enumerate()
    {
        sample.rows.push(Process {
            id: Id { pid: 400 + i as u32 * 4, started: i as u64 + 1 },
            name: name.into(),
            session: 1,
            parent: 112,
            base_priority: 8,
            handles: 37 + i as u32,
            threads: 8,
            working: 100_000_000 * (i as u64 + 1),
            private: 25_000_000,
            ticks: 102_000_000,
            cpu: Some(i as f32 * 0.011),
            gpu: Some(i as f32 * 0.005),
            disk: Some(12000. * i as f64),
            net: Some(24. * i as f64),
        });
    }
    let now = Instant::now();
    for t in 0..=60 {
        sample.cpu = Some(0.4 + (t as f32 * 0.45).sin() * 0.25);
        sample.memory = Some((3_500_000_000 + 2_000_000 * t, 8_000_000_000));
        sample.gpu = Some(0.27 + (t as f32 * 0.1).cos() * 0.15);
        sample.disk = Some((t % 9) as f64 * 384000.);
        sample.net = Some((t % 15) as f64 * 2120.);
        tasks.history.add(now + Duration::from_secs(t), sample);
    }
    tasks.sessions.push(Session { id: 1, name: "Demo".into(), state: WTSActive });
    tasks.services.push(Service {
        name: "PrintDemo".into(),
        display: "Sample print service".into(),
        pid: 400,
        state: SERVICE_RUNNING,
        can_stop: true,
    });
    tasks.startup.push(autorun::Entry {
        key: autorun::Key { source: autorun::Source::Run, machine: false, name: "Journal".into() },
        program: Program::new(Some(r"C:\Demo\Journal.exe".into()), None).into(),
        label: "Journal".into(),
        on: true,
        settings: false,
    });
    tasks
}

#[test]
fn groups_never_end_multiple_tasks_and_do_not_merge_sessions() {
    let mut tasks = fixture();
    let index = tasks.sample.rows.iter().position(|p| p.id.pid == 408).unwrap();
    tasks.rebuild();
    let key = Key::Group(1, "Letter.exe".into());
    tasks.table.selected = Some(key.clone());
    assert!(tasks.table.position().is_some());
    tasks.expand(key);
    assert_eq!(tasks.table.rows.iter().filter(|r| r.nested).count(), 2);
    tasks.sample.rows[index].session = 2;
    tasks.rebuild();
    assert!(tasks.table.selected.is_none());
    assert!(tasks.table.rows.iter().all(|r| matches!(r.key, Key::Process(_))));
    tasks.search("408".to_owned());
    assert_eq!(tasks.table.rows.len(), 1);
}

#[test]
fn startup_hint_follows_the_launch_marker() {
    assert_eq!(initial(&[OsString::from("/7")]), Page::Processes);
    assert_eq!(initial(&["/7", "/Startup"].map(OsString::from)), Page::Startup);
}

#[test]
#[ignore = "Offscreen render, synthetic task list only"]
fn pages() {
    let mut tasks = fixture();
    for page in PAGES {
        tasks.page = page;
        tasks.table.reset(page);
        tasks.rebuild();
        tasks.table.select(0);
        for (w, h) in [(1060, 678), (420, 270)] {
            crate::frame::preview(&mut tasks, &format!("tasks-{page:?}"), w, h);
        }
    }
}
