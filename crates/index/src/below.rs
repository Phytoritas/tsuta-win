//! Search below a folder in the running Finder.

use std::{
    io,
    path::{Path, PathBuf},
};

/// Returns the number of folders examined. Fall back to a walk on error.
/// A broken connection can leave partial results. Do not show them twice.
pub fn below(
    _root: &Path,
    _text: &str,
    _show_hidden: bool,
    _current: impl Fn() -> bool,
    _report: impl FnMut(Vec<PathBuf>),
) -> io::Result<u64> {
    Err(io::ErrorKind::NotConnected.into())
}
