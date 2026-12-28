//! The `fes2-engine` integration tests that change environment variables.
//!
//! The environment belongs to the whole process, so these tests have a program of their own, and
//! every test here holds [`env_lock`], including those that only read the environment.

use std::sync::{Mutex, MutexGuard, PoisonError};

#[path = "../common/mod.rs"]
mod common;
#[path = "../discover_and_feedback.rs"]
mod discover_and_feedback;
#[path = "../import_v1.rs"]
mod import_v1;
#[path = "../import_v1_regressions.rs"]
mod import_v1_regressions;
#[path = "../large_corpus_engine.rs"]
mod large_corpus_engine;
#[path = "../large_corpus_regressions.rs"]
mod large_corpus_regressions;
#[path = "../m2b4_review_hardening_verify.rs"]
mod m2b4_review_hardening_verify;
#[path = "../registry_and_link_regressions.rs"]
mod registry_and_link_regressions;
#[path = "../registry_and_templates.rs"]
mod registry_and_templates;
#[path = "../registry_and_templates_edge_cases.rs"]
mod registry_and_templates_edge_cases;
#[path = "../registry_regressions.rs"]
mod registry_regressions;
#[path = "../registry_toml_edit_and_validation.rs"]
mod registry_toml_edit_and_validation;
#[path = "../undolog_and_library_drift.rs"]
mod undolog_and_library_drift;

/// Held by every test in this program. A failed test does not make the others fail.
pub(crate) fn env_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}
