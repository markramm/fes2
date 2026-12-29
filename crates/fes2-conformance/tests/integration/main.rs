//! Every integration test of `fes2-conformance`, built as one program to save link time and disk.
//!
//! Declare each new file under `tests/` here. `scripts/check-code-health` fails if one is missing.
#![allow(clippy::expect_used, clippy::panic, clippy::wildcard_enum_match_arm)]

#[path = "../support/mod.rs"]
mod support;

#[path = "../command_adapter.rs"]
mod command_adapter;
#[path = "../command_line.rs"]
mod command_line;
#[path = "../known_gaps.rs"]
mod known_gaps;
#[path = "../parity.rs"]
mod parity;
#[path = "../pins.rs"]
mod pins;
#[path = "../reads.rs"]
mod reads;
#[path = "../suite_files.rs"]
mod suite_files;
