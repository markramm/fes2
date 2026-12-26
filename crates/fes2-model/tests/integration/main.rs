//! Every integration test of `fes2-model`, built as one program to save link time and disk.
//!
//! Declare each new file under `tests/` here. `scripts/check-code-health` fails if one is missing.

#[path = "../m2b3_graph_model.rs"]
mod m2b3_graph_model;
#[path = "../pyrite_conformance_vectors.rs"]
mod pyrite_conformance_vectors;
#[path = "../pyrite_meta_ledger_vectors.rs"]
mod pyrite_meta_ledger_vectors;
#[path = "../request_unknown_fields.rs"]
mod request_unknown_fields;
#[path = "../schema_claimable_validation.rs"]
mod schema_claimable_validation;
#[path = "../where_clause_tests.rs"]
mod where_clause_tests;
