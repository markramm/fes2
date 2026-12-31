//! Claims an entry by writing the claim to the KB's files: state and assignee in frontmatter, and
//! a record in `.kb/meta/`.
//!
//! The KB write lock is held from reading the file to appending the record, so two workers with
//! separate cache directories cannot both claim the entry.

pub(crate) use super::write_through_lifecycle::{
    heartbeat_claim_with_durable_refresh, release_disk_claim_locked, HeartbeatClaimParams,
    WriteThroughReleaseParams,
};

use crate::authz::ScopedLibrary;
use crate::files::lock::KbWriteLock;
use crate::lease_scope::claimed_in_other_worktree;
use crate::library::KbHandle;
use crate::queue::durable::{
    build_claim_meta_record, can_set_in_progress_state, inspect_disk_claim_state,
    latest_durable_claim_released_after, DiskClaimQuery, DiskClaimState,
};
use crate::queue::gates::{
    enforce_claim_readiness_gates, ensure_renewable_claim_state, ClaimableEntryInfo,
};
use crate::queue::rollback::UnrecordedPatch;
use crate::queue::slots::claimable_slots_for;
use crate::write::lock::resolve_locked_write_through_path;
use crate::write::paths::resolve_contained_md_path;
use crate::write::{exec_patch_locked, LockedPatchTarget};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use fes2_index::{ClaimLeaseOutcome, SqliteIndex};
use fes2_model::{
    param_bounds::validate_lease_ttl_secs, Capability, EntryId, ErrorCode, FesError, LeaseRecord,
    PatchOp, PatchRequest,
};
use fes2_patch::{compute_blake3_hex, parse_entry_lenient};
use serde_json::Value;
use std::path::Path;

pub(crate) struct WriteThroughClaimParams<'a> {
    pub handle: &'a KbHandle,
    pub clean_id: &'a str,
    pub rel_path: Option<&'a str>,
    pub worker: &'a str,
    pub run_id: Option<&'a str>,
    pub ttl_secs: Option<u64>,
    pub allow_same_worker_renewal: bool,
}

pub(super) fn compute_planned_expiry(ttl_secs: u64) -> Result<DateTime<Utc>, FesError> {
    let valid_ttl = validate_lease_ttl_secs(ttl_secs)?;
    let ttl_i64 = i64::try_from(valid_ttl).map_err(|_| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("lease ttl_secs {ttl_secs} out of range"),
        )
    })?;
    let delta = Duration::try_seconds(ttl_i64).ok_or_else(|| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("lease ttl_secs {ttl_secs} out of range"),
        )
    })?;
    Utc::now().checked_add_signed(delta).ok_or_else(|| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("lease ttl_secs {ttl_secs} overflowed timestamp"),
        )
    })
}

pub(crate) fn require_claimable_entry<'a>(
    handle: &'a KbHandle,
    index: &SqliteIndex,
    clean_id: &str,
    rel_path: Option<&str>,
) -> Result<ClaimableEntryInfo<'a>, FesError> {
    let summary = match (index.get_entry_summary(handle.name(), clean_id)?, rel_path) {
        (Some(s), Some(target)) if s.rel_path != target => {
            let abs = resolve_contained_md_path(handle, target, "queue")?;
            return Ok(load_live_entry_under_lock(handle, clean_id, target, &abs)?.1);
        }
        (Some(s), _) => s,
        (None, Some(target)) => {
            let abs = resolve_contained_md_path(handle, target, "queue")?;
            return Ok(load_live_entry_under_lock(handle, clean_id, target, &abs)?.1);
        }
        (None, None) => {
            return Err(FesError::new(
                ErrorCode::NotFound,
                format!("entry '{}:{clean_id}' not found in index", handle.name()),
            ));
        }
    };
    let tspec = handle
        .schema()
        .get_type_spec(&summary.entry_type)
        .ok_or_else(|| {
            FesError::new(
                ErrorCode::ProtocolNotBound,
                format!(
                    "entry '{}:{clean_id}' has type '{}' which does not bind the 'claimable' protocol",
                    handle.name(),
                    summary.entry_type
                ),
            )
            .with_suggestion(
                "Declare `protocols.claimable` on this type in kb.yaml, or target a claimable entry.",
            )
        })?;
    let Some(slots) = claimable_slots_for(tspec) else {
        return Err(FesError::new(
            ErrorCode::ProtocolNotBound,
            format!(
                "entry '{}:{clean_id}' (type '{}') does not bind the 'claimable' protocol",
                handle.name(),
                summary.entry_type
            ),
        )
        .with_suggestion(
            "Only types binding `protocols.claimable` in kb.yaml support queue leases and queue workflow mutations.",
        ));
    };
    let fields: serde_json::Map<String, Value> =
        serde_json::from_str(&summary.fields_json).unwrap_or_default();
    let disk_status = fields
        .get(&slots.state_field)
        .and_then(Value::as_str)
        .or_else(|| fields.get("status").and_then(Value::as_str))
        .unwrap_or("open")
        .to_owned();
    Ok(ClaimableEntryInfo {
        entry_type: summary.entry_type,
        tspec,
        slots,
        fields,
        disk_status,
        content_hash: summary.content_hash,
    })
}

pub(crate) fn load_live_entry_under_lock<'a>(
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
    let tspec = handle.schema().get_type_spec(&entry_type).ok_or_else(|| {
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

pub(super) fn current_assignee_from_fields<'a>(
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
    let mut written_hash = None;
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
        written_hash = write_out.changed.then_some(write_out.content_hash);
    }

    let eid = EntryId::parse_lenient(ctx.clean_id)?;
    let record = build_claim_meta_record(ctx.meta_action, ctx.worker, ctx.run_id, ctx.expires_at);
    if let Err(err) = crate::meta::append_meta_record_line(ctx.handle, &eid, &record) {
        let Some(written_hash) = written_hash else {
            return Err(err);
        };
        let err = UnrecordedPatch {
            rel_path: ctx.rel_path,
            abs_path: ctx.abs_path,
            orig_bytes: ctx.orig_bytes,
            written_hash: &written_hash,
            action: &format!("claim by '{}'", ctx.worker),
        }
        .undo(err);
        let _ = index.sync_kb(&ctx.handle.as_disk_source());
        return Err(err);
    }
    // Disk frontmatter + `.kb/meta/` are already committed; sync SQLite best-effort so a
    // trailing cache sync failure never causes callers to drop the committed claim's lease.
    let _ = index.sync_kb(&ctx.handle.as_disk_source());
    Ok(())
}

fn reconcile_stale_wal_lease_for_claim(
    index: &mut SqliteIndex,
    params: &WriteThroughClaimParams<'_>,
    write_through: bool,
    disk_claim: &DiskClaimState,
) -> Result<Option<LeaseRecord>, FesError> {
    let key = params.handle.lease_key(params.clean_id);
    let Some(wal) = index.active_lease_for(&key)? else {
        return Ok(None);
    };
    let is_stale = if write_through {
        match disk_claim {
            DiskClaimState::Active { holder, .. } if wal.worker_id == *holder => false,
            // This checkout's files may simply not have the claim yet.
            DiskClaimState::Active { .. }
            | DiskClaimState::Expired { .. }
            | DiskClaimState::Unclaimed => {
                !claimed_in_other_worktree(params.handle, params.clean_id, &wal.worker_id)
            }
        }
    } else {
        matches!(disk_claim, DiskClaimState::Unclaimed)
            && latest_durable_claim_released_after(params.handle, params.clean_id, wal.claimed_at)
    };
    if is_stale {
        let _ = index.release_lease(&key, None);
        return Ok(None);
    }
    Ok(Some(wal))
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
                "Active lease is held by '{}'. Pass `--worker {}` to renew as that worker, wait for expiry, or run `fes queue release {kb}:{} --force` to take over.",
                existing.worker_id, existing.worker_id, params.clean_id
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
                "Durable claim is held by '{holder}'. Pass `--worker {holder}` to resume as that worker, wait for release, or run `fes queue release {kb}:{} --force` to take over.",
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
    let planned_expires = compute_planned_expiry(ctx.ttl)?;
    let is_meta = matches!(
        ctx.disk_claim,
        DiskClaimState::Active {
            from_meta: true,
            ..
        }
    );
    let eff_run_id = ctx.params.run_id.or_else(|| ctx.disk_claim.active_run_id());
    if !is_meta || ctx.live_info.slots.write_through {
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
                expires_at: planned_expires,
                meta_action: if is_meta { "renewed" } else { "claimed" },
            },
            guard,
        )?;
    }
    let key = ctx.params.handle.lease_key(ctx.params.clean_id);
    let mut out = index.claim_lease(&key, ctx.params.worker, eff_run_id, ctx.ttl)?;
    out.renewed = true;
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
    let guard = KbWriteLock::acquire(params.handle)?;
    let kb = params.handle.name();
    let (rel_path, abs_path) = resolve_locked_write_through_path(
        index,
        params.handle,
        params.clean_id,
        params.rel_path,
        "write-through claim",
    )?;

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
    let wal_lease = reconcile_stale_wal_lease_for_claim(
        index,
        params,
        live_info.slots.write_through,
        &disk_claim,
    )?;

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

    enforce_claim_readiness_gates(
        scoped,
        index,
        params.handle,
        params.clean_id,
        &live_info,
        &disk_claim,
    )?;

    let planned_expires = compute_planned_expiry(ttl)?;
    apply_claim_on_disk_locked(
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
            expires_at: planned_expires,
            meta_action: "claimed",
        },
        &guard,
    )?;

    let key = params.handle.lease_key(params.clean_id);
    if params.allow_same_worker_renewal {
        index.claim_lease(&key, params.worker, params.run_id, ttl)
    } else {
        Ok(ClaimLeaseOutcome {
            lease: index.claim_lease_if_unleased(&key, params.worker, params.run_id, ttl)?,
            renewed: false,
        })
    }
}
