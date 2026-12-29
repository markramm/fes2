//! Path checks for writes: an entry file or a `.kb/meta/` file must be a real file inside the KB
//! root, never reached through a symlink, and an entry may not be a `README.md`.

use crate::library::cache::io_entry_read_error;
use crate::library::KbHandle;
use fes2_index::stored_case_variant;
use fes2_model::{EntryId, ErrorCode, FesError};
use fes2_patch::parse_entry_lenient;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read};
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

/// Refuses to place an entry in a `README.md`, which every read skips (ADR-0055 §2).
pub(crate) fn ensure_entry_file_name(raw_rel: &str, label: &str) -> Result<(), FesError> {
    if !fes2_model::glob::is_readme_path(raw_rel) {
        return Ok(());
    }
    Err(FesError::new(
        ErrorCode::InvalidArgument,
        format!("{label} path '{raw_rel}' is a README, which is never read as an entry"),
    )
    .with_suggestion("Choose an id or path whose file name is not 'README.md'."))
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
    cleanup_stale_tmp_files_in_dir(parent);
    Ok(())
}

/// Best-effort cleanup of stale `.fes2-tmp-*` files left behind in `dir` after a hard kill.
/// Callers must hold `KbWriteLock` so no live atomic write in this KB is active.
pub(crate) fn cleanup_stale_tmp_files_in_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with(".fes2-tmp-") && !name_str.starts_with(".fes2-asset-tmp-") {
            continue;
        }
        let path = entry.path();
        if std::fs::symlink_metadata(&path)
            .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_file())
        {
            let _ = std::fs::remove_file(&path);
        }
    }
}

pub(crate) use fes2_model::safe_fs::{apply_nofollow, is_symlink_loop_io_error};

fn map_meta_io_error(path: &Path, err: &std::io::Error) -> FesError {
    if is_symlink_loop_io_error(err) {
        return FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("refusing symlinked meta ledger '{}'", path.display()),
        );
    }
    io_entry_read_error(path, err)
}

fn ensure_real_dir_contained(
    canon_root: &Path,
    dir: &Path,
    create_if_missing: bool,
) -> Result<bool, FesError> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("refusing symlinked meta directory '{}'", dir.display()),
                ));
            }
            if !meta.is_dir() {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!("expected directory at '{}'", dir.display()),
                ));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            if !create_if_missing {
                return Ok(false);
            }
            if let Err(create_err) = std::fs::create_dir(dir) {
                if create_err.kind() != ErrorKind::AlreadyExists {
                    return Err(map_meta_io_error(dir, &create_err));
                }
            }
            let meta = std::fs::symlink_metadata(dir).map_err(|e| map_meta_io_error(dir, &e))?;
            if meta.file_type().is_symlink() {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("refusing symlinked meta directory '{}'", dir.display()),
                ));
            }
            if !meta.is_dir() {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!("expected directory at '{}'", dir.display()),
                ));
            }
        }
        Err(err) => return Err(map_meta_io_error(dir, &err)),
    }
    let canon_dir = std::fs::canonicalize(dir).map_err(|_| {
        FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("meta directory '{}' escapes KB root", dir.display()),
        )
    })?;
    if !canon_dir.starts_with(canon_root) {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!(
                "meta directory '{}' resolves outside KB root",
                dir.display()
            ),
        ));
    }
    Ok(true)
}

fn validate_contained_meta_dir(
    handle: &KbHandle,
    create_if_missing: bool,
) -> Result<Option<(PathBuf, PathBuf)>, FesError> {
    let canon_root = std::fs::canonicalize(handle.root_dir())
        .map_err(|e| map_meta_io_error(handle.root_dir(), &e))?;
    let kb_dir = handle.root_dir().join(".kb");
    if !ensure_real_dir_contained(&canon_root, &kb_dir, create_if_missing)? {
        return Ok(None);
    }
    let meta_dir = kb_dir.join("meta");
    if !ensure_real_dir_contained(&canon_root, &meta_dir, create_if_missing)? {
        return Ok(None);
    }
    Ok(Some((canon_root, meta_dir)))
}

fn validate_meta_filename_segment(filename: &str) -> Result<(), FesError> {
    if filename.is_empty()
        || filename == "."
        || filename == ".."
        || filename.contains('\0')
        || filename.contains('/')
        || filename.contains('\\')
    {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("invalid meta ledger filename '{filename}'"),
        ));
    }
    Ok(())
}

/// Says how to keep the records stored for `old_id` now that the entry's id is `live_id`.
pub(crate) fn keep_records_hint(old_id: &str, live_id: &str) -> String {
    let file = fes2_model::encode_meta_filename_str(live_id);
    format!(
        "Do not delete the records. Add `id: {old_id}` to the entry to keep its old id, \
         or rename the record file to `{file}`."
    )
}

/// Refuses to write the record file at `path` when the file system would put the write in a file
/// that belongs to an id in another letter case.
pub(crate) fn refuse_case_variant_record(path: &Path) -> Result<(), FesError> {
    let Some(stored) = stored_case_variant(path) else {
        return Ok(());
    };
    let asked = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let decode = |name: &str| {
        fes2_model::decode_direct_meta_filename_str(name).unwrap_or_else(|_| name.to_owned())
    };
    let (old_id, live_id) = (decode(&stored), decode(asked));
    Err(FesError::new(
        ErrorCode::DuplicateId,
        format!(
            "cannot write records for '{live_id}': this file system stores them in \
             '.kb/meta/{stored}', which belongs to '{old_id}'"
        ),
    )
    .with_suggestion(keep_records_hint(&old_id, &live_id)))
}

fn resolve_contained_meta_file(
    handle: &KbHandle,
    filename: &str,
    create_dir: bool,
) -> Result<Option<(PathBuf, PathBuf)>, FesError> {
    validate_meta_filename_segment(filename)?;
    let Some((canon_root, meta_dir)) = validate_contained_meta_dir(handle, create_dir)? else {
        return Ok(None);
    };
    let meta_path = meta_dir.join(filename);
    match std::fs::symlink_metadata(&meta_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("refusing symlinked meta ledger '{}'", meta_path.display()),
                ));
            }
            if !meta.is_file() {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!(
                        "meta ledger '{}' is not a regular file",
                        meta_path.display()
                    ),
                ));
            }
            let canon_file = std::fs::canonicalize(&meta_path).map_err(|_| {
                FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("meta ledger '{}' escapes KB root", meta_path.display()),
                )
            })?;
            if !canon_file.starts_with(&canon_root) {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!(
                        "meta ledger '{}' resolves outside KB root",
                        meta_path.display()
                    ),
                ));
            }
            if create_dir {
                refuse_case_variant_record(&meta_path)?;
            } else if stored_case_variant(&meta_path).is_some() {
                return Ok(None);
            }
            Ok(Some((meta_dir, meta_path)))
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            if create_dir {
                Ok(Some((meta_dir, meta_path)))
            } else {
                Ok(None)
            }
        }
        Err(err) => Err(map_meta_io_error(&meta_path, &err)),
    }
}

pub(crate) fn read_meta_file_bytes_safe(
    handle: &KbHandle,
    eid: &EntryId,
) -> Result<Option<Vec<u8>>, FesError> {
    if handle.schema().has_unsupported_meta_format() {
        return Ok(None);
    }
    read_meta_filename_bytes_safe(handle, &eid.encoded_meta_filename())
}

pub(crate) fn read_meta_rel_path_bytes_safe(
    handle: &KbHandle,
    meta_rel: &str,
) -> Result<Option<Vec<u8>>, FesError> {
    let normalized = meta_rel.replace('\\', "/");
    let Some(filename) = normalized.strip_prefix(".kb/meta/") else {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("meta path '{meta_rel}' is outside '.kb/meta/'"),
        ));
    };
    read_meta_filename_bytes_safe(handle, filename)
}

pub(crate) fn read_meta_filename_bytes_safe(
    handle: &KbHandle,
    filename: &str,
) -> Result<Option<Vec<u8>>, FesError> {
    let Some((_, meta_path)) = resolve_contained_meta_file(handle, filename, false)? else {
        return Ok(None);
    };
    let mut opts = OpenOptions::new();
    opts.read(true);
    apply_nofollow(&mut opts);
    let mut file = match opts.open(&meta_path) {
        Ok(f) => f,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(map_meta_io_error(&meta_path, &err)),
    };
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)
        .map_err(|err| map_meta_io_error(&meta_path, &err))?;
    Ok(Some(buf))
}

/// Resolves an entry's ledger for a whole-file write, with the checks an append makes.
pub(crate) fn resolve_meta_file_for_write(
    handle: &KbHandle,
    eid: &EntryId,
) -> Result<PathBuf, FesError> {
    crate::meta::require_supported_meta_format_for_write(handle)?;
    match resolve_contained_meta_file(handle, &eid.encoded_meta_filename(), true)? {
        Some((_, meta_path)) => Ok(meta_path),
        None => Err(FesError::new(
            ErrorCode::IoError,
            "failed resolving .kb/meta directory for write",
        )),
    }
}

pub(crate) fn open_meta_file_for_append_safe(
    handle: &KbHandle,
    eid: &EntryId,
) -> Result<File, FesError> {
    crate::meta::require_supported_meta_format_for_write(handle)?;
    let Some((meta_dir, meta_path)) =
        resolve_contained_meta_file(handle, &eid.encoded_meta_filename(), true)?
    else {
        return Err(FesError::new(
            ErrorCode::IoError,
            "failed resolving .kb/meta directory for append",
        ));
    };
    cleanup_stale_tmp_files_in_dir(&meta_dir);
    let mut opts = OpenOptions::new();
    opts.read(true).create(true).append(true);
    apply_nofollow(&mut opts);
    opts.open(&meta_path)
        .map_err(|err| map_meta_io_error(&meta_path, &err))
}

/// Validates `.kb`, `.kb/meta`, and every `.jsonl` file inside `.kb/meta` against symlinks or escapes.
pub(crate) fn validate_kb_meta_tree_no_symlinks(handle: &KbHandle) -> Result<(), FesError> {
    let Some((canon_root, meta_dir)) = validate_contained_meta_dir(handle, false)? else {
        return Ok(());
    };
    let entries = std::fs::read_dir(&meta_dir).map_err(|err| map_meta_io_error(&meta_dir, &err))?;
    for entry in entries {
        let entry = entry.map_err(|err| map_meta_io_error(&meta_dir, &err))?;
        let path = entry.path();
        let meta =
            std::fs::symlink_metadata(&path).map_err(|err| map_meta_io_error(&path, &err))?;
        if meta.file_type().is_symlink() {
            return Err(FesError::new(
                ErrorCode::OutsideKbRoot,
                format!("refusing symlinked meta entry '{}'", path.display()),
            ));
        }
        if entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.ends_with(".jsonl"))
        {
            let canon_file = std::fs::canonicalize(&path).map_err(|_| {
                FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("meta ledger '{}' escapes KB root", path.display()),
                )
            })?;
            if !canon_file.starts_with(&canon_root) {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("meta ledger '{}' resolves outside KB root", path.display()),
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_move_destination(
    handle: &KbHandle,
    clean_id: &str,
    source_raw: &str,
    raw_dest: &str,
) -> Result<PathBuf, FesError> {
    ensure_entry_file_name(raw_dest, "destination")?;
    let joined = resolve_contained_md_path(handle, raw_dest, "destination")?;

    if let Ok(parsed) = parse_entry_lenient(source_raw, clean_id) {
        let entry_type = parsed
            .fields
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("note");
        if let Some(tspec) = handle.schema().get_type_spec(entry_type) {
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
    if handle.schema().has_unsupported_meta_format() {
        return Ok(None);
    }
    let Some((_, meta_dir)) = validate_contained_meta_dir(handle, false)? else {
        return Ok(None);
    };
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
