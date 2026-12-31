//! Every integration test of `fes2-patch`, built as one program to save link time and disk.
//!
//! Declare each new file under `tests/` here. `scripts/check-code-health` fails if one is missing.

#[path = "../append_section_hr.rs"]
mod append_section_hr;
#[path = "../patch_oracle.rs"]
mod patch_oracle;
#[path = "../patcher_block_yaml.rs"]
mod patcher_block_yaml;
#[path = "../patcher_edge_cases.rs"]
mod patcher_edge_cases;
#[path = "../patcher_hardening.rs"]
mod patcher_hardening;
#[path = "../patcher_key_line_comments.rs"]
mod patcher_key_line_comments;
#[path = "../patcher_regressions.rs"]
mod patcher_regressions;
#[path = "../pyrite_write_value_hash_parity.rs"]
mod pyrite_write_value_hash_parity;
#[path = "../qualify_wikilinks.rs"]
mod qualify_wikilinks;
#[path = "../replace_body_proptest.rs"]
mod replace_body_proptest;
