use super::*;
use crate::apps::{Failure, Wish};
use tsuta_shell::workspace::link::ToTrellis;

impl Engines {
    pub(super) fn capture(&self, mode: crate::apps::Capture) {
        use crate::apps::Capture;
        let opened = match mode {
            Capture::Area => tsuta_shell::capture::start(),
            Capture::Window => tsuta_shell::capture::start_window(),
            Capture::Screen => tsuta_shell::capture::start_screen(),
            Capture::Video => false,
        };
        if !opened {
            self.open_address(mode.address());
        }
    }

    pub(super) fn app_start(&self, key: &str) -> Option<Start> {
        self.pins
            .iter()
            .find(|pin| pin.key() == key)
            .map(Pin::start)
            .or_else(|| self.programs.get(key).and_then(|program| Start::of(program)))
    }

    pub(super) fn app_action(&self, state: &State, wish: Wish, reply: &mut Reply) {
        let post = self.post.clone();
        let windows = self.shell.windows();
        match wish {
            Wish::Capture(mode) => self.capture(mode),
            Wish::Administrator(key) => {
                if let (Some(windows), Some(start)) = (windows, self.app_start(&key)) {
                    windows.as_administrator(start, move || post.put(News::NotStarted));
                } else {
                    reply.say(words::not_started());
                }
            }
            Wish::Task(start) => self.launch(start),
            Wish::Open { key, paths, dropped } => {
                let Some(app) = state
                    .app(&key)
                    .filter(|_| !paths.is_empty() && paths.len() <= 256 && paths.iter().all(|path| path.is_absolute()))
                else {
                    return reply.say(Failure::Open.words());
                };
                if app.is_trellis() {
                    self.show_in_trellis(paths);
                } else if let (Some(windows), Some(start)) = (windows, self.app_start(&key)) {
                    windows.open_with(start, paths, dropped, move || post.put(News::AppFailed(Failure::Open)));
                } else {
                    reply.say(Failure::Open.words());
                }
            }
            Wish::End { key, owners } => {
                let program = state.app(&key).and_then(|app| app.program.clone());
                if let (Some(windows), Some(program)) = (windows, program) {
                    windows.end_program(program, owners, move || post.put(News::AppFailed(Failure::End)));
                } else {
                    reply.say(Failure::End.words());
                }
            }
        }
    }

    fn show_in_trellis(&self, paths: Arc<[PathBuf]>) {
        if self.shell.trellis(|link| {
            if !link.is_connected() {
                return false;
            }
            link.say(ToTrellis::Show { paths: paths.to_vec() });
            true
        }) == Some(true)
        {
            return;
        }
        let post = self.post.clone();
        self.run(move || {
            if let Some(exe) = tsuta_shell::windows::trellis_path()
                && trellis(exe, &paths).spawn().is_ok()
            {
                return;
            }
            post.put(News::AppFailed(Failure::Open));
        });
    }
}

fn trellis(exe: PathBuf, paths: &[PathBuf]) -> std::process::Command {
    let mut show = std::process::Command::new(exe);
    if paths.len() > 1 {
        show.arg("--select");
    }
    show.args(paths);
    show
}

#[test]
fn trellis_opens_a_single_path_or_selects_a_group() {
    let paths = [PathBuf::from(r"C:\Tools\one.txt"), PathBuf::from(r"C:\Tools\two.txt")];
    let args = |slice: &[PathBuf]| trellis("trellis.exe".into(), slice).get_args().map(PathBuf::from).collect::<Vec<_>>();
    assert_eq!(args(&paths[..1]), paths[..1]);
    assert_eq!(args(&paths), [PathBuf::from("--select"), paths[0].clone(), paths[1].clone()]);
}
