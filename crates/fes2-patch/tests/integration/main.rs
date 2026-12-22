//! Every integration test of `fes2-patch`, built as one program to save link time and disk.
//!
//! Declare each new file under `tests/` here. `scripts/check-code-health` fails if one is missing.

#[path = "../append_section_hr.rs"]
mod append_section_hr;
#[path = "../m3_patcher_edge_cases.rs"]
mod m3_patcher_edge_cases;
#[path = "../m3_patcher_hardening.rs"]
mod m3_patcher_hardening;
#[path = "../m3_patcher_stage3.rs"]
mod m3_patcher_stage3;
#[path = "../patch_oracle.rs"]
mod patch_oracle;
#[path = "../pyrite_write_value_hash_parity.rs"]
mod pyrite_write_value_hash_parity;
#[path = "../qualify_wikilinks.rs"]
mod qualify_wikilinks;
#[path = "../replace_body_proptest.rs"]
mod replace_body_proptest;
#[path = "../wave_d_patcher_block_yaml.rs"]
mod wave_d_patcher_block_yaml;
