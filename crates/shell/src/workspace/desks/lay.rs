//! Lays a desk out again. Windows that are still open go to their places, and the rest is opened.

use super::look::{open_folders, open_windows};
use super::model::*;
use super::{DeskChange, Outcome};
use crate::monitors::{Monitor, monitors, same_monitor};
use crate::pump::lock;
use crate::tidy::{exists, put};
use crate::windows::{List, Program, Start, Target, Tracker, WindowChange, start_now, title};
use crate::workspace::link::{ToTrellis, TrellisLink, TrellisWindow};
use crate::{Rect, WindowId};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Large programs need a while for their first window.
const PATIENCE: Duration = Duration::from_secs(40);
const TRELLIS_PATIENCE: Duration = Duration::from_secs(10);

/// Where a saved frame belongs on the monitors of today.
pub(super) fn target(place: &Place, now: &[Monitor]) -> Option<(Rect, Monitor)> {
    let monitor = same_monitor(now, &place.monitor)?;
    let frame = if monitor.area != place.monitor.area || monitor.dpi != place.monitor.dpi {
        place.frame.carried(&place.monitor.work, &monitor.work)
    } else if monitor.work != place.monitor.work {
        // The bar may have reserved its edge after the window was saved.
        // Keep its size and move it only as far as needed to clear the bar.
        place.frame.kept_in(&monitor.work)
    } else {
        place.frame
    };
    Some((frame, monitor.clone()))
}

pub(super) fn lay_out(
    desk: &Desk,
    chosen: &[usize],
    trellis: Option<&Mutex<TrellisLink>>,
    tell: &dyn Fn(DeskChange),
) {
    let id = desk.id;
    let told = |index: usize, outcome| {
        tell(DeskChange::Window {
            desk: id,
            index,
            outcome,
        })
    };
    let wanted: Vec<(usize, &DeskWindow)> = chosen
        .iter()
        .filter_map(|&index| Some((index, desk.windows.get(index)?)))
        .collect();
    let now = monitors();

    let of_trellis = |window: &DeskWindow| match (&window.what, target(&window.place, &now)) {
        (What::Trellis(known), Some((frame, _))) => Some(TrellisWindow {
            window: 0,
            frame,
            ..known.clone()
        }),
        _ => None,
    };
    let (own, mut others): (Vec<_>, Vec<_>) = wanted
        .into_iter()
        .partition(|(_, window)| matches!(window.what, What::Trellis(_)));
    if !own.is_empty() {
        let windows = own
            .iter()
            .filter_map(|(_, window)| of_trellis(window))
            .collect();
        let outcome = match open_trellis(own[0].1, windows, trellis) {
            true => Outcome::Placed,
            false => Outcome::Failed,
        };
        own.iter().for_each(|(index, _)| told(*index, outcome));
    }

    let mut taken: Vec<WindowId> = Vec::new();
    // What names its document or folder chooses first, so that a mere program does not take its window.
    others.sort_by_key(|(_, window)| window.what == What::Program);
    let news = Newcomers::listen();
    let mut open: Vec<Candidate> = open_windows()
        .into_iter()
        .map(|window| Candidate::of(window.into()))
        .collect();
    add_folders(&mut open);
    others.retain(|(index, window)| match claim(window, &open, &mut taken) {
        Some(found) => {
            told(*index, settle(found, &window.place, &now));
            false
        }
        None => true,
    });
    others.retain(|(index, window)| {
        let started = window.opening().is_some_and(|(target, arguments)| {
            let exists = match &window.what {
                What::Folder(path) | What::Document(path) => path.exists(),
                _ => true,
            };
            exists
                && start_now(&Start {
                    target,
                    arguments,
                    folder: None,
                })
                .is_ok()
        });
        if !started {
            told(*index, Outcome::Failed);
        }
        started
    });
    let end = Instant::now() + PATIENCE;
    while let (false, Some(news)) = (others.is_empty(), &news) {
        let Ok(candidate) = news.next(end) else { break };
        let mut candidates = vec![candidate];
        add_folders(&mut candidates);
        others.retain(
            |(index, window)| match claim(window, &candidates, &mut taken) {
                Some(found) => {
                    told(*index, settle(found, &window.place, &now));
                    false
                }
                None => true,
            },
        );
    }
    others
        .iter()
        .for_each(|(index, _)| told(*index, Outcome::NotSeen));
    tell(DeskChange::LaidOut { desk: id });
}

/// A window that may be one of those looked for.
struct Candidate {
    window: WindowId,
    program: Arc<Program>,
    title: String,
    folder: Option<PathBuf>,
}

impl Candidate {
    fn of(window: WindowId) -> Candidate {
        let handle = window.handle();
        Candidate {
            window,
            program: Arc::new(Program::of(handle)),
            title: title(handle),
            folder: None,
        }
    }
}

fn add_folders(candidates: &mut [Candidate]) {
    let is_explorer = |candidate: &Candidate| {
        candidate
            .program
            .short_name()
            .eq_ignore_ascii_case("explorer")
    };
    if !candidates.iter().any(is_explorer) {
        return;
    }
    let folders = open_folders().unwrap_or_default();
    for candidate in candidates.iter_mut() {
        let own = folders
            .iter()
            .find(|(window, _)| *window == candidate.window);
        candidate.folder = own.map(|(_, folder)| folder.clone());
    }
}

fn claim(wanted: &DeskWindow, open: &[Candidate], taken: &mut Vec<WindowId>) -> Option<WindowId> {
    let fits = |candidate: &&Candidate| {
        !taken.contains(&candidate.window)
            && wanted.fits(
                &candidate.program,
                &candidate.title,
                candidate.folder.as_deref(),
            )
    };
    let found = open.iter().find(fits)?.window;
    taken.push(found);
    Some(found)
}

fn settle(window: WindowId, place: &Place, now: &[Monitor]) -> Outcome {
    let Some((frame, monitor)) = target(place, now) else {
        return Outcome::Placed;
    };
    if put(window, frame, &monitor).is_err() {
        return match exists(window) {
            true => Outcome::Refused,
            false => Outcome::NotSeen,
        };
    }
    let how = match place.stand {
        Stand::Usual => return Outcome::Placed,
        Stand::Maximized => SW_SHOWMAXIMIZED,
        Stand::Minimized => SW_SHOWMINNOACTIVE,
    };
    let _ = unsafe { ShowWindowAsync(window.handle(), how) };
    Outcome::Placed
}

/// Hears about new windows and new titles while programs start.
struct Newcomers {
    told: Receiver<Candidate>,
    _tracker: crate::pump::Pump<Tracker>,
}

impl Newcomers {
    fn listen() -> Option<Newcomers> {
        let (tell, told) = channel();
        let (ready, is_ready) = channel();
        let list = Arc::<Mutex<List>>::default();
        let started = Mutex::new(false);
        let heard = Box::new(move |change| match change {
            WindowChange::Ready => {
                *lock(&started) = true;
                let _ = ready.send(());
            }
            WindowChange::Opened(entry) | WindowChange::Changed(entry) if *lock(&started) => {
                let (window, program) = (entry.window, entry.program);
                let _ = tell.send(Candidate {
                    window,
                    program,
                    title: entry.title.to_string(),
                    folder: None,
                });
            }
            _ => {}
        });
        let tracker = Tracker::start(list, heard, Box::new(|_| ())).ok()?;
        is_ready.recv_timeout(Duration::from_secs(5)).ok()?;
        Some(Newcomers {
            told,
            _tracker: tracker,
        })
    }

    fn next(&self, end: Instant) -> Result<Candidate, std::sync::mpsc::RecvTimeoutError> {
        self.told
            .recv_timeout(end.saturating_duration_since(Instant::now()))
    }
}

/// Trellis puts its windows in place itself. It is started first when it does not run.
fn open_trellis(
    first: &DeskWindow,
    windows: Vec<TrellisWindow>,
    link: Option<&Mutex<TrellisLink>>,
) -> bool {
    let Some(link) = link else { return false };
    if !lock(link).is_connected() {
        let Some(path) = first.path.clone() else {
            return false;
        };
        let tray = Start {
            target: Target::File(path),
            arguments: "--tray".into(),
            folder: None,
        };
        if start_now(&tray).is_err() {
            return false;
        }
        let end = Instant::now() + TRELLIS_PATIENCE;
        while !lock(link).is_connected() {
            if Instant::now() > end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    lock(link).say(ToTrellis::OpenWindows { windows });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(name: &str, width: i32, dpi: u32) -> Monitor {
        let area = Rect::new(0, 0, width, width / 2);
        Monitor {
            handle: 0,
            name: name.into(),
            area,
            work: area,
            dpi,
            primary: true,
        }
    }

    #[test]
    fn a_frame_keeps_its_place_or_its_share() {
        let place = Place {
            frame: Rect::new(1_000, 500, 800, 400),
            stand: Stand::Usual,
            monitor: monitor("a", 2_000, 96),
        };
        assert_eq!(
            target(&place, &[monitor("a", 2_000, 96)]).unwrap().0,
            place.frame
        );
        assert_eq!(
            target(&place, &[monitor("b", 1_000, 96)]).unwrap().0,
            Rect::new(500, 250, 400, 200)
        );
        assert!(target(&place, &[]).is_none());
    }

    #[test]
    fn a_new_reserved_edge_does_not_hide_a_restored_title_bar() {
        let mut left = monitor("left", 3840, 192);
        left.area = Rect::new(-3840, 0, 3840, 2160);
        left.work = left.area;
        let mut place = Place {
            frame: Rect::new(-3400, 0, 900, 700),
            stand: Stand::Usual,
            monitor: left.clone(),
        };
        left.work.top = 76;
        assert_eq!(
            target(&place, std::slice::from_ref(&left)).unwrap().0,
            Rect::new(-3400, 76, 900, 700)
        );
        place.frame.top += 120;
        assert_eq!(target(&place, &[left]).unwrap().0, place.frame);
    }

    #[test]
    fn every_window_is_claimed_once() {
        let program = Arc::new(Program::new(Some("c:\\a.exe".into()), None));
        let open = [1, 2].map(|window| Candidate {
            window: WindowId(window),
            program: program.clone(),
            title: "a".into(),
            folder: None,
        });
        let wanted = DeskWindow {
            what: What::Program,
            certainty: Certainty::ProgramOnly,
            title: String::new(),
            path: Some("C:\\A.exe".into()),
            app_id: None,
            place: Place {
                frame: Rect::default(),
                stand: Stand::Usual,
                monitor: monitor("a", 100, 96),
            },
        };
        let mut taken = Vec::new();
        let claimed: Vec<_> = (0..3).map(|_| claim(&wanted, &open, &mut taken)).collect();
        assert_eq!(claimed, [Some(WindowId(1)), Some(WindowId(2)), None]);
    }
}
