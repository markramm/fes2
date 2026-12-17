use crate::authz::ScopedLibrary;
use crate::fs_lock::{atomic_write_bytes, KbWriteLock};
use crate::library::KbHandle;
use crate::ops_delete_journal::reconcile_pending_deletes_locked;
use crate::ops_queue_durable::{
    build_claim_meta_record, build_release_meta_record, can_set_in_progress_state,
    durable_release_patch_ops, inspect_disk_claim_state, latest_durable_claim_meta_holder,
    DiskClaimQuery, DiskClaimState, DurableReleaseMeta,
};
use crate::ops_queue_gates::{
    enforce_claim_readiness_gates_with_reclaim, ensure_renewable_claim_state, ClaimableEntryInfo,
};
use crate::ops_queue_helpers::claimable_slots_for;
use crate::ops_write::{exec_patch_locked, LockedPatchTarget};
use crate::ops_write_paths::resolve_contained_md_path;
use chrono::{DateTime, SecondsFormat, Utc};
use fes2_index::{ClaimLeaseOutcome, SqliteIndex};
use fes2_model::{Capability, EntryId, ErrorCode, FesError, LeaseRecord, PatchOp, PatchRequest};
use fes2_patch::{compute_blake3_hex, parse_entry_lenient};
use serde_json::Value;
use std::path::Path;

pub(crate) struct WriteThroughClaimParams<'a> {
    pub handle: &'a KbHandle,
    pub clean_id: &'a str,
    pub worker: &'a str,
    pub run_id: Option<&'a str>,
    pub ttl_secs: Option<u64>,
    pub allow_same_worker_renewal: bool,
}

pub(crate) struct WriteThroughReleaseParams<'a> {
    pub handle: &'a KbHandle,
    pub clean_id: &'a str,
    pub caller: &'a str,
    pub force: bool,
}

fn load_live_entry_under_lock<'a>(
    handle: &'a KbHandle,
    clean_id: &str,
    rel_path: &str,
    abs_path: &Path,
) -> Result<(Vec<u8>, ClaimableEntryInfo<'a>), FesError> {
    let orig_bytes = std::fs::read(abs_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {e}", abs_path.display()),
        )
    })?;
    let current_raw = std::str::from_utf8(&orig_bytes).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!(
                "entry '{}:{clean_id}' ({rel_path}) is not valid UTF-8: {e}",
                handle.name()
            ),
        )
    })?;
    let parsed = parse_entry_lenient(current_raw, clean_id)?;
    let fields: serde_json::Map<String, Value> = parsed.fields.into_iter().collect();
    let entry_type = fields
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("note")
        .to_owned();
    let tspec = handle.schema().types.get(&entry_type).ok_or_else(|| {
        FesError::new(
            ErrorCode::ProtocolNotBound,
            format!(
                "entry '{}:{clean_id}' has type '{entry_type}' which does not bind the 'claimable' protocol",
                handle.name()
            ),
        )
    })?;
    let slots = claimable_slots_for(tspec).ok_or_else(|| {
        FesError::new(
            ErrorCode::ProtocolNotBound,
            format!(
                "entry '{}:{clean_id}' (type '{entry_type}') does not bind the 'claimable' protocol",
                handle.name()
            ),
        )
    })?;
    let disk_status = fields
        .get(&slots.state_field)
        .and_then(Value::as_str)
        .or_else(|| fields.get("status").and_then(Value::as_str))
        .unwrap_or("open")
        .to_owned();
    let content_hash = compute_blake3_hex(&orig_bytes);
    Ok((
        orig_bytes,
        ClaimableEntryInfo {
            entry_type,
            tspec,
            slots,
            fields,
            disk_status,
            content_hash,
        },
    ))
}

fn current_assignee_from_fields<'a>(
    fields: &'a serde_json::Map<String, Value>,
    assignee_field: &str,
) -> Option<&'a str> {
    fields
        .get(assignee_field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

struct WriteThroughApplyCtx<'a> {
    handle: &'a KbHandle,
    clean_id: &'a str,
    rel_path: &'a str,
    abs_path: &'a Path,
    orig_bytes: &'a [u8],
    info: &'a ClaimableEntryInfo<'a>,
    worker: &'a str,
    run_id: Option<&'a str>,
    expires_at: DateTime<Utc>,
    meta_action: &'a str,
}

fn apply_claim_on_disk_locked(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    ctx: &WriteThroughApplyCtx<'_>,
    guard: &KbWriteLock,
) -> Result<(), FesError> {
    let slots = &ctx.info.slots;
    let tspec = ctx.info.tspec;
    let mut ops = Vec::new();
    if can_set_in_progress_state(tspec, slots)
        && !ctx
            .info
            .disk_status
            .eq_ignore_ascii_case(&slots.effective_in_progress_state)
    {
        ops.push(PatchOp::Set {
            field: slots.state_field.clone(),
            value: Value::String(slots.effective_in_progress_state.clone()),
        });
    }
    if tspec.fields.contains_key(&slots.assignee_field) || slots.write_through {
        let already_same = current_assignee_from_fields(&ctx.info.fields, &slots.assignee_field)
            == Some(ctx.worker);
        if !already_same {
            ops.push(PatchOp::Set {
                field: slots.assignee_field.clone(),
                value: Value::String(ctx.worker.to_owned()),
            });
        }
    }
    let mut patched_changed = false;
    if !ops.is_empty() {
        let write_out = exec_patch_locked(
            scoped,
            index,
            &LockedPatchTarget {
                handle: ctx.handle,
                clean_id: ctx.clean_id,
                rel_path: ctx.rel_path,
            },
            &PatchRequest {
                kb: Some(ctx.handle.name().to_owned()),
                id: ctx.clean_id.to_owned(),
                expect_hash: Some(ctx.info.content_hash.clone()),
                reason: Some(format!("durable claim by {}", ctx.worker)),
                ops,
                ..PatchRequest::default()
            },
            guard,
        )?;
        patched_changed = write_out.changed;
    }

    let eid = EntryId::parse_lenient(ctx.clean_id)?;
    let record = build_claim_meta_record(ctx.meta_action, ctx.worker, ctx.run_id, ctx.expires_at);
    if let Err(err) = crate::ops_meta::append_meta_record_line(ctx.handle, &eid, &record) {
        if patched_changed && atomic_write_bytes(ctx.abs_path, ctx.orig_bytes).is_ok() {
            let _ = index.sync_kb(&ctx.handle.as_disk_source());
        }
        return Err(err);
    }
    index.sync_kb(&ctx.handle.as_disk_source())?;
    Ok(())
}

fn check_write_through_conflicts(
    kb: &str,
    params: &WriteThroughClaimParams<'_>,
    wal_lease: Option<&LeaseRecord>,
    disk_claim: &DiskClaimState,
) -> Result<bool, FesError> {
    if let Some(existing) = wal_lease {
        if existing.worker_id != params.worker || !params.allow_same_worker_renewal {
            return Err(FesError::new(
                ErrorCode::LeaseHeld,
                format!(
                    "entry '{kb}:{}' is currently leased by '{}' until {}",
                    params.clean_id,
                    existing.worker_id,
                    existing
                        .expires_at
                        .to_rfc3339_opts(SecondsFormat::Millis, true)
                ),
            )
            .with_suggestion(format!(
                "Wait for lease expiry, or run `fes queue release {kb}:{} --force` to take over.",
                params.clean_id
            )));
        }
    }
    if let DiskClaimState::Active { holder, .. } = disk_claim {
        if holder != params.worker || !params.allow_same_worker_renewal {
            return Err(FesError::new(
                ErrorCode::LeaseHeld,
                format!(
                    "entry '{kb}:{}' is already claimed on disk by '{holder}'",
                    params.clean_id
                ),
            )
            .with_suggestion(format!(
                "Wait for '{holder}' to release, or run `fes queue release {kb}:{} --force` to take over.",
                params.clean_id
            )));
        }
    }
    Ok(wal_lease.is_some_and(|l| l.worker_id == params.worker)
        || disk_claim.active_holder() == Some(params.worker))
}

struct RenewLockedCtx<'a> {
    params: &'a WriteThroughClaimParams<'a>,
    rel_path: &'a str,
    abs_path: &'a Path,
    orig_bytes: &'a [u8],
    live_info: &'a ClaimableEntryInfo<'a>,
    disk_claim: &'a DiskClaimState,
    ttl: u64,
}

fn renew_write_through_locked(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    ctx: &RenewLockedCtx<'_>,
    guard: &KbWriteLock,
) -> Result<ClaimLeaseOutcome, FesError> {
    let kb = ctx.params.handle.name();
    ensure_renewable_claim_state(kb, ctx.params.clean_id, ctx.live_info, "claim")?;
    let key = ctx.params.handle.lease_key(ctx.params.clean_id);
    let mut out = index.claim_lease(&key, ctx.params.worker, ctx.params.run_id, ctx.ttl)?;
    out.renewed = true;
    let is_meta = matches!(
        ctx.disk_claim,
        DiskClaimState::Active {
            from_meta: true,
            ..
        }
    );
    if !is_meta || ctx.live_info.slots.write_through {
        let eff_run_id = ctx.params.run_id.or_else(|| ctx.disk_claim.active_run_id());
        apply_claim_on_disk_locked(
            scoped,
            index,
            &WriteThroughApplyCtx {
                handle: ctx.params.handle,
                clean_id: ctx.params.clean_id,
                rel_path: ctx.rel_path,
                abs_path: ctx.abs_path,
                orig_bytes: ctx.orig_bytes,
                info: ctx.live_info,
                worker: ctx.params.worker,
                run_id: eff_run_id,
                expires_at: out.lease.expires_at,
                meta_action: if is_meta { "renewed" } else { "claimed" },
            },
            guard,
        )?;
    }
    Ok(out)
}

/// Atomically claims (or renews) an entry in write-through / `--durable` mode under `KbWriteLock`.
///
/// Serializes competing workers across distinct `FES2_CACHE_DIR` caches by holding the KB's
/// on-disk `.kb/.write.lock` across live file read, conflict check, CAS patch, and `.kb/meta/`
/// append.
pub(crate) fn claim_write_through_locked(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    params: &WriteThroughClaimParams<'_>,
) -> Result<ClaimLeaseOutcome, FesError> {
    scoped.require_capability(params.handle.name(), Capability::Write)?;
    let kb = params.handle.name();
    let rel_path = index.entry_rel_path(kb, params.clean_id).ok_or_else(|| {
        FesError::new(
            ErrorCode::NotFound,
            format!("entry '{kb}:{}' not found in index", params.clean_id),
        )
    })?;
    let abs_path = resolve_contained_md_path(params.handle, &rel_path, "write-through claim")?;
    let guard = KbWriteLock::acquire(params.handle)?;
    reconcile_pending_deletes_locked(params.handle)?;

    let (orig_bytes, live_info) =
        load_live_entry_under_lock(params.handle, params.clean_id, &rel_path, &abs_path)?;
    if live_info.tspec.is_status_settled(&live_info.disk_status) {
        return Err(FesError::new(
            ErrorCode::TransitionDenied,
            format!(
                "cannot claim '{kb}:{}': entry is in settled status '{}'",
                params.clean_id, live_info.disk_status
            ),
        )
        .with_suggestion("Settled items cannot be leased; pick an item from `fes queue ready`."));
    }

    let ttl = live_info.slots.effective_ttl_secs(params.ttl_secs);
    let key = params.handle.lease_key(params.clean_id);
    let wal_lease = index.active_lease_for(&key)?;
    let live_assignee =
        current_assignee_from_fields(&live_info.fields, &live_info.slots.assignee_field);
    let disk_claim = inspect_disk_claim_state(&DiskClaimQuery {
        handle: params.handle,
        tspec: live_info.tspec,
        slots: &live_info.slots,
        clean_id: params.clean_id,
        disk_status: &live_info.disk_status,
        current_assignee: live_assignee,
        enforce_frontmatter_holder: true,
    });

    if check_write_through_conflicts(kb, params, wal_lease.as_ref(), &disk_claim)? {
        return renew_write_through_locked(
            scoped,
            index,
            &RenewLockedCtx {
                params,
                rel_path: &rel_path,
                abs_path: &abs_path,
                orig_bytes: &orig_bytes,
                live_info: &live_info,
                disk_claim: &disk_claim,
                ttl,
            },
            &guard,
        );
    }

    let reclaim_expired = matches!(disk_claim, DiskClaimState::Expired { .. });
    enforce_claim_readiness_gates_with_reclaim(
        scoped,
        index,
        params.handle,
        params.clean_id,
        &live_info,
        reclaim_expired,
    )?;

    let out = if params.allow_same_worker_renewal {
        index.claim_lease(&key, params.worker, params.run_id, ttl)?
    } else {
        ClaimLeaseOutcome {
            lease: index.claim_lease_if_unleased(&key, params.worker, params.run_id, ttl)?,
            renewed: false,
        }
    };
    let apply_res = apply_claim_on_disk_locked(
        scoped,
        index,
        &WriteThroughApplyCtx {
            handle: params.handle,
            clean_id: params.clean_id,
            rel_path: &rel_path,
            abs_path: &abs_path,
            orig_bytes: &orig_bytes,
            info: &live_info,
            worker: params.worker,
            run_id: params.run_id,
            expires_at: out.lease.expires_at,
            meta_action: "claimed",
        },
        &guard,
    );
    if let Err(err) = apply_res {
        if !out.renewed {
            let _ = index.release_lease(&key, Some(params.worker));
        }
        return Err(err);
    }
    Ok(out)
}

/// Releases an active or expired durable / write-through claim atomically under `KbWriteLock`.
/// Returns `Ok(true)` if an on-disk claim was released, `Ok(false)` if none existed on disk.
pub(crate) fn release_disk_claim_locked(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    params: &WriteThroughReleaseParams<'_>,
) -> Result<bool, FesError> {
    let kb = params.handle.name();
    let rel_path = index.entry_rel_path(kb, params.clean_id).ok_or_else(|| {
        FesError::new(
            ErrorCode::NotFound,
            format!("entry '{kb}:{}' not found in index", params.clean_id),
        )
    })?;
    let abs_path = resolve_contained_md_path(params.handle, &rel_path, "release claim")?;
    let guard = KbWriteLock::acquire(params.handle)?;
    reconcile_pending_deletes_locked(params.handle)?;

    let (_, live_info) =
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
    let (prev_holder, record_meta) = match disk_claim {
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
            (holder, from_meta || live_info.slots.write_through)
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
            (previous_holder, true)
        }
        DiskClaimState::Unclaimed => return Ok(false),
    };

    scoped.require_capability(kb, Capability::Write)?;
    let ops = durable_release_patch_ops(
        live_info.tspec,
        &live_info.slots,
        &live_info.disk_status,
        &live_info.fields,
        &prev_holder,
    );
    if !ops.is_empty() {
        exec_patch_locked(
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
        crate::ops_meta::append_meta_record_line(params.handle, &eid, &record)?;
        index.sync_kb(&params.handle.as_disk_source())?;
    }
    Ok(true)
}

pub(crate) struct HeartbeatClaimParams<'a> {
    pub handle: &'a KbHandle,
    pub clean_id: &'a str,
    pub worker: &'a str,
    pub ttl_secs: Option<u64>,
    pub info: &'a ClaimableEntryInfo<'a>,
}

/// Refreshes an active WAL lease (or re-establishes it from a durable on-disk claim)
/// and updates `.kb/meta/` `durable_claim` expiry when a durable/write-through claim is active.
pub(crate) fn heartbeat_claim_with_durable_refresh(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    params: &HeartbeatClaimParams<'_>,
) -> Result<LeaseRecord, FesError> {
    let kb = params.handle.name();
    let ttl = params.info.slots.effective_ttl_secs(params.ttl_secs);
    let current_assignee =
        current_assignee_from_fields(&params.info.fields, &params.info.slots.assignee_field);
    let disk_claim = inspect_disk_claim_state(&DiskClaimQuery {
        handle: params.handle,
        tspec: params.info.tspec,
        slots: &params.info.slots,
        clean_id: params.clean_id,
        disk_status: &params.info.disk_status,
        current_assignee,
        enforce_frontmatter_holder: false,
    });
    let key = params.handle.lease_key(params.clean_id);
    if index.active_lease_for(&key)?.is_some() {
        let updated = index.heartbeat_lease(&key, params.worker, ttl)?;
        if disk_claim.active_holder() == Some(params.worker)
            && scoped.permits(kb, Capability::Write)
        {
            let run_id = updated
                .run_id
                .as_deref()
                .or_else(|| disk_claim.active_run_id());
            crate::ops_queue_durable::record_durable_claim_renewed_meta(
                params.handle,
                index,
                params.clean_id,
                params.worker,
                run_id,
                updated.expires_at,
            )?;
        }
        return Ok(updated);
    }
    match disk_claim {
        DiskClaimState::Active { holder, .. } if holder != params.worker => Err(FesError::new(
            ErrorCode::LeaseHeld,
            format!(
                "cannot heartbeat '{kb}:{}': durable claim held by '{holder}', not '{}'",
                params.clean_id, params.worker
            ),
        )
        .with_suggestion(format!(
            "Wait for '{holder}' to release, or run `fes queue release {kb}:{} --force`.",
            params.clean_id
        ))),
        DiskClaimState::Active { run_id, .. } => {
            ensure_renewable_claim_state(kb, params.clean_id, params.info, "heartbeat")?;
            let restored = index
                .claim_lease(&key, params.worker, run_id.as_deref(), ttl)?
                .lease;
            if scoped.permits(kb, Capability::Write) {
                crate::ops_queue_durable::record_durable_claim_renewed_meta(
                    params.handle,
                    index,
                    params.clean_id,
                    params.worker,
                    run_id.as_deref(),
                    restored.expires_at,
                )?;
            }
            Ok(restored)
        }
        DiskClaimState::Expired { .. } | DiskClaimState::Unclaimed => {
            index.heartbeat_lease(&key, params.worker, ttl)
        }
    }
}
