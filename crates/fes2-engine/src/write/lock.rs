//! Takes the KB write lock and resolves the entry to write while holding it. Also coerces the
//! values of patch ops to their declared field types.
//!
//! Lock order: `KbWriteLock` (an advisory `flock` on `.kb/.write.lock`) is ALWAYS acquired
//! before any `SqliteIndex::sync_kb` (`BEGIN IMMEDIATE` writer transaction, skipped via read-only
//! `is_ro_snapshot_unchanged` preflight when disk matches index). No code path holds a SQLite
//! writer transaction while acquiring `KbWriteLock`.

use crate::authz::ScopedLibrary;
use crate::files::lock::KbWriteLock;
use crate::library::KbHandle;
use crate::read::locate_entry;
use crate::validate::coerce_fields_for_type;
use crate::write::delete_journal::reconcile_pending_deletes_locked;
use crate::write::paths::resolve_contained_md_path;
use crate::write::{exec_patch_locked, LockedPatchTarget};
use fes2_index::SqliteIndex;
use fes2_model::{Capability, ErrorCode, FesError, PatchOp, PatchRequest, WriteOutcome};
use std::path::PathBuf;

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
    acquire_locked_entry_target_expected(scoped, index, kb_opt, raw_id, None, cap)
}

/// Same as [`acquire_locked_entry_target`], additionally verifying that the entry ID resolved
/// inside `KbWriteLock` matches `expected_id` (preventing path-disambiguated queue writes from
/// mutating a different entry if `raw_id` was concurrently replaced on disk).
pub(crate) fn acquire_locked_entry_target_expected<'a>(
    scoped: &'a ScopedLibrary<'a>,
    index: &mut SqliteIndex,
    kb_opt: Option<&str>,
    raw_id: &str,
    expected_id: Option<&str>,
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
    // Only refines a "not found" below; the lookup after the sync reports an index it cannot read.
    let prior_rel_path = locate_entry(scoped, index, locate_kb, raw_id, cap)
        .ok()
        .map(|(_, _, p)| p);
    index.sync_kb(&handle.as_disk_source())?;
    let (_, clean_id, rel_path) = match locate_entry(scoped, index, locate_kb, raw_id, cap) {
        Ok(found) => found,
        Err(err) if err.code == ErrorCode::NotFound => {
            if let Some(prev_rel) = prior_rel_path {
                // If the previously indexed file or an ancestor dir was replaced by a symlink
                // escaping the KB root, surface the containment refusal instead of masking it
                // as NotFound after `sync_kb` pruned the symlinked path.
                let _ = resolve_contained_md_path(handle, &prev_rel, "entry target")?;
            }
            return Err(err);
        }
        Err(err) => return Err(err),
    };
    if let Some(exp_id) = expected_id {
        if clean_id != exp_id {
            return Err(FesError::new(
                ErrorCode::Conflict,
                format!(
                    "entry at '{raw_id}' changed from '{exp_id}' to '{clean_id}' during concurrent write; refusing to mutate wrong entry"
                ),
            )
            .with_retryable(true)
            .with_suggestion(format!(
                "Retry the operation by entry ID ('{}:{exp_id}') or re-inspect '{raw_id}' with 'fes get'.",
                handle.name()
            )));
        }
    }
    Ok(LockedEntryTarget {
        handle,
        guard,
        clean_id,
        rel_path,
    })
}

/// Executes a queue-driven patch preserving the caller's original ID-or-path reference while
/// verifying inside `KbWriteLock` that the resolved entry ID still equals `expected_id`.
pub(crate) fn exec_patch_for_expected_id(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &PatchRequest,
    expected_id: &str,
) -> Result<WriteOutcome, FesError> {
    let locked = acquire_locked_entry_target_expected(
        scoped,
        index,
        req.kb.as_deref(),
        &req.id,
        Some(expected_id),
        Capability::Write,
    )?;
    exec_patch_locked(
        scoped,
        index,
        &LockedPatchTarget {
            handle: locked.handle,
            clean_id: &locked.clean_id,
            rel_path: &locked.rel_path,
        },
        req,
        &locked.guard,
    )
}

/// Refreshes on-disk state and resolves `(rel_path, abs_path)` for write-through queue claim,
/// release, and heartbeat operations while the caller already holds `KbWriteLock`.
pub(crate) fn resolve_locked_write_through_path(
    index: &mut SqliteIndex,
    handle: &KbHandle,
    clean_id: &str,
    preferred_rel_path: Option<&str>,
    context_label: &str,
) -> Result<(String, PathBuf), FesError> {
    reconcile_pending_deletes_locked(handle)?;
    index.sync_kb(&handle.as_disk_source())?;
    let kb = handle.name();
    let preferred = match preferred_rel_path {
        Some(p) if index.entry_id_by_rel_path(kb, p)?.as_deref() == Some(clean_id) => Some(p),
        _ => None,
    };
    let found = match preferred {
        Some(p) => Some(p.to_owned()),
        None => index.entry_rel_path(kb, clean_id)?,
    };
    let rel_path = found.ok_or_else(|| {
        FesError::new(
            ErrorCode::NotFound,
            format!("entry '{kb}:{clean_id}' not found in index"),
        )
    })?;
    let abs_path = resolve_contained_md_path(handle, &rel_path, context_label)?;
    Ok((rel_path, abs_path))
}

pub(crate) fn resolve_patch_target_type<'a>(before_type: &'a str, ops: &'a [PatchOp]) -> &'a str {
    ops.iter()
        .rev()
        .find_map(|op| match op {
            PatchOp::Set { field, value } if field == "type" => value.as_str(),
            PatchOp::Set { .. }
            | PatchOp::Append { .. }
            | PatchOp::Remove { .. }
            | PatchOp::Unset { .. }
            | PatchOp::ReplaceSection { .. }
            | PatchOp::AppendSection { .. }
            | PatchOp::ReplaceBlock { .. }
            | PatchOp::ReplaceBody { .. } => None,
        })
        .unwrap_or(before_type)
}

pub(crate) fn coerce_patch_ops(
    handle: &KbHandle,
    entry_type: &str,
    ops: &[PatchOp],
) -> Vec<PatchOp> {
    let tspec_opt = handle.schema().get_type_spec(entry_type);
    ops.iter()
        .map(|op| match op {
            PatchOp::Set { field, value } => {
                let coerced_val = if let Some(tspec) = tspec_opt {
                    let mut tmp = std::collections::BTreeMap::new();
                    tmp.insert(field.clone(), value.clone());
                    let mut coerced = coerce_fields_for_type(tspec, &tmp);
                    coerced.remove(field).unwrap_or_else(|| value.clone())
                } else if matches!(field.as_str(), "tags" | "aliases")
                    && !value.is_array()
                    && !value.is_null()
                {
                    serde_json::Value::Array(vec![value.clone()])
                } else {
                    value.clone()
                };
                PatchOp::Set {
                    field: field.clone(),
                    value: coerced_val,
                }
            }
            other @ (PatchOp::Append { .. }
            | PatchOp::Remove { .. }
            | PatchOp::Unset { .. }
            | PatchOp::ReplaceSection { .. }
            | PatchOp::AppendSection { .. }
            | PatchOp::ReplaceBlock { .. }
            | PatchOp::ReplaceBody { .. }) => other.clone(),
        })
        .collect()
}
