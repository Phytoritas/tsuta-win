//! Opt-in checks for a disposable hosted Windows runner. No real process
//! is modified. All targets are private children of this test executable.
use super::actions::{self, Action, Affinity};
use super::sample::Meter;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::Duration;
use windows::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS;

struct Helper(Child);

impl Helper {
    fn start() -> Self {
        assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(std::env::var("RUNNER_ENVIRONMENT").as_deref(), Ok("github-hosted"));
        let path = PathBuf::from(std::env::var_os("TSUTA_HOSTED_TASK_FIXTURE").unwrap());
        assert_eq!(path.file_name().unwrap(), "TsutaTaskFixture.exe");
        Self(Command::new(path).spawn().unwrap())
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "Disposable Windows runner only, see hosted.ps1"]
fn actions_on_a_private_child() {
    let mut meter = Meter::default();
    let mut helper = Helper::start();
    let sample = meter.read().unwrap();
    let id = sample.rows.iter().find(|p| p.id.pid == helper.0.id()).unwrap().id;
    super::icons::check_child(id);
    let mut reused = id;
    reused.started += 1;
    assert!(actions::apply(reused, Action::End).is_err());
    assert!(helper.0.try_wait().unwrap().is_none());
    actions::apply(id, Action::Priority(BELOW_NORMAL_PRIORITY_CLASS)).unwrap();
    assert_eq!(actions::priority(id).unwrap(), BELOW_NORMAL_PRIORITY_CLASS.0);
    let mask = Affinity::read(id).unwrap();
    let one = mask.ranges(false).split([',', '-']).next().unwrap().to_owned();
    actions::apply(id, Action::Affinity(mask.parse(&one).unwrap())).unwrap();
    assert_eq!(Affinity::read(id).unwrap().ranges(false), one);
    for on in [true, false] {
        actions::apply(id, Action::Efficiency(on)).unwrap();
        assert_eq!(actions::efficient(id).unwrap(), on);
    }
    let path = std::env::temp_dir().join(format!("tsuta-task-test-{}-{}.dmp", id.pid, id.started));
    actions::apply(id, Action::Dump(path.clone())).unwrap();
    assert!(actions::apply(id, Action::Dump(path.clone())).is_err());
    let data = std::fs::read(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(data.starts_with(b"MDMP"));
    actions::apply(id, Action::Restart).unwrap();
    helper.0.wait().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let after = meter.read().unwrap();
    let replacement = after
        .rows
        .iter()
        .find(|row| row.parent == std::process::id() && row.name.eq_ignore_ascii_case("TsutaTaskFixture.exe") && row.id != id)
        .unwrap();
    actions::apply(replacement.id, Action::End).unwrap();
}

#[test]
#[ignore = "Disposable Windows runner only, see hosted.ps1"]
fn sampling_at_500() {
    let count = Meter::default().read().unwrap().rows.len();
    let _helpers = (count..500).map(|_| Helper::start()).collect::<Vec<_>>();
    std::thread::sleep(Duration::from_secs(2));
    super::sample::tests::sample_cost();
}
