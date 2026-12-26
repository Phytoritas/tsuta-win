//! The host supplies a reader so that PDF and Office filters stay in the
//! same isolated process as Trellis previews, never in the shell or service.

use std::{path::Path, sync::OnceLock};

pub trait Contents {
    /// A case-insensitive phrase. Stop as soon as the user asks another question.
    fn contains(&mut self, path: &Path, phrase: &str, current: &dyn Fn() -> bool) -> bool;
}

pub(crate) static READER: OnceLock<fn() -> Box<dyn Contents>> = OnceLock::new();

/// Install a factory for the application's document reader. Safe to repeat.
pub fn set_contents(make: fn() -> Box<dyn Contents>) {
    let _ = READER.set(make);
}
