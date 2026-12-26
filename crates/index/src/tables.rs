//! Read-only file table service for the owner of the scheduled task.

use std::io;

/// Runs the file table reader until the task is stopped.
pub fn serve(_owner_sid: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
