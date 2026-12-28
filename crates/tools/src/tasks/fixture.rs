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
        observed: 8,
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
fn service_details_wait_for_a_fresh_row_and_reject_pid_reuse() {
    let mut tasks = fixture();
    tasks.page = Page::Details;
    let service = tasks.services[0].clone();
    let target = tasks.sample.rows[0].id;
    for (created, selected) in [(target.started, Some(Key::Process(target))), (service.observed + 1, None)] {
        tasks.table.reset(Page::Details);
        tasks.sample.rows[0].id.started = created;
        tasks.pending_service = Some(service.clone());
        tasks.rebuild();
        tasks.select_pending_service();
        assert_eq!(tasks.table.selected, selected);
        assert!(tasks.pending_service.is_none());
    }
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
    assert_eq!(requested(page_request(&["/7".into()])), None);
    assert_eq!(requested(usize::MAX), None);
    for (switch, page) in ["/processes", "/performance", "/startupapps", "/users", "/details", "/services"].into_iter().zip(PAGES)
    {
        assert_eq!(requested(page_request(&["/7".into(), switch.into()])), Some(page));
    }
}

#[test]
fn combined_search_and_flat_mode_preserve_real_process_ids() {
    let mut tasks = fixture();
    tasks.search("LetTer session:1 ppid:112".into());
    assert_eq!(tasks.table.rows.len(), 1);
    assert!(matches!(tasks.table.rows[0].key, Key::Group(..)));
    tasks.table.select(0);
    tasks.table.flat = true;
    tasks.rebuild();
    assert_eq!(tasks.table.rows.len(), 2);
    assert!(tasks.table.selected.is_none());
    let id = tasks.sample.rows[2].id;
    for text in ["#408", "Letter pid:408", "SESSION:1 #408"] {
        tasks.search(text.into());
        assert_eq!(tasks.table.rows.len(), 1);
        assert_eq!(tasks.table.rows[0].key, Key::Process(id));
    }
    for text in ["#40", "pid:", "session:2 408", "ppid:408"] {
        tasks.search(text.into());
        assert!(tasks.table.rows.is_empty());
    }
}

#[test]
fn icons_are_requested_only_for_visible_distinct_process_identities() {
    use super::icons::Source;
    let mut tasks = fixture();
    tasks.expand(Key::Group(1, "Letter.exe".into()));
    assert_eq!(tasks.table.rows.len(), 9);
    let needed = tasks.icons.missing(&tasks.table.rows);
    assert_eq!(needed.len(), 8);
    for process in &tasks.sample.rows {
        assert!(needed.contains(&Source::Process(process.id)));
    }
    let first = &tasks.table.rows[..1];
    assert_eq!(tasks.icons.missing(first), vec![first[0].icon.clone().unwrap()]);
    tasks.page = Page::Startup;
    tasks.table.reset(tasks.page);
    tasks.rebuild();
    assert_eq!(tasks.icons.missing(&tasks.table.rows), vec![Source::Startup(tasks.startup[0].program.clone())]);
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
        if page == Page::Processes {
            tasks.history.focus = Some(1);
            crate::frame::preview(&mut tasks, "tasks-focus", 800, 480);
            tasks.history.focus = None;
        }
    }
}
