//! Write side of Trellis. See [api] for the contract.
pub mod api;
pub mod archive;
pub mod desktop;
pub mod locks;
pub mod naming;
pub mod window;

mod attributes;
mod clipboard;
mod copy;
mod data;
mod drop_target;
mod engine;
mod fresh;
mod journal;
mod line;
mod menu;
mod native;
mod operations;
mod recycle;
mod rename;
mod selection;
mod shell;
mod texts;
mod transfer;
mod undo;

pub use attributes::{InternetMark, internet_mark, unblock};
pub use engine::Actions;

/// At process exit, stop new file operations and wait for running shell
/// operations, opens, and process references held by menu commands.
pub fn wait_for_shell() {
    recycle::wait_for_shell();
}

// windows::implement resolves generated bindings via this absolute name.
extern crate self as windows_core;
use windows::core::*;

#[cfg(test)]
mod tests;
