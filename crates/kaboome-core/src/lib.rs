//! Kaboome core: model, iCalendar, crypto, scheduler and the local folder.
//! Architecture and decisions: ARCHITECTURE.md in the repository root.

#[macro_use]
pub mod i18n;

pub mod accounts;
pub mod checklist;
pub mod crypto;
pub mod diff;
pub mod goal;
pub mod google;
pub mod group;
pub mod history;
pub mod ics;
pub mod keystore;
pub mod merge;
pub mod meeting;
mod migrate;
pub mod model;
pub mod people;
pub mod recur;
pub mod reminders;
pub mod schedule;
pub mod settings;
pub mod standing;
pub mod suggest;
pub mod sync;
pub mod undo;
pub mod vault;
pub mod work;
