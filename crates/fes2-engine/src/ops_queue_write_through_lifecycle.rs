use super::{compute_planned_expiry, current_assignee_from_fields, load_live_entry_under_lock};
use crate::authz::ScopedLibrary;
use crate::fs_lock::{atomic_write_bytes, KbWriteLock};
use crate::library::KbHandle;
use crate::ops_delete_journal::reconcile_pending_deletes_locked;
use crate::ops_queue_durable::{
    build_claim_meta_record, build_release_meta_record, durable_release_patch_ops,
    has_durable_claim_meta_record, inspect_disk_claim_state, latest_durable_claim_meta_holder,
    latest_durable_claim_released_after, DiskClaimQuery, DiskClaimState, DurableReleaseMeta,
};
use crate::ops_queue_gates::{ensure_renewable_claim_state, ClaimableEntryInfo};
use crate::ops_write::{exec_patch_locked, LockedPatchTarget};
use crate::ops_write_paths::resolve_contained_md_path;
use fes2_index::SqliteIndex;
use fes2_model::{Capability, EntryId, ErrorCode, FesError, LeaseRecord, PatchRequest};

pub(crate) struct WriteThroughReleaseParams<'a> {
    pub handle: &'a KbHandle,
    pub clean_id: &'a str,
    pub rel_path: Option<&'a str>,
    pub caller: &'a str,
    pub force: bool,
}

pub(crate) struct HeartbeatClaimParams<'a> {
    pub handle: &'a KbHandle,
    pub clean_id: &'a str,
    pub rel_path: Option<&'a str>,
    pub worker: &'a str,
    pub ttl_secs: Option<u64>,
    pub info: &'a ClaimableEntryInfo<'a>,
}

fn resolve_release_holder(
    params: &WriteThroughReleaseParams<'_>,
    write_through: bool,
    disk_claim: DiskClaimState,
) -> Result<Option<(String, bool)>, FesError> {
    let kb = params.handle.name();
    match disk_claim {
        DiskClaimState::Active {
            holder, from_meta, ..
        } => {
            if !params.force && holder != params.caller {
                return Err(FesError::new(
                    ErrorCode::LeaseHeld,
                    format!(
                        "cannot release lease on '{kb}:{}': durable claim held by '{holder}', not '{}'",
                        params.clean_id, params.caller
                    ),
                )
                .with_suggestion(
                    "Pass --force to override another worker's active durable claim.",
                ));
            }
            Ok(Some((holder, from_meta || write_through)))
        }
        DiskClaimState::Expired { previous_holder } => {
            if !params.force && previous_holder != params.caller {
                return Err(FesError::new(
                    ErrorCode::LeaseHeld,
                    format!(
                        "cannot release lease on '{kb}:{}': expired durable claim held by '{previous_holder}', not '{}'",
                        params.clean_id, params.caller
                    ),
                )
                .with_suggestion("Pass --force to release another worker's expired claim."));
            }
            Ok(Some((previous_holder, true)))
        }
        DiskClaimState::Unclaimed => Ok(None),
    }
}

/// Releases an active or expired durable / write-through claim atomically under `KbWriteLock`.
/// Returns `Ok(true)` if an on-disk claim was released, `Ok(false)` if none existed on disk.
pub(crate) fn release_disk_claim_locked(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    params: &WriteThroughReleaseParams<'_>,
) -> Result<bool, FesError> {
    let guard = KbWriteLock::acquire(params.handle)?;
    reconcile_pending_deletes_locked(params.handle)?;
    index.sync_kb(&params.handle.as_disk_source())?;
    let kb = params.handle.name();
    let rel_path = params
        .rel_path
        .filter(|p| index.entry_id_by_rel_path(kb, p).as_deref() == Some(params.clean_id))
        .map(str::to_owned)
        .or_else(|| index.entry_rel_path(kb, params.clean_id))
        .ok_or_else(|| {
            FesError::new(
                ErrorCode::NotFound,
                format!("entry '{kb}:{}' not found in index", params.clean_id),
            )
        })?;
    let abs_path = resolve_contained_md_path(params.handle, &rel_path, "release claim")?;

    let (orig_bytes, live_info) =
        load_live_entry_under_lock(params.handle, params.clean_id, &rel_path, &abs_path)?;
    let live_assignee =
        current_assignee_from_fields(&live_info.fields, &live_info.slots.assignee_field);
    let disk_claim = inspect_disk_claim_state(&DiskClaimQuery {
        handle: params.handle,
        tspec: live_info.tspec,
        slots: &live_info.slots,
        clean_id: params.clean_id,
        disk_status: &live_info.disk_status,
        current_assignee: live_assignee,
        enforce_frontmatter_holder: false,
    });
    let Some((prev_holder, record_meta)) =
        resolve_release_holder(params, live_info.slots.write_through, disk_claim)?
    else {
        return Ok(false);
    };

    scoped.require_capability(kb, Capability::Write)?;
    let ops = durable_release_patch_ops(
        live_info.tspec,
        &live_info.slots,
        &live_info.disk_status,
        &live_info.fields,
        &prev_holder,
    );
    let mut patched_changed = false;
    if !ops.is_empty() {
        let write_out = exec_patch_locked(
            scoped,
            index,
            &LockedPatchTarget {
                handle: params.handle,
                clean_id: params.clean_id,
                rel_path: &rel_path,
            },
            &PatchRequest {
                kb: Some(kb.to_owned()),
                id: params.clean_id.to_owned(),
                expect_hash: Some(live_info.content_hash.clone()),
                reason: Some(format!("durable claim released by {}", params.caller)),
                ops,
                ..PatchRequest::default()
            },
            &guard,
        )?;
        patched_changed = write_out.changed;
    }
    let has_meta_holder =
        record_meta || latest_durable_claim_meta_holder(params.handle, params.clean_id).is_some();
    if has_meta_holder {
        let eid = EntryId::parse_lenient(params.clean_id)?;
        let record = build_release_meta_record(&DurableReleaseMeta {
            clean_id: params.clean_id,
            caller: params.caller,
            previous_holder: &prev_holder,
            force: params.force,
        });
        if let Err(err) = crate::ops_meta::append_meta_record_line(params.handle, &eid, &record) {
            if patched_changed && atomic_write_bytes(&abs_path, &orig_bytes).is_ok() {
                let _ = index.sync_kb(&params.handle.as_disk_source());
            }
            return Err(err);
        }
        let _ = index.sync_kb(&params.handle.as_disk_source());
    }
    Ok(true)
}

fn refresh_active_disk_claim_heartbeat(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    params: &HeartbeatClaimParams<'_>,
    live_info: &ClaimableEntryInfo<'_>,
    run_id: Option<&str>,
    ttl: u64,
) -> Result<LeaseRecord, FesError> {
    let kb = params.handle.name();
    let key = params.handle.lease_key(params.clean_id);
    ensure_renewable_claim_state(kb, params.clean_id, live_info, "heartbeat")?;
    let planned_expires = compute_planned_expiry(ttl)?;
    if scoped.permits(kb, Capability::Write) {
        let eid = EntryId::parse_lenient(params.clean_id)?;
        let record = build_claim_meta_record("renewed", params.worker, run_id, planned_expires);
        crate::ops_meta::append_meta_record_line(params.handle, &eid, &record)?;
    }
    let lease = match index.active_lease_for(&key)? {
        Some(existing) if existing.worker_id == params.worker => {
            index.heartbeat_lease(&key, params.worker, ttl)?
        }
        Some(_) => {
            let _ = index.release_lease(&key, None);
            index.claim_lease(&key, params.worker, run_id, ttl)?.lease
        }
        None => index.claim_lease(&key, params.worker, run_id, ttl)?.lease,
    };
    let _ = index.sync_kb(&params.handle.as_disk_source());
    Ok(lease)
}

fn handle_unclaimed_heartbeat(
    index: &mut SqliteIndex,
    params: &HeartbeatClaimParams<'_>,
    write_through: bool,
    ttl: u64,
) -> Result<LeaseRecord, FesError> {
    let kb = params.handle.name();
    let key = params.handle.lease_key(params.clean_id);
    if write_through {
        let _ = index.release_lease(&key, None);
        return Err(FesError::new(
            ErrorCode::LeaseHeld,
            format!(
                "cannot heartbeat '{kb}:{}': write-through claim is no longer active on disk",
                params.clean_id
            ),
        )
        .with_suggestion(format!(
            "The claim was released, parked, or transitioned elsewhere; re-claim with `fes queue claim {kb}:{}`.",
            params.clean_id
        )));
    }
    if let Some(wal) = index.active_lease_for(&key)? {
        if latest_durable_claim_released_after(params.handle, params.clean_id, wal.claimed_at) {
            let _ = index.release_lease(&key, None);
            return Err(FesError::new(
                ErrorCode::LeaseHeld,
                format!(
                    "cannot heartbeat '{kb}:{}': durable claim was released externally",
                    params.clean_id
                ),
            ));
        }
    }
    index.heartbeat_lease(&key, params.worker, ttl)
}

fn heartbeat_with_disk_lock(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    params: &HeartbeatClaimParams<'_>,
) -> Result<LeaseRecord, FesError> {
    let kb = params.handle.name();
    let key = params.handle.lease_key(params.clean_id);
    let rel_path = match params.rel_path {
        Some(p) => p.to_owned(),
        None => index.entry_rel_path(kb, params.clean_id).ok_or_else(|| {
            FesError::new(
                ErrorCode::NotFound,
                format!("entry '{kb}:{}' not found in index", params.clean_id),
            )
        })?,
    };
    let abs_path = resolve_contained_md_path(params.handle, &rel_path, "heartbeat claim")?;
    let _guard = KbWriteLock::acquire(params.handle)?;
    reconcile_pending_deletes_locked(params.handle)?;

    let (_, live_info) =
        load_live_entry_under_lock(params.handle, params.clean_id, &rel_path, &abs_path)?;
    if live_info.tspec.is_status_settled(&live_info.disk_status) {
        let _ = index.release_lease(&key, None);
        return Err(FesError::new(
            ErrorCode::TransitionDenied,
            format!(
                "cannot heartbeat '{kb}:{}': entry is in settled status '{}'",
                params.clean_id, live_info.disk_status
            ),
        )
        .with_suggestion("Settled items cannot be leased or heartbeated."));
    }
    let ttl = live_info.slots.effective_ttl_secs(params.ttl_secs);
    let live_assignee =
        current_assignee_from_fields(&live_info.fields, &live_info.slots.assignee_field);
    let disk_claim = inspect_disk_claim_state(&DiskClaimQuery {
        handle: params.handle,
        tspec: live_info.tspec,
        slots: &live_info.slots,
        clean_id: params.clean_id,
        disk_status: &live_info.disk_status,
        current_assignee: live_assignee,
        enforce_frontmatter_holder: live_info.slots.write_through,
    });
    match disk_claim {
        DiskClaimState::Active { holder, run_id, .. } if holder == params.worker => {
            refresh_active_disk_claim_heartbeat(
                scoped,
                index,
                params,
                &live_info,
                run_id.as_deref(),
                ttl,
            )
        }
        DiskClaimState::Active { holder, .. } => {
            let _ = index.release_lease(&key, None);
            Err(FesError::new(
                ErrorCode::LeaseHeld,
                format!(
                    "cannot heartbeat '{kb}:{}': durable claim held by '{holder}', not '{}'",
                    params.clean_id, params.worker
                ),
            )
            .with_suggestion(format!(
                "Wait for '{holder}' to release, or run `fes queue release {kb}:{} --force`.",
                params.clean_id
            )))
        }
        DiskClaimState::Expired { previous_holder } => {
            let _ = index.release_lease(&key, None);
            Err(FesError::new(
                ErrorCode::LeaseHeld,
                format!(
                    "cannot heartbeat '{kb}:{}': on-disk claim by '{previous_holder}' has expired",
                    params.clean_id
                ),
            )
            .with_suggestion(format!(
                "Re-claim with `fes queue claim {kb}:{}`.",
                params.clean_id
            )))
        }
        DiskClaimState::Unclaimed => {
            handle_unclaimed_heartbeat(index, params, live_info.slots.write_through, ttl)
        }
    }
}

/// Refreshes an active WAL lease (or re-establishes it from a durable on-disk claim)
/// and updates `.kb/meta/` `durable_claim` expiry under `KbWriteLock` when write-through
/// or durable claims are active.
pub(crate) fn heartbeat_claim_with_durable_refresh(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    params: &HeartbeatClaimParams<'_>,
) -> Result<LeaseRecord, FesError> {
    let current_assignee =
        current_assignee_from_fields(&params.info.fields, &params.info.slots.assignee_field);
    let pre_disk_claim = inspect_disk_claim_state(&DiskClaimQuery {
        handle: params.handle,
        tspec: params.info.tspec,
        slots: &params.info.slots,
        clean_id: params.clean_id,
        disk_status: &params.info.disk_status,
        current_assignee,
        enforce_frontmatter_holder: false,
    });
    let needs_disk_lock = params.info.slots.write_through
        || !matches!(pre_disk_claim, DiskClaimState::Unclaimed)
        || has_durable_claim_meta_record(params.handle, params.clean_id);
    if needs_disk_lock {
        return heartbeat_with_disk_lock(scoped, index, params);
    }
    let key = params.handle.lease_key(params.clean_id);
    let ttl = params.info.slots.effective_ttl_secs(params.ttl_secs);
    index.heartbeat_lease(&key, params.worker, ttl)
}
