//! Search index and Korean query reading of Tsuta Win.
//!
//! [`Finder`] keeps an index of files, folders and programs up to date and answers lines. What a line
//! means is read by [`Reader`], which needs neither the index nor the disk.

mod apps;
mod below;
mod civil;
mod column;
mod commands;
mod contents;
mod crew;
mod disk;
mod finder;
mod folders;
mod follow;
mod index;
mod inside;
mod journal;
mod keeper;
mod keys;
mod kind;
mod ledger;
mod line;
mod matching;
mod mft;
mod owed;
mod pipe;
#[cfg(test)]
mod pressure;
mod profiles;
mod recent;
mod saved;
mod scan;
mod search;
mod sieve;
mod source;
mod sum;
pub mod tables;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
mod units;
mod visibility;
mod watch;
mod when;

pub use apps::Apps;
pub use below::below;
pub use civil::{Date, Moment};
pub use commands::{Called, CommandId, Commands};
pub use contents::{Contents, set_contents};
pub use disk::Rules;
pub use finder::{Answer, Ask, Event, Finder, State, local_now};
pub use folders::Folders;
pub use index::Memory;
pub use kind::{Kind, Kinds};
pub use line::{Appointment, Counted, Files, Line, Note, Part, Reader, Reading, Topic, What};
pub use search::Hit;
pub use source::{
    App, BuildHold, Delivery, Desk, Details, Listing, Root, Source, hold_first_build,
};
pub use sum::{Number, Sum};
pub use units::Converted;
