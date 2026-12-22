//! Every integration test of `fes2-protocols`, built as one program to save link time and disk.
//!
//! Declare each new file under `tests/` here. `scripts/check-code-health` fails if one is missing.

#[path = "../connective_projections.rs"]
mod connective_projections;
#[path = "../protocol_projections.rs"]
mod protocol_projections;
