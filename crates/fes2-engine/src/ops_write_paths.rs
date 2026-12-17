use crate::library::KbHandle;
use fes2_model::{EntryId, ErrorCode, FesError};
use fes2_patch::parse_entry_lenient;
use std::path::{Component, Path, PathBuf};

pub(crate) fn resolve_contained_md_path(
    handle: &KbHandle,
    raw_rel: &str,
    label: &str,
) -> Result<PathBuf, FesError> {
    let has_drive = raw_rel.len() >= 2
        && raw_rel.as_bytes()[0].is_ascii_alphabetic()
        && raw_rel.as_bytes()[1] == b':';
    let rel_path = Path::new(raw_rel);
    if raw_rel.is_empty()
        || raw_rel.contains('\0')
        || raw_rel.contains('\\')
        || has_drive
        || rel_path.is_absolute()
        || !raw_rel.ends_with(".md")
        || raw_rel
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        || rel_path.components().next().is_none()
        || !rel_path
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("{label} path must be a relative '.md' path inside the KB"),
        ));
    }

    let canon_root = std::fs::canonicalize(handle.root_dir())
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let joined = handle.root_dir().join(rel_path);
    if let Ok(meta) = std::fs::symlink_metadata(&joined) {
        if meta.file_type().is_symlink() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("{label} path '{raw_rel}' escapes KB root via symlink"),
            ));
        }
    }
    let mut existing_ancestor = joined.parent();
    while let Some(anc) = existing_ancestor {
        if std::fs::symlink_metadata(anc).is_ok() {
            let canon_anc = std::fs::canonicalize(anc).map_err(|_| {
                FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("{label} path '{raw_rel}' escapes KB root via symlink"),
                )
            })?;
            if !canon_anc.starts_with(&canon_root) {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("{label} path '{raw_rel}' escapes KB root via symlink"),
                ));
            }
            break;
        }
        existing_ancestor = anc.parent();
    }
    Ok(joined)
}

pub(crate) fn ensure_contained_parent_dir(
    handle: &KbHandle,
    target_abs: &Path,
    label: &str,
) -> Result<(), FesError> {
    let Some(parent) = target_abs.parent() else {
        return Ok(());
    };
    std::fs::create_dir_all(parent)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let canon_root = std::fs::canonicalize(handle.root_dir())
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let canon_parent = std::fs::canonicalize(parent)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    if !canon_parent.starts_with(&canon_root) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("{label} path resolves outside KB root"),
        ));
    }
    Ok(())
}

pub(crate) fn validate_move_destination(
    handle: &KbHandle,
    clean_id: &str,
    source_raw: &str,
    raw_dest: &str,
) -> Result<PathBuf, FesError> {
    let joined = resolve_contained_md_path(handle, raw_dest, "destination")?;

    if let Ok(parsed) = parse_entry_lenient(source_raw, clean_id) {
        let entry_type = parsed
            .fields
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("note");
        if let Some(tspec) = handle.schema().types.get(entry_type) {
            if tspec.enforce_path {
                if let Some(def_path) = &tspec.default_path {
                    let expected_prefix = def_path.split('{').next().unwrap_or("");
                    let normalized_dest = raw_dest.replace('\\', "/");
                    if !expected_prefix.is_empty() && !normalized_dest.starts_with(expected_prefix)
                    {
                        return Err(FesError::new(
                            ErrorCode::SchemaMismatch,
                            format!(
                                "cannot move '{clean_id}' (type '{entry_type}', enforce_path=true) outside '{expected_prefix}'"
                            ),
                        ));
                    }
                }
            }
        }
    }
    Ok(joined)
}

pub(crate) fn archive_stale_meta_ledger(
    handle: &KbHandle,
    eid: &EntryId,
) -> Result<Option<(PathBuf, PathBuf)>, FesError> {
    let meta_dir = handle.root_dir().join(".kb").join("meta");
    let encoded_name = eid.encoded_meta_filename();
    let meta_path = meta_dir.join(&encoded_name);
    let Ok(meta) = std::fs::symlink_metadata(&meta_path) else {
        return Ok(None);
    };
    if meta.file_type().is_symlink() {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!(
                "refusing symlinked meta ledger '{}' when creating '{}'",
                meta_path.display(),
                eid.as_str()
            ),
        ));
    }
    if !meta.is_file() {
        return Ok(None);
    }
    let archive_dir = meta_dir.join(".archive");
    if let Ok(arch_meta) = std::fs::symlink_metadata(&archive_dir) {
        if arch_meta.file_type().is_symlink() {
            return Err(FesError::new(
                ErrorCode::OutsideKbRoot,
                format!(
                    "refusing symlinked meta archive directory '{}'",
                    archive_dir.display()
                ),
            ));
        }
    }
    std::fs::create_dir_all(&archive_dir)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let stem = encoded_name.strip_suffix(".jsonl").unwrap_or(&encoded_name);
    let ts_ms = chrono::Utc::now().timestamp_millis();
    let mut seq = 0u32;
    let archive_path = loop {
        let fname = if seq == 0 {
            format!("{stem}-{ts_ms}.jsonl")
        } else {
            format!("{stem}-{ts_ms}-{seq}.jsonl")
        };
        let cand = archive_dir.join(fname);
        if std::fs::symlink_metadata(&cand).is_err() {
            break cand;
        }
        seq = seq.saturating_add(1);
    };
    std::fs::rename(&meta_path, &archive_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!(
                "failed archiving prior meta ledger '{}' to '{}': {e}",
                meta_path.display(),
                archive_path.display()
            ),
        )
    })?;
    Ok(Some((meta_path, archive_path)))
}
