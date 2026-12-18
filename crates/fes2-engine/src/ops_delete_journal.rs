use crate::authz::ScopedLibrary;
use crate::fs_atomic::{atomic_write_bytes, ensure_self_ignored_dir, sync_dir};
use crate::fs_lock::KbWriteLock;
use crate::library::KbHandle;
use crate::ops_meta::append_meta_record_line;
use crate::ops_read::locate_entry;
use crate::ops_write_paths::{read_meta_file_safe, resolve_contained_md_path};
use fes2_index::SqliteIndex;
use fes2_model::{Capability, EntryId, ErrorCode, FesError, MetaRecord};
use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const PENDING_DELETE_SUBDIR: &str = ".pending-delete";

pub(crate) struct LockedEntryTarget<'a> {
    pub handle: &'a KbHandle,
    pub guard: KbWriteLock,
    pub clean_id: String,
    pub rel_path: String,
}

/// Acquires `KbWriteLock` on the target KB, reconciles pending delete journals, refreshes SQLite
/// via `sync_kb`, and calls `locate_entry` strictly inside the write lock so concurrent `move`
/// operations can never feed a stale `rel_path` into write paths.
pub(crate) fn acquire_locked_entry_target<'a>(
    scoped: &'a ScopedLibrary<'a>,
    index: &mut SqliteIndex,
    kb_opt: Option<&str>,
    raw_id: &str,
    cap: Capability,
) -> Result<LockedEntryTarget<'a>, FesError> {
    let (prefix_kb, _) = fes2_model::split_entry_ref(raw_id);
    let effective_kb = prefix_kb.or(kb_opt);
    let (handle, locate_kb) = if let Some(kb) = effective_kb {
        let h = scoped.resolve_kb_for(Some(kb), Capability::Read)?;
        scoped.require_capability(h.name(), cap)?;
        (h, Some(h.name()))
    } else {
        let readable = scoped.authorized_handles(Capability::Read);
        if readable.len() == 1
            && scoped.unreadable_kbs().is_empty()
            && scoped.require_capability(readable[0].name(), cap).is_ok()
        {
            (readable[0], None)
        } else {
            let (h, _, _) = locate_entry(scoped, index, None, raw_id, cap)?;
            (h, Some(h.name()))
        }
    };
    let guard = KbWriteLock::acquire(handle)?;
    reconcile_pending_deletes_locked(handle)?;
    index.sync_kb(&handle.as_disk_source())?;
    let (_, clean_id, rel_path) = locate_entry(scoped, index, locate_kb, raw_id, cap)?;
    Ok(LockedEntryTarget {
        handle,
        guard,
        clean_id,
        rel_path,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingDeleteRecord {
    id: String,
    rel_path: String,
    purge_meta: bool,
    tombstone: Option<MetaRecord>,
}

/// Builds a delete tombstone record for `.kb/meta/` when deleting the sole file for an entry ID.
pub(crate) fn build_delete_tombstone(
    actor: &str,
    clean_id: &str,
    rel_path: &str,
    content_hash: &str,
) -> MetaRecord {
    let (now, rec_id) = crate::ops_meta::next_meta_record_id();
    let mut data = std::collections::BTreeMap::new();
    data.insert("event".to_owned(), serde_json::json!("deleted"));
    data.insert("tombstone".to_owned(), serde_json::json!(true));
    data.insert("deleted_path".to_owned(), serde_json::json!(rel_path));
    data.insert("deleted_hash".to_owned(), serde_json::json!(content_hash));
    let mut rec = MetaRecord::simple(
        rec_id,
        now,
        actor.to_owned(),
        fes2_model::MetaKind::WorkLog,
        format!("Deleted entry '{clean_id}' (was '{rel_path}')"),
    );
    rec.verdict = Some("deleted".to_owned());
    rec.data = data;
    rec
}

/// Unlinks a single duplicate `.md` file without writing a tombstone or purging `.kb/meta/`,
/// preserving the surviving entry's meta ledger. Callers must hold [`KbWriteLock`].
pub(crate) fn unlink_duplicate_entry_only(
    handle: &KbHandle,
    rel_path: &str,
) -> Result<(), FesError> {
    let abs_path = resolve_contained_md_path(handle, rel_path, "delete")?;
    match std::fs::remove_file(&abs_path) {
        Ok(()) => {
            if let Some(parent) = abs_path.parent() {
                sync_dir(parent)?;
            }
            Ok(())
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(FesError::new(
            ErrorCode::IoError,
            format!("failed removing '{}': {err}", abs_path.display()),
        )),
    }
}

/// Executes a crash-recoverable delete (unlink `.md` + tombstone or purge `.kb/meta/`) using a
/// write-ahead journal under `.kb/.pending-delete/`. Callers must hold [`KbWriteLock`].
pub(crate) fn execute_durable_delete(
    handle: &KbHandle,
    clean_id: &str,
    rel_path: &str,
    purge_meta: bool,
    tombstone: Option<MetaRecord>,
) -> Result<(), FesError> {
    let eid = EntryId::parse_lenient(clean_id)?;
    let pending_dir = ensure_self_ignored_dir(handle.root_dir(), PENDING_DELETE_SUBDIR)?;
    let journal_name = format!(
        "{}.json",
        eid.encoded_meta_filename()
            .strip_suffix(".jsonl")
            .unwrap_or(clean_id)
    );
    let journal_path = pending_dir.join(journal_name);
    let record = PendingDeleteRecord {
        id: clean_id.to_owned(),
        rel_path: rel_path.to_owned(),
        purge_meta,
        tombstone,
    };
    let encoded = serde_json::to_vec(&record).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed encoding pending delete journal: {err}"),
        )
    })?;
    atomic_write_bytes(&journal_path, &encoded)?;
    apply_pending_delete_record(handle, &record, &journal_path)
}

/// Reconciles any incomplete deletes left by a prior crash. Fast-paths to zero work when no
/// journal files exist. Acquires [`KbWriteLock`] only when reconciliation is needed.
pub(crate) fn reconcile_pending_deletes_unlocked(handle: &KbHandle) -> Result<usize, FesError> {
    if handle.is_read_only() {
        return Ok(0);
    }
    if !has_pending_delete_files(handle.root_dir()) {
        return Ok(0);
    }
    let _guard = KbWriteLock::acquire(handle)?;
    reconcile_pending_deletes_locked(handle)
}

/// Reconciles any incomplete deletes while the caller already holds [`KbWriteLock`].
pub(crate) fn reconcile_pending_deletes_locked(handle: &KbHandle) -> Result<usize, FesError> {
    if handle.is_read_only() {
        return Ok(0);
    }
    let pending_dir = handle.root_dir().join(".kb").join(PENDING_DELETE_SUBDIR);
    let Ok(dir_meta) = std::fs::symlink_metadata(&pending_dir) else {
        return Ok(0);
    };
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return Ok(0);
    }
    let files = collect_pending_json_files(&pending_dir);
    let mut reconciled = 0usize;
    for path in files {
        let raw = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!("failed reading pending delete '{}': {err}", path.display()),
                ));
            }
        };
        let record: PendingDeleteRecord = serde_json::from_slice(&raw).map_err(|err| {
            FesError::new(
                ErrorCode::IoError,
                format!("corrupt pending delete journal '{}': {err}", path.display()),
            )
        })?;
        apply_pending_delete_record(handle, &record, &path)?;
        reconciled += 1;
    }
    Ok(reconciled)
}

fn has_pending_delete_files(kb_root: &Path) -> bool {
    let pending_dir = kb_root.join(".kb").join(PENDING_DELETE_SUBDIR);
    let Ok(dir_meta) = std::fs::symlink_metadata(&pending_dir) else {
        return false;
    };
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return false;
    }
    !collect_pending_json_files(&pending_dir).is_empty()
}

fn collect_pending_json_files(pending_dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(pending_dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().and_then(|e| e.to_str()) == Some("json")
                && std::fs::symlink_metadata(p)
                    .is_ok_and(|m| !m.file_type().is_symlink() && m.is_file())
        })
        .collect();
    files.sort();
    files
}

fn apply_pending_delete_record(
    handle: &KbHandle,
    record: &PendingDeleteRecord,
    journal_path: &Path,
) -> Result<(), FesError> {
    let abs_path = resolve_contained_md_path(handle, &record.rel_path, "delete")?;
    match std::fs::remove_file(&abs_path) {
        Ok(()) => {
            if let Some(parent) = abs_path.parent() {
                sync_dir(parent)?;
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => {
            return Err(FesError::new(
                ErrorCode::IoError,
                format!("failed removing '{}': {err}", abs_path.display()),
            ));
        }
    }

    let eid = EntryId::parse_lenient(&record.id)?;
    let meta_dir = handle.root_dir().join(".kb").join("meta");
    let meta_path = meta_dir.join(eid.encoded_meta_filename());
    if record.purge_meta && !handle.schema().has_unsupported_meta_format() {
        for dir in [handle.root_dir().join(".kb"), meta_dir.clone()] {
            if let Ok(dm) = std::fs::symlink_metadata(&dir) {
                if dm.file_type().is_symlink() {
                    return Err(FesError::new(
                        ErrorCode::OutsideKbRoot,
                        format!("refusing symlinked KB meta directory '{}'", dir.display()),
                    ));
                }
            }
        }
        // `remove_file` unlinks only the leaf inside `.kb/meta/` (including dangling symlinks,
        // per `m3_commit_stage3`) without ever following or touching any symlink target.
        if meta_path.symlink_metadata().is_ok() {
            match std::fs::remove_file(&meta_path) {
                Ok(()) => sync_dir(&meta_dir)?,
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(FesError::new(ErrorCode::IoError, err.to_string()));
                }
            }
        }
    } else if !record.purge_meta && !handle.schema().has_unsupported_meta_format() {
        if let Some(tombstone) = &record.tombstone {
            let existing_raw = read_meta_file_safe(handle, &eid)?;
            let already_recorded = match existing_raw.as_deref() {
                Some(raw) => fes2_model::parse_meta_jsonl_tolerant(raw)
                    .all_records
                    .iter()
                    .any(|r| r.id == tombstone.id),
                None => false,
            };
            if !already_recorded {
                if let Some(raw) = existing_raw.as_deref() {
                    if !raw.is_empty() && !raw.ends_with('\n') {
                        let mut normalized = raw.to_owned();
                        normalized.push('\n');
                        atomic_write_bytes(&meta_path, normalized.as_bytes())?;
                    }
                }
                append_meta_record_line(handle, &eid, tombstone)?;
            }
        }
    }

    match std::fs::remove_file(journal_path) {
        Ok(()) => {
            if let Some(parent) = journal_path.parent() {
                sync_dir(parent)?;
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => {
            return Err(FesError::new(
                ErrorCode::IoError,
                format!(
                    "failed clearing pending delete journal '{}': {err}",
                    journal_path.display()
                ),
            ));
        }
    }
    Ok(())
}
