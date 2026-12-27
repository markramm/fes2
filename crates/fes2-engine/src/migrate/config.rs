//! The parts of `kb.yaml` a migration reads.

use fes2_model::{ErrorCode, FesError, KbSchema};
use std::path::Path;

pub(crate) struct KbMigrateConfig {
    pub(crate) ignore_globs: Vec<String>,
    pub(crate) raw_yaml: Option<String>,
}

pub(crate) fn load_kb_migrate_config(kb_dir: &Path) -> Result<KbMigrateConfig, FesError> {
    let kb_yaml_path = kb_dir.join("kb.yaml");
    if !kb_yaml_path.exists() {
        return Ok(KbMigrateConfig {
            ignore_globs: Vec::new(),
            raw_yaml: None,
        });
    }
    let raw = std::fs::read_to_string(&kb_yaml_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {e}", kb_yaml_path.display()),
        )
    })?;
    match KbSchema::parse_yaml(&raw) {
        Ok(schema) => Ok(KbMigrateConfig {
            ignore_globs: schema.ignore_globs,
            raw_yaml: Some(raw),
        }),
        Err(v2_err) => crate::migrate::schema_synth::parse_v1_kb_migrate_config(&raw, v2_err),
    }
}
