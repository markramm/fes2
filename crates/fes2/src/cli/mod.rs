//! The `fes` command line: argument definitions, their conversion to engine requests, and the
//! commands that run outside the engine (`demo`, `status`, `pulse`, `adopt`, completions).

pub(crate) mod adopt;
pub(crate) mod adopt_scan;
pub mod args;
pub mod artifact_args;
pub(crate) mod batch;
pub(crate) mod clap_error;
pub mod completions;
pub(crate) mod completions_scripts;
pub(crate) mod confirm;
pub mod convert;
pub mod demo;
pub(crate) mod directory;
pub mod edit;
pub mod help_guides;
pub mod help_layout;
pub(crate) mod help_topics;
pub(crate) mod library_drift;
pub mod meta_args;
pub(crate) mod meta_convert;
pub(crate) mod meta_merge;
pub mod pulse;
pub(crate) mod pulse_render;
pub mod query_args;
pub(crate) mod query_batch;
pub(crate) mod query_convert;
pub(crate) mod queue_actions;
pub mod queue_args;
pub(crate) mod registry;
pub(crate) mod schema_export;
pub mod serve_args;
pub mod status;
pub(crate) mod status_render;
pub(crate) mod timeline_parse;
pub mod version;
pub(crate) mod write_convert;
