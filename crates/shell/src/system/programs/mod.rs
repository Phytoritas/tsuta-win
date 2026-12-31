//! The programs behind the rings. A process number is reusable, so a command always
//! carries the creation time as well, and the worker checks both on the same handle.
mod graphics;
mod sample;
mod stop;
pub use sample::Running;
pub use stop::close;

use crate::windows::{List, Pin, Program};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Id {
    pub pid: u32,
    pub started: u64,
}

/// Shares of the whole machine, on the same 0..1 scale as the bar. Working set in bytes.
#[derive(Clone, Debug, Default)]
pub struct Usage {
    pub cpu: Option<f32>,
    pub memory: Option<u64>,
    pub gpu: Option<f32>,
}

#[derive(Clone, Debug)]
pub struct Member {
    pub id: Id,
    pub image: Arc<str>,
    pub usage: Usage,
    pub protected: bool,
}

#[derive(Clone, Debug)]
pub struct Group {
    pub program: Arc<Program>,
    pub members: Vec<Member>,
    pub usage: Usage,
}

impl Group {
    pub fn protected(&self) -> bool {
        self.members.iter().any(|m| m.protected)
    }
}

struct Reading {
    program: Arc<Program>,
    member: Member,
    /// Running time on each busy engine by card and engine name.
    engines: Vec<(String, f32)>,
}

#[derive(Default)]
struct Bar {
    owners: HashMap<u32, Arc<Program>>,
    files: HashMap<String, Option<Arc<Program>>>,
}

impl Bar {
    fn new(list: &List, pins: &[Pin]) -> Self {
        let mut bar = Bar::default();
        let pinned_at = Pin::lookup(pins);
        for entry in &list.entries {
            let mut program = (*entry.program).clone();
            if let Some(place) = pinned_at(&program) {
                program.key = pins[place].key();
            }
            let program = Arc::new(program);
            bar.owners.insert(entry.process, program.clone());
            // A helper can report either the app ID or just the executable.
            // Inherit the window key only for an unambiguous profile.
            let path = program
                .path
                .as_ref()
                .map(|p| p.to_string_lossy().to_lowercase());
            for key in path.into_iter().chain(program.app_id.clone()) {
                bar.files
                    .entry(key)
                    .and_modify(|p| {
                        if p.as_ref().is_some_and(|p| p.key != program.key) {
                            *p = None;
                        }
                    })
                    .or_insert_with(|| Some(program.clone()));
            }
        }
        bar
    }

    fn grouped(&self, mut readings: Vec<Reading>) -> Vec<Group> {
        let mut groups = HashMap::new();
        for reading in &mut readings {
            let Reading {
                program,
                member,
                engines,
            } = reading;
            let program = self
                .owners
                .get(&member.id.pid)
                .filter(|p| p.path == program.path)
                .or_else(|| self.files.get(&program.key)?.as_ref())
                .unwrap_or(program);
            let (group, by_engine) = groups.entry(program.key.as_str()).or_insert_with(|| {
                (
                    Group {
                        program: program.clone(),
                        members: vec![],
                        usage: Usage::default(),
                    },
                    HashMap::<String, f32>::new(),
                )
            });
            if let Some(memory) = member.usage.memory {
                *group.usage.memory.get_or_insert(0) += memory;
            }
            if let Some(cpu) = member.usage.cpu {
                group.usage.cpu = Some((group.usage.cpu.unwrap_or_default() + cpu).min(1.));
            }
            if member.usage.gpu.is_some() {
                group.usage.gpu.get_or_insert(0.);
            }
            for (engine, share) in engines.drain(..) {
                let total = by_engine.entry(engine).or_default();
                *total += share;
                group.usage.gpu = Some(group.usage.gpu.unwrap_or_default().max(*total).min(1.));
            }
            group.members.push(member.clone());
        }
        groups
            .into_values()
            .map(|(mut group, _)| {
                group.members.sort_unstable_by_key(|m| m.id.pid);
                group
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Run alone to measure one core with both the program list and the bar meter active"]
    fn measure_programs() {
        use crate::system::load::Load;
        use crate::windows::Process;
        use std::sync::mpsc::channel;
        use std::time::{Duration, Instant};
        let load = Load::new(Arc::new(|_| {}));
        let _watch = load.watch().unwrap();
        let (tell, receive) = channel();
        let running = Running::watch(&List::default(), &[], move |groups| {
            let _ = tell.send(groups);
        })
        .unwrap();
        let read = || {
            receive
                .recv_timeout(Duration::from_secs(8))
                .unwrap()
                .unwrap()
        };
        for _ in 0..4 {
            assert!(!read().is_empty());
        }
        let this = Process::open(std::process::id()).unwrap();
        let ticks = || this.times().unwrap().2;
        let now = Instant::now();
        let start = ticks();
        let mut gpu = 0;
        let mut visible = 0;
        let mut count = 0;
        for _ in 0..30 {
            let mut groups = read();
            groups.sort_unstable_by(|a, b| b.usage.cpu.partial_cmp(&a.usage.cpu).unwrap());
            let pids: Vec<_> = groups
                .iter()
                .take(15)
                .flat_map(|g| &g.members)
                .map(|m| m.id.pid)
                .collect();
            visible += pids.len();
            running.visible(pids);
            gpu += usize::from(groups.iter().any(|g| g.usage.gpu.is_some()));
            count += groups.iter().map(|g| g.members.len()).sum::<usize>();
        }
        let used = (ticks() - start) as f64 / 1e7;
        let seconds = now.elapsed().as_secs_f64();
        eprintln!(
            "{} processes, {} visible, GPU {gpu}/30, {used:.4} CPU seconds in {seconds:.2}s, {:.3}% of one core",
            count / 30,
            visible / 30,
            100. * used / seconds
        );
    }

    #[test]
    fn helpers_share_the_bar_identity_and_a_gpu_engine_but_other_folders_do_not() {
        let mut bar = Bar::default();
        let app = Arc::new(Program::new(
            Some(r"C:\A\one.exe".into()),
            Some("A.One".into()),
        ));
        bar.files.insert(r"c:\a\one.exe".into(), Some(app.clone()));
        let reading = |pid, folder, engine: &str| Reading {
            program: Arc::new(Program::new(
                Some(format!(r"C:\{folder}\one.exe").into()),
                None,
            )),
            member: Member {
                id: Id { pid, started: 1 },
                image: "one.exe".into(),
                protected: false,
                usage: Usage {
                    cpu: Some(0.1),
                    memory: Some(10),
                    gpu: Some(0.25),
                },
            },
            engines: vec![(engine.into(), 0.25)],
        };
        let groups = bar.grouped(vec![
            reading(20, "A", "x"),
            reading(13, "A", "x"),
            reading(7, "A", "y"),
            reading(9, "B", "x"),
        ]);
        assert_eq!(groups.len(), 2);
        let one = groups.iter().find(|g| g.program.key == app.key).unwrap();
        assert_eq!(one.members[0].id.pid, 7);
        assert_eq!(one.usage.memory, Some(30));
        assert_eq!(one.usage.cpu, Some(0.3));
        assert_eq!(one.usage.gpu, Some(0.5));
    }
}
