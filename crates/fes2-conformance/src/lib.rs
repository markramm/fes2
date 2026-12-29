#![doc = include_str!("../README.md")]
#![warn(missing_docs)]

mod adapter;
mod command;
mod compare;
mod error;
mod fixture;
mod gaps;
mod jcs;
mod json;
mod json_read;
mod ledger;
mod lists;
mod pin;
mod process;
mod rebuild;
mod report;
mod run;
mod suite;
mod vectors;
mod workspace;

pub use adapter::{Adapter, AdapterError, KbCopy};
pub use command::CommandAdapter;
pub use error::Error;
pub use gaps::KnownGaps;
pub use json::{Json, JsonError, Object};
pub use report::{CaseResult, Report, Verdict};
pub use run::{run, Level, Options};
pub use suite::Suite;
