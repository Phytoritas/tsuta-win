//! Hosted crash breadcrumbs have to survive the process that wrote them.
//! Do not write titles, user data, command lines or arbitrary panic payloads.
use std::fs::File;
use std::io::Write;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

static LOG: LazyLock<Option<File>> = LazyLock::new(|| {
    if std::env::var_os("TSUTA_SHELL_PROBE").is_none()
        || std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted")
        || std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
    {
        return None;
    }
    let out = std::path::PathBuf::from(std::env::var_os("HOSTED_OUT")?);
    let path = out.join(format!("shell-{}.log", std::process::id()));
    File::options()
        .append(true)
        .create_new(true)
        .open(path)
        .ok()
});

pub(crate) fn note(event: impl std::fmt::Display) {
    if let Some(mut file) = LOG.as_ref() {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let _ = file.write_all(format!("{millis} {event}\n").as_bytes());
    }
}

pub(super) fn start() {
    if LOG.is_none() {
        return;
    }
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let reason = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .unwrap_or("formatted panic");
        if let Some(at) = info.location() {
            let source = at.file().rsplit(['/', '\\']).next().unwrap_or("?");
            note(format_args!("panic {source}:{} {reason}", at.line()));
        } else {
            note(format_args!("panic {reason}"));
        }
        before(info);
    }));
}
