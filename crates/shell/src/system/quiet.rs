//! Whether Windows holds notifications back right now.

use crate::counts::Woke;
use crate::courier::{Courier, Reader, Teller};
use crate::{Event, Sink, Trouble};
use std::sync::atomic::{AtomicI32, Ordering};
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::*;
use windows::Win32::UI::Shell::{
    QUERY_USER_NOTIFICATION_STATE, QUNS_ACCEPTS_NOTIFICATIONS, QUNS_BUSY, QUNS_NOT_PRESENT,
    QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::core::Result;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quiet {
    #[default]
    Off,
    /// Only what the user marked as important comes through.
    Priority,
    /// Only alarms come through.
    Alarms,
}

pub struct QuietHours {
    _courier: Courier<()>,
}

// Respond synchronously without calling back into the querying app, WinRT
// or SHQueryUserNotificationState (which sends the same request to us).
static AVAILABILITY: AtomicI32 = AtomicI32::new(QUNS_NOT_PRESENT.0);

pub fn availability(locked: bool, sharing: bool, covered: bool, quiet: Quiet) {
    let state = if locked {
        QUNS_NOT_PRESENT
    } else if sharing {
        QUNS_PRESENTATION_MODE
    } else if covered || quiet != Quiet::Off {
        QUNS_BUSY
    } else {
        QUNS_ACCEPTS_NOTIFICATIONS
    };
    AVAILABILITY.store(state.0, Ordering::Relaxed);
}

pub(crate) fn notification_state() -> QUERY_USER_NOTIFICATION_STATE {
    QUERY_USER_NOTIFICATION_STATE(AVAILABILITY.load(Ordering::Relaxed))
}

impl QuietHours {
    pub(crate) fn start(sink: Sink, trouble: Trouble) -> std::io::Result<QuietHours> {
        let courier = Courier::start("quiet", |teller| Listener::new(sink, teller), trouble)?;
        Ok(QuietHours { _courier: courier })
    }
}

/// A full screen game, film or talk is running. Asked when a message is about to appear.
pub fn is_busy() -> bool {
    let state = unsafe { SHQueryUserNotificationState() };
    state.is_ok_and(|state| {
        matches!(
            state,
            QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE
        )
    })
}

struct Listener {
    sink: Sink,
    manager: ToastNotificationManagerForUser,
    token: i64,
    state: Option<Quiet>,
}

impl Listener {
    fn new(sink: Sink, teller: Teller<()>) -> Result<Listener> {
        let manager = ToastNotificationManager::GetDefault()?;
        let own = teller.clone();
        let token = manager.NotificationModeChanged(&TypedEventHandler::new(move |_, _| {
            own.tell(());
            Ok(())
        }))?;
        teller.tell(());
        Ok(Listener {
            sink,
            manager,
            token,
            state: None,
        })
    }
}

impl Reader for Listener {
    type News = ();
    const KIND: Woke = Woke::Quiet;

    fn read(&mut self, _: Vec<()>) {
        let state = match self.manager.NotificationMode() {
            Ok(ToastNotificationMode::PriorityOnly) => Quiet::Priority,
            Ok(ToastNotificationMode::AlarmsOnly) => Quiet::Alarms,
            _ => Quiet::Off,
        };
        if self.state != Some(state) {
            self.state = Some(state);
            (self.sink)(Event::Quiet(state));
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.manager.RemoveNotificationModeChanged(self.token);
    }
}
