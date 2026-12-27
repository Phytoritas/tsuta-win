//! Folder pickers have their own process, even when no browser is open.
use super::*;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

fn name() -> HSTRING {
    format!("{}-questions", instance_name()).into()
}

pub(super) fn cancel_all() -> bool {
    cancel(&name())
}

fn cancel(name: &HSTRING) -> bool {
    unsafe {
        let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, name) else { return false };
        let _ = SetEvent(event);
        let _ = CloseHandle(event);
        true
    }
}

pub(super) struct Waiting {
    all: OwnedHandle,
    caller: Option<OwnedHandle>,
}

impl Waiting {
    pub(super) fn begin() -> Result<Option<Self>> {
        let caller = std::env::var_os("TSUTA_FOLDER_QUESTION").map(HSTRING::from);
        Self::open(&name(), caller.as_ref())
    }

    fn open(name: &HSTRING, caller: Option<&HSTRING>) -> Result<Option<Self>> {
        unsafe {
            // The last picker to leave takes the event with it. A quit cannot be lost during startup.
            let all = OwnedHandle::from_raw_handle(CreateEventW(None, true, false, name)?.0);
            let caller = if let Some(key) = caller {
                // Win holds this mutex only until a newer question or the end of its UI thread.
                let Ok(handle) = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, key) else { return Ok(None) };
                Some(OwnedHandle::from_raw_handle(handle.0))
            } else {
                None
            };
            let waiting = Self { all, caller };
            Ok((waiting.wait(0) == WAIT_TIMEOUT).then_some(waiting))
        }
    }

    fn handles(&self) -> ([HANDLE; 2], usize) {
        let all = HANDLE(self.all.as_raw_handle());
        let caller = self.caller.as_ref().map(|handle| HANDLE(handle.as_raw_handle()));
        ([all, caller.unwrap_or_default()], 1 + usize::from(caller.is_some()))
    }

    fn wait(&self, ms: u32) -> WAIT_EVENT {
        let (handles, count) = self.handles();
        unsafe { WaitForMultipleObjects(&handles[..count], false, ms) }
    }

    pub(super) fn cancelled(&self) -> bool {
        self.wait(0) != WAIT_TIMEOUT
    }

    /// Wait for messages and cancellation together, without a timer or another thread.
    pub(super) fn next(&self, message: &mut MSG) -> bool {
        let (handles, count) = self.handles();
        unsafe {
            loop {
                let result = MsgWaitForMultipleObjectsEx(Some(&handles[..count]), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                if result.0 != WAIT_OBJECT_0.0 + count as u32 {
                    return false;
                }
                if PeekMessageW(message, None, 0, 0, PM_REMOVE).as_bool() {
                    return message.message != WM_QUIT;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_cancels_every_question_in_one_home_and_does_not_stick() {
        let test = HSTRING::from(format!("Local\\Trellis-questions-test-{}", std::process::id()));
        let other = HSTRING::from(format!("{}-other", test.to_string_lossy()));
        let open = |key| Waiting::open(key, None).unwrap().unwrap();
        let (one, two, aside) = (open(&test), open(&test), open(&other));
        assert!(cancel(&test));
        assert_eq!(one.wait(0), WAIT_OBJECT_0);
        assert_eq!(two.wait(0), WAIT_OBJECT_0);
        assert_eq!(aside.wait(0), WAIT_TIMEOUT);
        drop((one, two));
        assert!(!cancel(&test));
        assert_eq!(open(&test).wait(0), WAIT_TIMEOUT);
    }

    #[test]
    fn caller_replacing_a_question_or_dying_cancels_only_its_own_picker() {
        for abandon in [false, true] {
            let home = HSTRING::from(format!("Local\\Trellis-picker-test-{}-{abandon}", std::process::id()));
            let key = HSTRING::from(format!("{}-caller", home.to_string_lossy()));
            assert!(Waiting::open(&home, Some(&key)).unwrap().is_none());
            let independent = Waiting::open(&home, None).unwrap().unwrap();
            let (ready, start) = channel();
            let (end, stop) = channel();
            let name = key.clone();
            let caller = std::thread::spawn(move || unsafe {
                let mutex = CreateMutexW(None, true, &name).unwrap();
                ready.send(()).unwrap();
                stop.recv().unwrap();
                if !abandon {
                    ReleaseMutex(mutex).unwrap();
                }
                CloseHandle(mutex).unwrap();
            });
            start.recv().unwrap();
            let waiting = Waiting::open(&home, Some(&key)).unwrap().unwrap();
            assert_eq!(waiting.wait(0), WAIT_TIMEOUT);
            end.send(()).unwrap();
            caller.join().unwrap();
            let expected = if abandon { WAIT_ABANDONED } else { WAIT_OBJECT_0 };
            assert_eq!(waiting.wait(2000).0, expected.0 + 1);
            assert_eq!(independent.wait(0), WAIT_TIMEOUT);
        }
    }
}
