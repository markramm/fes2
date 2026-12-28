//! Resolves the file that `fes edit` opens in the user's editor. A symlink, a file that is not a
//! regular file, or a path that resolves outside the KB root is refused.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::read::locate_entry;
use crate::undo_log::{blake3_hex, read_regular_file_nofollow};
use crate::write::paths::resolve_contained_md_path;
use fes2_index::SqliteIndex;
use fes2_model::{Capability, ErrorCode, FesError};
use std::path::{Path, PathBuf};

/// Resolved target metadata for launching `$VISUAL` / `$EDITOR` safely on a KB entry file.
#[derive(Debug, Clone)]
pub struct EditableEntryInfo {
    pub library: String,
    pub kb: String,
    pub id: String,
    pub entry_ref: String,
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub content_hash: String,
}

pub(crate) fn resolve_editable_entry_in_session(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    kb: Option<&str>,
    id: &str,
) -> Result<EditableEntryInfo, FesError> {
    let (handle, clean_id, rel_path) = locate_entry(scoped, index, kb, id, Capability::Write)?;
    if handle.is_read_only() {
        return Err(FesError::new(
            ErrorCode::PermissionDenied,
            format!(
                "knowledge base '{}' is read-only; cannot edit",
                handle.name()
            ),
        ));
    }
    let abs_path = validate_editable_path_for_handle(handle, &rel_path)?;
    let raw_bytes = read_regular_file_nofollow(&abs_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{rel_path}': {e}"),
        )
    })?;
    let content_hash = blake3_hex(&raw_bytes);
    Ok(EditableEntryInfo {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id.clone(),
        entry_ref: format!("{}:{clean_id}", handle.name()),
        rel_path,
        abs_path,
        content_hash,
    })
}

pub(crate) fn validate_editable_path_for_handle(
    handle: &KbHandle,
    rel_path: &str,
) -> Result<PathBuf, FesError> {
    let abs_path = resolve_contained_md_path(handle, rel_path, "edit")?;
    ensure_regular_contained_file(handle.root_dir(), &abs_path, rel_path)?;
    Ok(abs_path)
}

fn ensure_regular_contained_file(
    kb_root: &Path,
    abs_path: &Path,
    rel_path: &str,
) -> Result<(), FesError> {
    let meta = std::fs::symlink_metadata(abs_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed inspecting '{rel_path}': {e}"),
        )
    })?;
    if meta.file_type().is_symlink() {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("refusing to edit symlink '{rel_path}'"),
        ));
    }
    if !meta.file_type().is_file() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("refusing to edit non-regular file '{rel_path}'"),
        ));
    }
    let canon_root = std::fs::canonicalize(kb_root)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let canon_file = std::fs::canonicalize(abs_path)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    if !canon_file.starts_with(&canon_root) {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("refusing to edit '{rel_path}': resolves outside KB root"),
        ));
    }
    Ok(())
}
