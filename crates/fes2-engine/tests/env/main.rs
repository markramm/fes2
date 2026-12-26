//! The `fes2-engine` integration tests that change environment variables.
//!
//! The environment belongs to the whole process, so these tests have a program of their own, and
//! every test here holds [`env_lock`], including those that only read the environment.

use std::sync::{Mutex, MutexGuard, PoisonError};

#[path = "../common/mod.rs"]
mod common;
#[path = "../m2b4_review_hardening_verify.rs"]
mod m2b4_review_hardening_verify;
#[path = "../m3_5_edge_cases.rs"]
mod m3_5_edge_cases;
#[path = "../m3_5_registry_and_templates.rs"]
mod m3_5_registry_and_templates;
#[path = "../m3_5_stage3_fixes.rs"]
mod m3_5_stage3_fixes;
#[path = "../m3_import_v1.rs"]
mod m3_import_v1;
#[path = "../m3_import_v1_stage3.rs"]
mod m3_import_v1_stage3;
#[path = "../m3_large_corpus_engine.rs"]
mod m3_large_corpus_engine;
#[path = "../m3_large_corpus_stage3.rs"]
mod m3_large_corpus_stage3;
#[path = "../m3_registry_and_link_review_fixes.rs"]
mod m3_registry_and_link_review_fixes;
#[path = "../m3_registry_toml_edit_and_validation.rs"]
mod m3_registry_toml_edit_and_validation;
#[path = "../m3_undolog_and_library_drift.rs"]
mod m3_undolog_and_library_drift;
#[path = "../wave1_1_discover_and_feedback.rs"]
mod wave1_1_discover_and_feedback;

/// Held by every test in this program. A failed test does not make the others fail.
pub(crate) fn env_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}
