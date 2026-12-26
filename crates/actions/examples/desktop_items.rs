//! Count menu rows on a disposable desktop. No paths, captions or verbs are logged.
use trellis_actions::desktop::{self, Entry, Request};

fn main() {
    if desktop::serve() {
        return;
    }
    let now = std::time::Instant::now();
    let request = Request {
        paths: std::env::args_os().skip(1).map(Into::into).collect(),
        ..Request::default()
    };
    let Ok(menu) = desktop::read(&request) else {
        eprintln!("No list after {:?}", now.elapsed());
        std::process::exit(1);
    };
    println!("Read {} rows in {:?}", menu.items.len(), now.elapsed());
    counts(&menu.items);
    for row in &menu.items {
        if !row.children.is_empty() {
            counts(&row.children);
        }
    }
}
fn counts(rows: &[Entry]) {
    let count = |f: fn(&Entry) -> bool| rows.iter().filter(|row| f(row)).count();
    println!(
        "rows={} submenus={} enabled={} checked={} icons={} verbs={} standard={} new={} folder={} shortcut={}",
        rows.len(),
        count(|row| !row.children.is_empty()),
        count(|row| row.enabled),
        count(|row| row.checked),
        count(|row| row.icon.is_some()),
        count(|row| !row.verb.is_empty()),
        count(|row| row.standard().is_some()),
        count(|row| row.standard() == Some("new")),
        count(|row| row.standard() == Some("newfolder")),
        count(|row| row.standard() == Some("newlink"))
    );
}
