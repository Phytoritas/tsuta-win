//! Programs that keep their place in the bar while they are closed.

use super::{Program, Start, Target};
use crate::store;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    pub name: String,
    pub target: Target,
    /// A desktop shortcut can identify the window separately from the file it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_id: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub arguments: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
}

impl Pin {
    pub fn of(program: &Program, name: String) -> Option<Pin> {
        let start = Start::of(program)?;
        Some(Pin {
            name,
            target: start.target,
            window_id: program.app_id.clone().filter(|id| !id.contains('!')),
            arguments: start.arguments,
            folder: start.folder,
        })
    }

    pub fn start(&self) -> Start {
        Start {
            target: self.target.clone(),
            arguments: self.arguments.clone(),
            folder: self.folder.clone(),
        }
    }

    /// Two profiles may launch the same executable with different arguments.
    pub fn key(&self) -> String {
        self.window_id.clone().unwrap_or_else(|| self.target.key())
    }

    fn identifies(&self, id: &str) -> bool {
        self.window_id
            .as_ref()
            .is_some_and(|known| known.eq_ignore_ascii_case(id))
            || matches!(&self.target, Target::App(known) if known.eq_ignore_ascii_case(id))
    }

    /// Index a snapshot once for a batch of windows. Only narrow the candidates:
    /// the tool arguments and the system Explorer path still have to match.
    pub fn lookup(pins: &[Pin]) -> impl Fn(&Program) -> Option<usize> + '_ {
        let mut by_key: HashMap<String, Vec<usize>> = HashMap::new();
        for (place, pin) in pins.iter().enumerate() {
            let mut key = pin.target.key();
            key.make_ascii_lowercase();
            by_key.entry(key).or_default().push(place);
            if let Some(id) = &pin.window_id {
                by_key
                    .entry(id.to_ascii_lowercase())
                    .or_default()
                    .push(place);
            }
        }
        move |program| {
            if by_key.is_empty() {
                return None;
            }
            let candidates = |key: &str| by_key.get(key).into_iter().flatten().copied();
            if let Some(id) = &program.app_id
                && let Some(place) =
                    candidates(&id.to_ascii_lowercase()).find(|&i| pins[i].identifies(id))
            {
                return Some(place);
            }
            let key = program.key.to_ascii_lowercase();
            let file = program
                .path
                .as_ref()
                .map(|path| path.to_string_lossy().to_lowercase());
            let path = file.as_deref().filter(|&path| path != key);
            let explorer = file
                .as_deref()
                .is_some_and(|path| path.ends_with("explorer.exe"));
            candidates(&key)
                .chain(path.into_iter().flat_map(candidates))
                .chain(
                    explorer
                        .then_some("microsoft.windows.explorer")
                        .into_iter()
                        .flat_map(candidates),
                )
                .filter(|&i| pins[i].covers(program))
                .min_by_key(|&i| (pins[i].window_id.is_some(), i))
        }
    }

    /// Prefer the window's own shortcut. A profile without one shares the
    /// program's pin, or the first pin for that file if all are profiles.
    pub fn place(pins: &[Pin], program: &Program) -> Option<usize> {
        if let Some(id) = &program.app_id
            && let Some(place) = pins.iter().position(|pin| pin.identifies(id))
        {
            return Some(place);
        }
        let mut fallback = None;
        for (place, pin) in pins.iter().enumerate() {
            if pin.covers(program) {
                if pin.window_id.is_none() {
                    return Some(place);
                }
                fallback.get_or_insert(place);
            }
        }
        fallback
    }

    /// Whether windows of this program belong to the pin.
    pub fn covers(&self, program: &Program) -> bool {
        let same_id = |id: &str| id.eq_ignore_ascii_case(&program.key);
        if self.window_id.as_deref().is_some_and(same_id) {
            return true;
        }
        let key = self.target.key();
        if same_id(&key) {
            return true;
        }
        let Some(path) = &program.path else {
            return false;
        };
        if let Some(tool) = program.tool()
            && (self.window_id.is_some() || !self.arguments.eq_ignore_ascii_case(tool.name()))
        {
            return false;
        }
        if key.eq_ignore_ascii_case("Microsoft.Windows.Explorer") {
            let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
            return path
                .as_os_str()
                .eq_ignore_ascii_case(PathBuf::from(windows).join("explorer.exe").as_os_str());
        }
        path.to_string_lossy().to_lowercase() == key
    }
}

/// The list in its file. Every change is written at once.
#[derive(Debug)]
pub struct Pins {
    file: PathBuf,
    list: Vec<Pin>,
}

impl Pins {
    pub fn open(home: &Path) -> Pins {
        let file = home.join("pins.json");
        Pins {
            list: store::load(&file).unwrap_or_default(),
            file,
        }
    }

    /// Whether the user never had any pins here. An empty list on the disk is a choice.
    pub fn is_new(&self) -> bool {
        !self.file.exists()
    }

    /// Begins with these.
    pub fn begin_with(&mut self, pins: Vec<Pin>) -> io::Result<()> {
        self.list = pins;
        self.save()
    }

    pub fn list(&self) -> &[Pin] {
        &self.list
    }

    /// Adds the pin at the end. A program can be pinned once.
    pub fn add(&mut self, pin: Pin) -> io::Result<()> {
        if self.list.iter().any(|known| {
            known.target == pin.target
                && known.window_id == pin.window_id
                && known.arguments == pin.arguments
        }) {
            return Ok(());
        }
        self.list.push(pin);
        self.save()
    }

    pub fn remove(&mut self, place: usize) -> io::Result<()> {
        if place < self.list.len() {
            self.list.remove(place);
            self.save()?;
        }
        Ok(())
    }

    /// Moves a pin to another place, the others close up.
    pub fn move_to(&mut self, from: usize, to: usize) -> io::Result<()> {
        if from >= self.list.len() || from == to {
            return Ok(());
        }
        let pin = self.list.remove(from);
        self.list.insert(to.min(self.list.len()), pin);
        self.save()
    }

    fn save(&self) -> io::Result<()> {
        store::save(&self.file, &self.list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::TestFolder;

    fn pin(name: &str) -> Pin {
        let program = Program::new(Some(format!(r"C:\Tools\{name}.exe").into()), None);
        Pin::of(&program, name.into()).unwrap()
    }

    #[test]
    fn sibling_tools_have_their_own_pins_and_launch_arguments() {
        use tsuta_takeover::Tool;
        let program = |tool: Tool| {
            Program::new(
                Some(r"C:\Tools\tsuta-tools.exe".into()),
                Some(tool.app_id().into()),
            )
        };
        let pad = program(Tool::Notepad);
        let tasks = program(Tool::Tasks);
        let pins = [Pin::of(&pad, "Notepad".into()).unwrap()];
        assert_eq!(Pin::place(&pins, &pad), Some(0));
        assert_eq!(Pin::place(&pins, &tasks), None);
        assert_eq!(pins[0].start().arguments, "notepad");
        assert_eq!(Start::of(&tasks).unwrap().arguments, "tasks");
    }

    #[test]
    fn pins_keep_their_order_on_the_disk() {
        let folder = TestFolder::new("pins");
        let mut pins = Pins::open(&folder.0);
        assert!(pins.is_new());
        pins.begin_with(Vec::new()).unwrap();
        assert!(!Pins::open(&folder.0).is_new());
        for name in ["a", "b", "c", "a"] {
            pins.add(pin(name)).unwrap();
        }
        pins.move_to(2, 0).unwrap();
        pins.remove(2).unwrap();
        pins.remove(9).unwrap();
        let names: Vec<_> = Pins::open(&folder.0)
            .list()
            .iter()
            .map(|pin| pin.name.clone())
            .collect();
        assert_eq!(names, ["c", "a"]);
    }

    #[test]
    fn old_explorer_pin_covers_the_system_explorer_only() {
        let pin: Pin = serde_json::from_str(
            r#"{"name":"File Explorer","target":{"App":"Microsoft.Windows.Explorer"}}"#,
        )
        .unwrap();
        let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let explorer = Program::new(Some(PathBuf::from(windows).join("EXPLORER.EXE")), None);
        assert!(pin.covers(&explorer));
        assert!(!pin.covers(&Program::new(Some(r"D:\Tools\explorer.exe".into()), None)));
    }

    #[test]
    fn a_shortcut_can_launch_one_file_and_identify_another() {
        let mut launcher = pin("launcher");
        launcher.window_id = Some("Tools.Editor".into());
        let editor = Program::new(
            Some(r"C:\Tools\app.exe".into()),
            Some("tools.editor".into()),
        );
        assert!(launcher.covers(&editor));
        assert!(!launcher.covers(&Program::new(editor.path, Some("Tools.Other".into()))));
    }

    #[test]
    fn profiles_share_a_file_but_prefer_their_own_pins() {
        let profile = |id: &str| Pin {
            window_id: Some(id.into()),
            arguments: format!("--profile={id}"),
            ..pin("browser")
        };
        let window = |id: &str| Program::new(Some(r"C:\Tools\browser.exe".into()), Some(id.into()));
        let mut pins = vec![profile("First"), pin("browser"), profile("Second")];
        assert_eq!(Pin::place(&pins, &window("SECOND")), Some(2));
        assert_eq!(Pin::place(&pins, &window("First")), Some(0));
        assert_eq!(Pin::place(&pins, &window("Third")), Some(1));
        assert_ne!(pins[0].key(), pins[2].key());
        pins.remove(1);
        assert_eq!(Pin::place(&pins, &window("Third")), Some(0));
        assert_eq!(Pin::place(&pins, &window("Second")), Some(1));
        assert_eq!(
            Pin::place(&pins, &Program::new(Some(r"C:\Other.exe".into()), None)),
            None
        );
    }

    #[test]
    fn batch_lookup_keeps_profile_priority_and_path_checks() {
        let profile = Pin {
            window_id: Some("Profile.A".into()),
            ..pin("browser")
        };
        let explorer = Pin {
            target: Target::App("Microsoft.Windows.Explorer".into()),
            ..pin("explorer")
        };
        let pins = [
            profile,
            pin("browser"),
            pin("Éditor"),
            explorer,
            pin("tsuta-tools"),
        ];
        let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let programs = [
            Program::new(
                Some(r"C:\Tools\browser.exe".into()),
                Some("Profile.B".into()),
            ),
            Program::new(
                Some(r"C:\Tools\browser.exe".into()),
                Some("PROFILE.A".into()),
            ),
            Program::new(Some(r"C:\Tools\éditeur.exe".into()), None),
            Program::new(Some(r"C:\Tools\ÉDITOR.exe".into()), Some("App".into())),
            Program::new(Some(PathBuf::from(windows).join("EXPLORER.EXE")), None),
            Program::new(Some(r"D:\Tools\explorer.exe".into()), None),
            Program::new(
                Some(r"C:\Tools\tsuta-tools.exe".into()),
                Some(tsuta_takeover::Tool::Tasks.app_id().into()),
            ),
            Program::new(None, Some("profile.a".into())),
        ];
        for length in 0..=pins.len() {
            let pins = &pins[..length];
            let lookup = Pin::lookup(pins);
            for program in &programs {
                assert_eq!(lookup(program), Pin::place(pins, program));
            }
        }
    }

    #[test]
    fn a_pin_finds_the_windows_of_its_program() {
        let named = Program::new(Some(r"c:\tools\A.EXE".into()), Some("Tools.A".into()));
        assert!(pin("a").covers(&named));
        assert!(!pin("b").covers(&named));
    }
}
