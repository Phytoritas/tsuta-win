//! Live checks on a spare desktop. Run without another copy of Tsuta Win.
//! "choose [window [monitor]] plan zone" takes one-based numbers as shown in the pane.
//! With no window use the last Ask or HoverMaximize, with no monitor the primary one.
//! "fill" takes the same arguments. "off", "on", "state", "undo", "quit" or EOF.

use std::io::BufRead;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tsuta_shell::bars::{Mode, watch_taskbar_if_asked};
use tsuta_shell::snap::{Hit, Snap, SnapChange, plans, zones};
use tsuta_shell::{Event, Options, Rect, Service, Shell, WindowId, monitors};

type Last = Arc<Mutex<Option<(WindowId, isize)>>>;

fn report(last: &Last, change: SnapChange) {
    match change {
        SnapChange::HoverMaximize {
            window,
            monitor,
            button,
        } => {
            *last.lock().unwrap() = Some((window, monitor.handle));
            println!(
                "HoverMaximize window={} monitor={} button={button:?}",
                window.0, monitor.handle
            );
        }
        SnapChange::HoverEnded => println!("HoverEnded"),
        SnapChange::Ask { window, monitor } => {
            *last.lock().unwrap() = Some((window, monitor.handle));
            println!(
                "Ask window={} monitor={} plans={:?}",
                window.0,
                monitor.handle,
                plans(&monitor)
            );
        }
        SnapChange::Drag {
            window,
            monitor,
            at,
            pane,
            target,
            over,
        } => {
            println!(
                "Drag window={} monitor={} at={at:?} pane={pane} target={target:?} over={over:?}",
                window.0, monitor.handle
            );
        }
        SnapChange::DragEnded => println!("DragEnded"),
        SnapChange::Placed {
            window,
            monitor,
            plan,
            zone,
            free,
            occupied,
        } => {
            let free: Vec<_> = free.iter().map(|(i, rect)| (i + 1, rect)).collect();
            println!(
                "Placed window={} monitor={} plan={plan:?} zone={} free={free:?} occupied={occupied:?}",
                window.0,
                monitor.handle,
                zone + 1
            );
        }
    }
}

fn command(snap: &Snap, last: &Last, words: &[&str]) -> Option<()> {
    let (verb, args) = words.split_first()?;
    let number = |s: &str| s.parse::<isize>().ok();
    let index = |s: &str| s.parse::<usize>().ok()?.checked_sub(1);
    let screens = monitors();
    let primary = screens.first()?;
    if *verb == "pane" {
        // A single hit rectangle for testing drag and drop without drawing.
        let [x, y, width, height, plan, zone] = args else {
            return None;
        };
        let rect = Rect::new(
            x.parse().ok()?,
            y.parse().ok()?,
            width.parse().ok()?,
            height.parse().ok()?,
        );
        let plan = *plans(primary).get(index(plan)?)?;
        let hit = Hit {
            plan,
            zone: index(zone)?,
            rect,
        };
        snap.pane(Some(rect), vec![hit]);
        return Some(());
    }
    let (window, screen, plan, zone) = match args {
        [p, z] => {
            let (window, monitor) = (*last.lock().ok()?)?;
            (window, monitor, p, z)
        }
        [w, p, z] => (WindowId(number(w)?), primary.handle, p, z),
        [w, m, p, z] => (WindowId(number(w)?), number(m)?, p, z),
        _ => return None,
    };
    let screen = screens.iter().find(|m| m.handle == screen)?;
    let plan = *plans(screen).get(index(plan)?)?;
    let zone = index(zone)?;
    zones(screen, plan).get(zone)?;
    match *verb {
        "choose" => snap.choose(window, screen.handle, plan, zone),
        "fill" => snap.fill(window, screen.handle, plan, zone),
        _ => return None,
    }
    Some(())
}

fn start(shell: &mut Shell) {
    shell.use_snap(true);
    let end = Instant::now() + Duration::from_secs(3);
    while shell.snap().is_some_and(|snap| !snap.active()) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    println!("Ready active={}", shell.snap().is_some_and(Snap::active));
}

fn main() {
    if watch_taskbar_if_asked() {
        return;
    }
    let last = Last::default();
    let target = last.clone();
    let sink = Arc::new(move |event| match event {
        Event::Snap(change) => report(&target, change),
        Event::Tidy(change) => println!("Tidy {change:?}"),
        Event::Refused { service, error } => println!("Refused {service:?} {:?}", error.code()),
        _ => {}
    });
    let folder = std::env::temp_dir().join("tsuta-shell-snap-example");
    let mut options = Options::default();
    options.bars.mode = Mode::Instead;
    let mut shell = Shell::new(&folder, options, sink);
    shell.start(Service::Keys);
    for m in monitors() {
        println!(
            "Monitor handle={} work={:?} dpi={} plans={:?}",
            m.handle,
            m.work,
            m.dpi,
            plans(&m)
        );
    }
    start(&mut shell);
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let words = line.split_whitespace().collect::<Vec<_>>();
        match words.as_slice() {
            ["quit"] => break,
            ["undo"] => shell.tidy().undo(),
            ["off"] => {
                shell.use_snap(false);
                println!("Off");
            }
            ["on"] => start(&mut shell),
            ["state"] => println!("State active={}", shell.snap().is_some_and(Snap::active)),
            [] => {}
            words => {
                if shell
                    .snap()
                    .and_then(|snap| command(snap, &last, words))
                    .is_none()
                {
                    println!("Rejected");
                }
            }
        }
    }
    shell.use_snap(false);
    shell.stop(Service::Keys);
    println!("Stopped");
}
