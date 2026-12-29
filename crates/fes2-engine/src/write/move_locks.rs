//! Takes the write lock of every KB a move changes, then plans the move again, because entries may
//! have changed while the move waited.

use crate::files::lock::KbWriteLock;
use crate::library::KbHandle;
use crate::write::move_links::{plan_move_link_rewrites, MoveRewritePlan, MoveTargetCtx};
use crate::ScopedLibrary;
use fes2_index::SqliteIndex;
use fes2_model::{Capability, ErrorCode, FesError};
use fes2_patch::compute_blake3_hex;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The folder a KB lives in. Two KB names can be mounted on one folder; they share one lock and
/// one set of files.
pub(crate) fn kb_folder(handle: &KbHandle) -> PathBuf {
    std::fs::canonicalize(handle.root_dir()).unwrap_or_else(|_| handle.root_dir().to_path_buf())
}

/// Locks every KB that `plan` changes. `initial_guard` holds the moved entry's KB, and is enough
/// when no other KB changes. Otherwise all locks are taken in folder order, so two moves cannot
/// wait for each other, and the plan is made again under them.
pub(crate) fn lock_planned_kbs(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    target: &MoveTargetCtx<'_>,
    initial_guard: KbWriteLock,
    plan: MoveRewritePlan,
) -> Result<(Vec<KbWriteLock>, MoveRewritePlan), FesError> {
    let planned = planned_kbs(scoped, target, &plan)?;
    if planned.len() <= 1 {
        return Ok((vec![initial_guard], plan));
    }
    drop(initial_guard);
    let mut guards = Vec::with_capacity(planned.len());
    for handle in planned.values() {
        guards.push(KbWriteLock::acquire(handle)?);
    }
    ensure_source_unchanged(target)?;
    for handle in planned.values() {
        index.sync_kb(&handle.as_disk_source())?;
    }
    let plan = plan_move_link_rewrites(scoped, index, target)?;
    let now_needed = planned_kbs(scoped, target, &plan)?;
    if let Some(added) = now_needed.iter().find(|(k, _)| !planned.contains_key(*k)) {
        return Err(FesError::new(
            ErrorCode::Conflict,
            format!(
                "links to '{}' appeared in KB '{}' while the move waited for its locks; nothing was changed",
                target.old_id,
                added.1.name()
            ),
        )
        .with_retryable(true)
        .with_suggestion("Run the move again."));
    }
    Ok((guards, plan))
}

fn planned_kbs<'a>(
    scoped: &ScopedLibrary<'a>,
    target: &MoveTargetCtx<'a>,
    plan: &MoveRewritePlan,
) -> Result<BTreeMap<PathBuf, &'a KbHandle>, FesError> {
    let mut out = BTreeMap::from([(kb_folder(target.handle), target.handle)]);
    for rw in &plan.linking_rewrites {
        let handle = scoped.resolve_kb_for(Some(&rw.kb), Capability::Write)?;
        out.entry(kb_folder(handle)).or_insert(handle);
    }
    Ok(out)
}

fn ensure_source_unchanged(target: &MoveTargetCtx<'_>) -> Result<(), FesError> {
    let disk_hash = compute_blake3_hex(target.handle.read_entry_raw(target.old_rel)?.as_bytes());
    if disk_hash != target.source_cas_hash {
        return Err(FesError::new(
            ErrorCode::Conflict,
            format!(
                "entry '{}:{}' changed concurrently before move (expected {}, found {})",
                target.handle.name(),
                target.old_rel,
                target.source_cas_hash,
                disk_hash
            ),
        ));
    }
    ensure_destination_free(target.new_abs, target.new_rel)
}

pub(crate) fn ensure_destination_free(new_abs: &Path, new_rel: &str) -> Result<(), FesError> {
    if std::fs::symlink_metadata(new_abs).is_ok() {
        return Err(FesError::new(
            ErrorCode::DuplicateId,
            format!("destination '{new_rel}' already exists"),
        ));
    }
    Ok(())
}
