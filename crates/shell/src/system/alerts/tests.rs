use super::*;
use std::cell::RefCell;
use windows::Win32::Foundation::E_FAIL;

#[test]
fn banner_wakeups_ignore_history_and_repeated_delivery_of_the_same_key() {
    let start = 200_000_000;
    let mut last = (start, u32::MAX);
    let now = start + 10_000_000;
    assert!(!fresh(&mut last, (start - 1, 4), now));
    assert!(fresh(&mut last, (now, 5), now));
    assert!(!fresh(&mut last, (now, 5), now));
    assert!(!fresh(&mut last, (now + 1, 6), now + 200_000_000));
    assert!(fresh(&mut last, (now + 2, 5), now + 2));
}

#[test]
fn banner_never_logs_sender_or_app_identity() {
    let banner = Banner {
        name: "Private sender".to_owned(),
        source: BannerSource::Toast {
            app: "Private.App".to_owned(),
            key: None,
        },
    };
    assert!(!format!("{:?}", Event::Alerts(Change::Banner(banner))).contains("Private"));
}

#[test]
fn only_undecided_permission_can_still_be_requested() {
    assert_eq!(
        permission(Ok(Access::Unspecified)),
        Err(Problem::Unspecified)
    );
    assert_eq!(permission(Ok(Access::Allowed)), Ok(()));
    assert_eq!(permission(Ok(Access::Denied)), Err(Problem::Access));
    assert_eq!(permission(Err(E_FAIL.into())), Err(Problem::Access));
}

struct Fake {
    calls: RefCell<Vec<Call>>,
    fail: Option<Call>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Call {
    List,
    Launch(Key, Option<WindowId>),
    Remove(Key),
}

impl Fake {
    fn record(&self, action: Call) -> Result<()> {
        self.calls.borrow_mut().push(action);
        if self.fail == Some(action) {
            Err(E_FAIL.into())
        } else {
            Ok(())
        }
    }
}
impl Source for Fake {
    fn list(&self) -> Result<Vec<Alert>> {
        self.record(Call::List)?;
        Ok(Vec::new())
    }
    fn launch(&self, key: Key, window: Option<WindowId>) -> Result<()> {
        self.record(Call::Launch(key, window))
    }
    fn remove(&self, key: Key) -> Result<()> {
        self.record(Call::Remove(key))
    }
}

#[test]
fn only_a_successful_open_dismisses_and_neither_action_enumerates() {
    let key = Key { id: 1, stamp: 2 };
    let window = Some(WindowId(3));
    let (open, launch) = (Wish::Open(key, window), Call::Launch(key, window));
    let mut fake = Fake {
        calls: RefCell::default(),
        fail: Some(launch),
    };
    assert_eq!(apply(&fake, open).unwrap_err(), Problem::Open);
    assert_eq!(fake.calls.take(), [launch]);
    fake.fail = None;
    apply(&fake, open).unwrap();
    assert_eq!(fake.calls.take(), [launch, Call::Remove(key)]);
}

#[test]
fn clearing_names_each_one_and_reports_those_that_stay() {
    let keys = [1, 2, 3].map(|id| Key { id, stamp: 7 });
    let fake = Fake {
        calls: RefCell::default(),
        fail: Some(Call::Remove(keys[1])),
    };
    assert_eq!(refused(&fake, &keys), [keys[1]]);
    assert_eq!(fake.calls.take(), keys.map(Call::Remove));
}

#[test]
fn mixed_arrivals_group_by_id_and_windows_ticks_become_unix_seconds() {
    let row = |id, app: &str| Alert {
        key: Key {
            id,
            stamp: (11_644_473_600 + i64::from(id)) * 10_000_000,
        },
        app: app.into(),
        name: "Private".into(),
        title: "Mock title".into(),
        body: "Mock body".into(),
    };
    let rows = grouped(vec![row(2, "a"), row(3, "b"), row(1, "b"), row(4, "a")]);
    assert_eq!(
        rows.iter().map(Alert::seconds).collect::<Vec<_>>(),
        [4, 2, 3, 1]
    );
    let debug = format!(
        "{:?}",
        Event::Alerts(Change::Answer(1, Wish::Read, Ok(rows)))
    );
    assert!(!debug.contains("Private") && !debug.contains("Mock"))
}
