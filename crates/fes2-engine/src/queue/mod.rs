//! The work queue over claimable entries: board, ready list, claim, heartbeat, release and transition.

pub(crate) mod asks_rules;
pub(crate) mod blockers;
pub(crate) mod board;
pub(crate) mod collect;
pub(crate) mod durable;
pub(crate) mod durable_index;
pub(crate) mod exclusions;
pub(crate) mod gates;
pub(crate) mod inspect;
pub(crate) mod pull_orient;
pub(crate) mod readiness;
pub(crate) mod rollback;
pub(crate) mod rules;
pub(crate) mod slots;
pub(crate) mod unpark;
pub(crate) mod work_log;
pub(crate) mod workflows;
pub(crate) mod write_through;
pub(crate) mod write_through_lifecycle;

use crate::authz::ScopedLibrary;
use crate::lease_scope::{lease_outcome, local_lease_warnings};
use crate::queue::board::project_board_lanes;
use crate::queue::collect::{collect_queue, sort_queue_items, target_handles};
use crate::queue::durable::{
    latest_durable_claim_meta_holder, record_durable_claim_released_meta, DurableReleaseMeta,
};
use crate::queue::gates::{
    claim_entry_with_gates, effective_worker, ensure_lease_owner_or_force, require_claimable_entry,
    validate_keep_lease_transition, ClaimGateParams, LeaseOwnerCheck,
};
use crate::queue::readiness::ready_items;
use crate::queue::work_log::{append_transition_work_log, TransitionLogParams};
use crate::queue::write_through::{
    heartbeat_claim_with_durable_refresh, release_disk_claim_locked, HeartbeatClaimParams,
    WriteThroughReleaseParams,
};
use crate::read::{locate_entry, locate_leased_entry};
use crate::write::lock::exec_patch_for_expected_id;
use fes2_index::SqliteIndex;
use fes2_model::{
    is_default_settled_status, Capability, EntryKey, ErrorCode, FesError, LeaseOutcome, PatchOp,
    PatchRequest, QueryRequest, QueueBoardOutcome, QueueBoardRequest, QueueClaimRequest,
    QueueHeartbeatRequest, QueueItem, QueuePulseOutcome, QueuePulseRequest, QueueReadyOutcome,
    QueueReadyRequest, QueueReleaseRequest, QueueTransitionRequest,
};
use std::collections::{BTreeMap, HashMap, HashSet};

const DEFAULT_BOARD_LANE_LIMIT: usize = 20;

fn is_board_item_settled(
    item: &QueueItem,
    settled_by_type: &HashMap<(String, String), Vec<String>>,
) -> bool {
    if item.lease.is_some()
        || !item
            .effective_status
            .eq_ignore_ascii_case(&item.disk_status)
    {
        return false;
    }
    match settled_by_type.get(&(item.kb.clone(), item.entry_type.clone())) {
        Some(settled) if !settled.is_empty() => settled
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&item.disk_status)),
        _ => is_default_settled_status(&item.disk_status),
    }
}

pub fn exec_queue_board(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueueBoardRequest,
) -> Result<QueueBoardOutcome, FesError> {
    let handles = target_handles(scoped, req.kb.as_deref())?;
    let collected = collect_queue(scoped, index, req.kb.as_deref())?;
    let ready_count = ready_items(&collected, scoped, index, false)?.len();
    let proposed_count = collected
        .items
        .iter()
        .filter(|i| i.disk_status.eq_ignore_ascii_case("proposed"))
        .count();

    let board_items: Vec<QueueItem> = if req.include_settled {
        collected.items
    } else {
        collected
            .items
            .into_iter()
            .filter(|item| !is_board_item_settled(item, &collected.settled_by_type))
            .collect()
    };

    let (mut lane_order, mut lanes) =
        project_board_lanes(scoped, &handles, board_items, req.include_settled);
    if let Some(want_lane) = req.lane.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        lanes.retain(|name, _| name.eq_ignore_ascii_case(want_lane));
        lane_order.retain(|name| name.eq_ignore_ascii_case(want_lane));
    }

    let mut lane_totals = BTreeMap::new();
    let effective_limit = req.limit.unwrap_or(DEFAULT_BOARD_LANE_LIMIT);
    for (lane_name, items) in &mut lanes {
        sort_queue_items(items);
        lane_totals.insert(lane_name.clone(), items.len());
        if req.summary {
            items.clear();
        } else if effective_limit > 0 && items.len() > effective_limit {
            items.truncate(effective_limit);
        }
    }

    let warnings = local_lease_warnings(scoped, &collected.active_leases);
    Ok(QueueBoardOutcome {
        library: scoped.library_name().to_owned(),
        lane_order,
        lanes,
        lane_totals,
        summary: req.summary,
        active_leases: collected.active_leases,
        ready_count,
        proposed_count,
        warnings,
    })
}

/// The entries that pass the request's filters (`None` when it has none), and whether a `graph.*`
/// filter stopped at its visit cap.
fn resolve_ready_filter_matches(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueueReadyRequest,
) -> Result<(Option<HashSet<EntryKey>>, bool), FesError> {
    if req.entry_types.is_empty() && req.tags.is_empty() && req.where_clauses.is_empty() {
        return Ok((None, false));
    }
    let scope = scoped.read_scope();
    let mut query_req = QueryRequest {
        kbs: req.kb.iter().cloned().collect(),
        entry_type: (req.entry_types.len() == 1).then(|| req.entry_types[0].clone()),
        entry_types: req.entry_types.clone(),
        tag: (req.tags.len() == 1).then(|| req.tags[0].clone()),
        tags: req.tags.clone(),
        where_clauses: req.where_clauses.clone(),
        limit: index.total_entries_in_scope(&scope)?.max(1),
        ..QueryRequest::default()
    };
    if let Some(expanded_types) =
        crate::read::query_types::resolve_and_validate_query_types(scoped, index, &query_req)?
    {
        query_req.entry_type = None;
        query_req.entry_types = expanded_types;
    }
    let sem = fes2_index::SemanticQueryContext::default();
    let out = crate::read::run_scoped_query(scoped, index, &scope, &query_req, &sem)?;
    let matches = out.hits.into_iter().map(|h| EntryKey::new(h.kb, h.id));
    Ok((Some(matches.collect()), out.graph_truncated))
}

pub fn exec_queue_ready(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueueReadyRequest,
) -> Result<QueueReadyOutcome, FesError> {
    let collected = collect_queue(scoped, index, req.kb.as_deref())?;
    let (allowed_refs, graph_truncated) = resolve_ready_filter_matches(scoped, index, req)?;
    let mut ready: Vec<QueueItem> =
        ready_items(&collected, scoped, index, req.include_future_retest)?
            .into_iter()
            .filter(|i| {
                allowed_refs
                    .as_ref()
                    .is_none_or(|set| set.contains(&EntryKey::new(i.kb.clone(), i.id.clone())))
            })
            .cloned()
            .collect();
    crate::queue::rules::apply_queue_item_filters(
        &mut ready,
        index,
        &scoped.read_scope(),
        &req.exclude_prefixes,
        req.leaf_only,
    )?;
    sort_queue_items(&mut ready);
    let total_ready = ready.len();
    if req.limit > 0 && ready.len() > req.limit {
        ready.truncate(req.limit);
    }
    let handles = target_handles(scoped, req.kb.as_deref())?;
    Ok(QueueReadyOutcome {
        library: scoped.library_name().to_owned(),
        total_ready,
        items: ready,
        skipped_files: crate::read::skipped::list_skipped_files(index, handles)?,
        graph_truncated,
    })
}

pub fn exec_queue_claim(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueueClaimRequest,
) -> Result<LeaseOutcome, FesError> {
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Claim)?;
    let worker = effective_worker(Some(&req.worker_id), scoped);
    let claimed = claim_entry_with_gates(
        scoped,
        index,
        &ClaimGateParams {
            handle,
            clean_id: &clean_id,
            rel_path: Some(&rel_path),
            worker,
            run_id: req.run_id.as_deref(),
            ttl_secs: req.ttl_secs,
            durable: req.durable,
        },
    )?;
    let action = if claimed.renewed {
        "renewed"
    } else {
        "claimed"
    };
    let mut out = lease_outcome(scoped, handle, clean_id, action, Some(claimed.lease));
    out.warnings = local_lease_warnings(scoped, &out.lease);
    Ok(out)
}

pub fn exec_queue_heartbeat(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueueHeartbeatRequest,
) -> Result<LeaseOutcome, FesError> {
    let worker = effective_worker(Some(&req.worker_id), scoped);
    let (handle, clean_id, rel_path) =
        locate_leased_entry(scoped, index, req.kb.as_deref(), &req.id, worker)?;
    let info = require_claimable_entry(handle, index, &clean_id, Some(&rel_path))?;
    if info.tspec.is_status_settled(&info.disk_status) {
        return Err(FesError::new(
            ErrorCode::TransitionDenied,
            format!(
                "cannot heartbeat '{}:{clean_id}': entry is in settled status '{}'",
                handle.name(),
                info.disk_status
            ),
        )
        .with_suggestion("Settled items cannot be leased or heartbeated."));
    }
    let lease = heartbeat_claim_with_durable_refresh(
        scoped,
        index,
        &HeartbeatClaimParams {
            handle,
            clean_id: &clean_id,
            rel_path: Some(&rel_path),
            worker,
            ttl_secs: req.ttl_secs,
            info: &info,
        },
    )?;
    Ok(lease_outcome(
        scoped,
        handle,
        clean_id,
        "heartbeat",
        Some(lease),
    ))
}

pub fn exec_queue_release(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueueReleaseRequest,
) -> Result<LeaseOutcome, FesError> {
    let caller = effective_worker(req.worker_id.as_deref(), scoped);
    let kb = req.kb.as_deref();
    // `--force` may end another worker's lease, so the caller's own lease does not vouch for it.
    let (handle, clean_id, rel_path) = if req.force {
        locate_entry(scoped, index, kb, &req.id, Capability::Claim)?
    } else {
        locate_leased_entry(scoped, index, kb, &req.id, caller)?
    };
    let info = require_claimable_entry(handle, index, &clean_id, Some(&rel_path))?;
    let _ = ensure_lease_owner_or_force(
        &LeaseOwnerCheck {
            handle,
            clean_id: &clean_id,
            caller,
            force: req.force,
            action_label: "release lease on",
            info: &info,
        },
        index,
    )?;
    let removed_durable = release_disk_claim_locked(
        scoped,
        index,
        &WriteThroughReleaseParams {
            handle,
            clean_id: &clean_id,
            rel_path: Some(&rel_path),
            caller,
            force: req.force,
        },
    )?;
    let key = handle.lease_key(&clean_id);
    let owner_check =
        (!req.force && !info.slots.write_through && !removed_durable).then_some(caller);
    let removed_wal = index.release_lease(&key, owner_check)?;
    let action = if removed_durable || (!info.slots.write_through && removed_wal) {
        "released"
    } else {
        "noop"
    };
    Ok(lease_outcome(scoped, handle, clean_id, action, None))
}

pub fn exec_queue_transition(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueueTransitionRequest,
) -> Result<LeaseOutcome, FesError> {
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Write)?;
    let info = require_claimable_entry(handle, index, &clean_id, Some(&rel_path))?;
    let caller = effective_worker(req.worker_id.as_deref(), scoped);
    let durable_holder = ensure_lease_owner_or_force(
        &LeaseOwnerCheck {
            handle,
            clean_id: &clean_id,
            caller,
            force: req.force,
            action_label: "transition",
            info: &info,
        },
        index,
    )?;
    let key = handle.lease_key(&clean_id);
    let has_wal_lease = index.active_lease_for(&key)?.is_some();
    let left_in_progress = !req
        .to_status
        .eq_ignore_ascii_case(&info.slots.effective_in_progress_state);
    if !req.release_lease {
        validate_keep_lease_transition(
            handle.name(),
            &clean_id,
            &info,
            &req.to_status,
            has_wal_lease,
            durable_holder.is_some(),
        )?;
    }
    let state_field = info.slots.state_field.clone();
    let from_status = info.disk_status.clone();
    let (_, raw_id_or_path) = fes2_model::split_entry_ref(&req.id);
    let write_out = exec_patch_for_expected_id(
        scoped,
        index,
        &PatchRequest {
            kb: Some(handle.name().to_owned()),
            id: raw_id_or_path.to_owned(),
            expect_hash: req.expect_hash.clone(),
            reason: req.reason.clone(),
            ops: vec![PatchOp::Set {
                field: state_field,
                value: serde_json::Value::String(req.to_status.clone()),
            }],
            ..PatchRequest::default()
        },
        &clean_id,
    )?;
    if write_out.changed || from_status != req.to_status {
        append_transition_work_log(
            handle,
            index,
            &TransitionLogParams {
                actor: caller,
                id: &clean_id,
                from_status: &from_status,
                to_status: &req.to_status,
                reason: req.reason.as_deref(),
            },
        )?;
    }
    if req.release_lease {
        let _ = index.release_lease(&key, (!req.force).then_some(caller))?;
    }
    if req.release_lease || (left_in_progress && !has_wal_lease) {
        let stale_holder = durable_holder.or_else(|| {
            left_in_progress
                .then(|| latest_durable_claim_meta_holder(handle, &clean_id))
                .flatten()
        });
        if let Some(prev_holder) = stale_holder.as_deref() {
            let meta = DurableReleaseMeta {
                clean_id: &clean_id,
                caller,
                previous_holder: prev_holder,
                force: req.force,
            };
            record_durable_claim_released_meta(handle, index, &meta)?;
        }
    }
    let lease = index.active_lease_for(&key)?;
    let action = format!("transition:{}", req.to_status);
    Ok(lease_outcome(scoped, handle, clean_id, action, lease))
}

pub fn exec_queue_pulse(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueuePulseRequest,
) -> Result<QueuePulseOutcome, FesError> {
    let collected = collect_queue(scoped, index, req.kb.as_deref())?;
    let mut proposed: Vec<QueueItem> = collected
        .items
        .into_iter()
        .filter(|i| i.disk_status.eq_ignore_ascii_case("proposed"))
        .collect();
    sort_queue_items(&mut proposed);

    let kb_names: Vec<String> = target_handles(scoped, req.kb.as_deref())?
        .into_iter()
        .map(|h| h.name().to_owned())
        .collect();
    let recent_meta = index.query_recent_meta_records(&kb_names, req.since, req.limit)?;

    Ok(QueuePulseOutcome {
        library: scoped.library_name().to_owned(),
        active_leases: collected.active_leases,
        proposed,
        recent_meta,
    })
}
