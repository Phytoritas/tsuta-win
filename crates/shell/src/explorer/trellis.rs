use super::Place;
use crate::pump::lock;
use crate::workspace::link::{ToTrellis, TrellisLink, TrellisWindow};
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

pub(crate) struct Trellis {
    program: PathBuf,
    link: Option<Arc<Mutex<TrellisLink>>>,
}

pub(super) struct Sent {
    pub place: Place,
    answer: Option<Receiver<Vec<TrellisWindow>>>,
}

impl Sent {
    /// A folder lookup may finish after the first reply. Ask again without opening it twice.
    pub fn confirmed(&mut self, trellis: &Trellis) -> bool {
        if let Some(answer) = &self.answer {
            match answer.try_recv() {
                Ok(windows) if shown(&self.place, &windows) => return true,
                Err(TryRecvError::Empty) => return false,
                _ => {}
            }
        }
        self.answer = trellis.ask();
        false
    }
}

fn shown(place: &Place, windows: &[TrellisWindow]) -> bool {
    windows.iter().any(|window| {
        let Some(tab) = window.tabs.get(window.active) else {
            return false;
        };
        match place {
            Place::Home => true,
            Place::Folder { path, selected } => {
                tab.folder == *path && (selected.is_empty() || tab.selected == *selected)
            }
        }
    })
}

impl Trellis {
    pub fn new(program: PathBuf, link: Option<Arc<Mutex<TrellisLink>>>) -> Self {
        Self { program, link }
    }

    fn ask(&self) -> Option<Receiver<Vec<TrellisWindow>>> {
        let link = lock(self.link.as_ref()?);
        link.is_connected().then(|| link.ask_windows())
    }

    pub(super) fn send(&self, place: Place) -> Option<Sent> {
        self.link.as_ref()?;
        self.open(&place).then(|| Sent {
            place,
            answer: self.ask(),
        })
    }

    pub(crate) fn open(&self, place: &Place) -> bool {
        if let Some(link) = &self.link {
            let link = lock(link);
            if link.is_connected() {
                link.foreground();
                link.say(request(place));
                return true;
            }
        }
        let mut launch = Command::new(&self.program);
        match place {
            Place::Home => launch.arg("--new-window"),
            Place::Folder { path, selected } if selected.is_empty() => launch.arg(path),
            Place::Folder { selected, .. } => launch.arg("--select").args(selected),
        };
        let Ok(child) = launch.spawn() else {
            return false;
        };
        let _ = unsafe { AllowSetForegroundWindow(child.id()) };
        true
    }
}

fn request(place: &Place) -> ToTrellis {
    match place {
        Place::Home => ToTrellis::Show { paths: Vec::new() },
        Place::Folder { path, selected } if selected.is_empty() => ToTrellis::Show {
            paths: vec![path.clone()],
        },
        Place::Folder { selected, .. } => ToTrellis::Select {
            paths: selected.clone(),
        },
    }
}

#[test]
fn a_selected_directory_is_shown_in_its_parent() {
    let mut place = Place::Folder {
        path: r"C:\Test".into(),
        selected: vec![],
    };
    assert_eq!(
        request(&place),
        ToTrellis::Show {
            paths: vec![r"C:\Test".into()]
        }
    );
    let Place::Folder { selected, .. } = &mut place else {
        panic!()
    };
    selected.push(r"C:\Test\Photos".into());
    assert_eq!(
        request(&place),
        ToTrellis::Select {
            paths: vec![r"C:\Test\Photos".into()]
        }
    );
}

#[test]
fn only_the_active_tab_with_the_requested_folder_and_selection_confirms() {
    use crate::workspace::link::TrellisTab;
    let path = PathBuf::from(r"C:\Test");
    let file = path.join("one.txt");
    let folder = Place::Folder {
        path: path.clone(),
        selected: vec![],
    };
    let selected = Place::Folder {
        path: path.clone(),
        selected: vec![file.clone()],
    };
    let mut windows = [TrellisWindow {
        tabs: vec![
            TrellisTab {
                folder: r"C:\Other".into(),
                ..Default::default()
            },
            TrellisTab {
                folder: path,
                ..Default::default()
            },
        ],
        ..Default::default()
    }];
    assert!(!shown(&folder, &windows));
    windows[0].active = 1;
    assert!(shown(&folder, &windows));
    assert!(!shown(&selected, &windows));
    windows[0].tabs[1].selected.push(file);
    assert!(shown(&selected, &windows));
    windows[0].active = 2;
    assert!(!shown(&selected, &windows));
    assert!(!shown(&Place::Home, &windows));
}
