//! Topics: what people can be asked about, and who answers what.
//!
//! A topic is a list of answers. Somebody who is asked says the first answer
//! whose conditions hold, so more special answers stand above general ones.
//! Conditions and effects are the expressions of `limb_gameplay`, the same as
//! in dialogue graphs.
//!
//! The crate knows nothing about windows. [`files`] reads and writes a
//! project, [`Library`] and [`Conversation`] run a talk, [`check()`] finds
//! mistakes, [`History`] undoes edits.

mod catalog;
mod check;
mod condition;
mod conversation;
mod effect;
pub mod files;
pub mod fluent;
mod history;
mod keys;
mod link;
mod quests;
mod simulation;
mod text;
mod topics;

pub use catalog::{Catalog, Person};
pub use check::{Problem, Severity, check, worst};
pub use condition::{Compare, OneOf, Row, Subject, quoted};
pub use conversation::{Conversation, Host, Library, Line, Wanted, could_say};
pub use effect::{Assign, EffectRow, status_name};
pub use history::{History, Place};
pub use keys::Keys;
pub use link::{Link, Linker};
pub use simulation::Simulation;
pub use text::Text;
pub use topics::{
    Answer, Choice, GREETING, IdError, Kind, MoveTo, Quest, Speakers, Target, Then, Topic, Topics,
    slug, valid_id,
};
