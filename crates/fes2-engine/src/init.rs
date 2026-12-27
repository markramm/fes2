//! `fes init`: create a KB directory with a starter `kb.yaml` and the ignore rules FeS2 needs.

use crate::files::atomic::atomic_write_str;
use crate::undo_log::UndoLog;
use fes2_model::{
    render_init_kb_yaml, EntryId, ErrorCode, FesError, InitOutcome, InitRequest, KbSchema,
};
use std::path::{Path, PathBuf};

pub fn exec_init(req: &InitRequest) -> Result<InitOutcome, FesError> {
    let mut undo = UndoLog::new();
    match exec_init_tracked(req, &mut undo) {
        Ok(outcome) => {
            undo.commit();
            Ok(outcome)
        }
        Err(err) => Err(undo.attach_rollback_to_error(err)),
    }
}

fn exec_init_tracked(req: &InitRequest, undo: &mut UndoLog) -> Result<InitOutcome, FesError> {
    undo.create_dir_all_tracked(&req.dir)?;
    let kb_yaml_path = req.dir.join("kb.yaml");
    if kb_yaml_path.exists() {
        return Err(FesError::new(
            ErrorCode::DuplicateId,
            format!("'{}' already exists", kb_yaml_path.display()),
        ));
    }
    let canon_dir = std::fs::canonicalize(&req.dir).unwrap_or_else(|_| req.dir.clone());
    let inferred_name = req.name.clone().unwrap_or_else(|| {
        canon_dir
            .file_name()
            .and_then(|n| n.to_str())
            .map(EntryId::slugify)
            .unwrap_or_else(|| "kb".to_owned())
    });
    let yaml = render_init_kb_yaml(&inferred_name, req.template);
    let schema = KbSchema::parse_yaml(&yaml)?;
    undo.write_file_atomic(&kb_yaml_path, yaml.as_bytes())?;
    undo.create_dir_all_tracked(&req.dir.join(".kb").join("meta"))?;
    ensure_kb_gitignore_entries_tracked(&req.dir, undo)?;
    Ok(InitOutcome {
        library: format!("local-{inferred_name}"),
        kb: inferred_name,
        path: canon_dir.join("kb.yaml").to_string_lossy().into_owned(),
        template: req.template,
        types: schema.types.keys().cloned().collect(),
    })
}

const KB_GITIGNORE_ENTRIES: [&str; 5] = [
    ".kb/.write.lock",
    ".kb/.tmp/",
    ".kb/.pending-delete/",
    ".fes2-tmp-*",
    ".fes2-asset-tmp-*",
];

/// Ensures standard FeS2 lock/temp/journal ignore patterns exist in `<kb_dir>/.gitignore`.
pub fn ensure_kb_gitignore_entries(kb_dir: &Path) -> Result<(), FesError> {
    if let Some((gitignore_path, updated)) = build_updated_gitignore(kb_dir)? {
        atomic_write_str(&gitignore_path, &updated)?;
    }
    Ok(())
}

pub(crate) fn ensure_kb_gitignore_entries_tracked(
    kb_dir: &Path,
    undo: &mut UndoLog,
) -> Result<(), FesError> {
    if let Some((gitignore_path, updated)) = build_updated_gitignore(kb_dir)? {
        undo.write_file_atomic(&gitignore_path, updated.as_bytes())?;
    }
    Ok(())
}

fn build_updated_gitignore(kb_dir: &Path) -> Result<Option<(PathBuf, String)>, FesError> {
    let gitignore_path = kb_dir.join(".gitignore");
    let existing = match std::fs::symlink_metadata(&gitignore_path) {
        Ok(meta) => {
            if !meta.is_file() {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!("expected regular file at '{}'", gitignore_path.display()),
                ));
            }
            std::fs::read_to_string(&gitignore_path).map_err(|e| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed reading '{}': {e}", gitignore_path.display()),
                )
            })?
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => {
            return Err(FesError::new(
                ErrorCode::IoError,
                format!("failed inspecting '{}': {err}", gitignore_path.display()),
            ));
        }
    };
    let mut updated = existing.clone();
    let mut changed = false;
    for entry in KB_GITIGNORE_ENTRIES {
        let already_present = updated
            .lines()
            .any(|line| line.trim() == entry || line.trim().trim_start_matches('/') == entry);
        if already_present {
            continue;
        }
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated.push_str(entry);
        updated.push('\n');
        changed = true;
    }
    Ok(changed.then_some((gitignore_path, updated)))
}
