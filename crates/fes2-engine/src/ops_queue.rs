use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_queue_durable::{
    latest_durable_claim_meta_holder, record_durable_claim_released_meta, DurableReleaseMeta,
};
use crate::ops_queue_gates::{
    claim_entry_with_gates, effective_worker, ensure_lease_owner_or_force, require_claimable_entry,
    validate_keep_lease_transition, ClaimGateParams, LeaseOwnerCheck,
};
use crate::ops_queue_helpers::{
    append_transition_work_log, claimable_slots_for, has_unresolved_blocker, is_item_ready,
    project_board_lanes, rules::build_queue_item_from_row, ClaimableSlots, CollectedQueue,
    TransitionLogParams,
};
use crate::ops_queue_write_through::{
    heartbeat_claim_with_durable_refresh, release_disk_claim_locked, HeartbeatClaimParams,
    WriteThroughReleaseParams,
};
use crate::ops_read::locate_entry;
use crate::ops_write_lock::exec_patch_for_expected_id;
use fes2_index::{list_entries_with_epistemic_by_types, SqliteIndex};
use fes2_model::{
    is_default_settled_status, Capability, ErrorCode, FesError, LeaseOutcome, LeaseRecord, PatchOp,
    PatchRequest, QueryRequest, QueueBoardOutcome, QueueBoardRequest, QueueClaimRequest,
    QueueHeartbeatRequest, QueueItem, QueuePulseOutcome, QueuePulseRequest, QueueReadyOutcome,
    QueueReadyRequest, QueueReleaseRequest, QueueTransitionRequest,
};
use std::collections::{BTreeMap, HashMap, HashSet};

const DEFAULT_BOARD_LANE_LIMIT: usize = 20;

pub(crate) fn target_handles<'a>(
    scoped: &ScopedLibrary<'a>,
    kb_opt: Option<&str>,
) -> Result<Vec<&'a KbHandle>, FesError> {
    if let Some(kb) = kb_opt {
        Ok(vec![scoped.resolve_kb_for(Some(kb), Capability::Read)?])
    } else {
        Ok(scoped.authorized_handles(Capability::Read))
    }
}

fn register_kb_queue_types(
    h: &KbHandle,
    settled_by_type: &mut HashMap<(String, String), Vec<String>>,
    slots_by_type: &mut HashMap<(String, String), ClaimableSlots>,
) -> Vec<String> {
    let mut relevant_types = Vec::new();
    for (tname, tspec) in &h.schema().types {
        if let Some(slots) = claimable_slots_for(tspec) {
            for sp in h.schema().type_and_aliases(tname) {
                settled_by_type.insert((h.name().to_owned(), sp.to_owned()), slots.settled.clone());
                slots_by_type.insert((h.name().to_owned(), sp.to_owned()), slots.clone());
                relevant_types.push(sp.to_owned());
            }
        } else if let Some(sm) = &tspec.state_machine {
            for sp in h.schema().type_and_aliases(tname) {
                settled_by_type.insert((h.name().to_owned(), sp.to_owned()), sm.settled.clone());
                relevant_types.push(sp.to_owned());
            }
        }
    }
    relevant_types
}

pub(crate) fn collect_queue(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    kb_opt: Option<&str>,
) -> Result<CollectedQueue, FesError> {
    let handles = target_handles(scoped, kb_opt)?;
    let kb_roots: Vec<(&str, &str)> = handles.iter().map(|h| (h.root_key(), h.name())).collect();
    let kb_names: Vec<&str> = handles.iter().map(|h| h.name()).collect();
    let active_leases = index.list_active_leases_for_roots(&kb_roots)?;
    let durable_claims = index.list_durable_claims_for_kbs(&kb_names)?;
    let lease_map: HashMap<(String, String), LeaseRecord> = active_leases
        .iter()
        .map(|l| ((l.kb.clone(), l.id.clone()), l.clone()))
        .collect();

    let mut settled_by_type = HashMap::new();
    let mut slots_by_type = HashMap::new();
    let mut status_by_ref = HashMap::new();
    let mut depends_on_by_ref = HashMap::new();
    let mut parked_by_ref = HashMap::new();
    let mut excluded_by_ref = HashMap::new();
    let mut items = Vec::new();

    let mut valid_leases: HashSet<(String, String)> = HashSet::new();
    for h in handles {
        let relevant_types = register_kb_queue_types(h, &mut settled_by_type, &mut slots_by_type);
        if relevant_types.is_empty() {
            continue;
        }
        let scope = scoped.read_scope();
        for row in list_entries_with_epistemic_by_types(index, h.name(), &relevant_types, &scope)? {
            let key = (h.name().to_owned(), row.entry_type.clone());
            if let Some(slots) = slots_by_type.get(&key) {
                let eid = row.id.clone();
                let etype = row.entry_type.clone();
                let lease = lease_map.get(&(h.name().to_owned(), eid.clone())).cloned();
                let indexed_claim = durable_claims.get(&(h.name().to_owned(), eid.clone()));
                let built = build_queue_item_from_row(h, row, slots, lease, indexed_claim);
                if built.item.lease.is_some() {
                    valid_leases.insert((h.name().to_owned(), eid.clone()));
                }
                status_by_ref.insert(
                    (h.name().to_owned(), eid.clone()),
                    (etype, built.item.disk_status.clone()),
                );
                if !built.depends_on.is_empty() {
                    depends_on_by_ref.insert((h.name().to_owned(), eid.clone()), built.depends_on);
                }
                if let Some(parked) = built.parked_awaiting {
                    parked_by_ref.insert((h.name().to_owned(), eid.clone()), parked);
                }
                if !built.exclusion_reasons.is_empty() {
                    excluded_by_ref.insert((h.name().to_owned(), eid), built.exclusion_reasons);
                }
                items.push(built.item);
            } else if let Some(sm) = h
                .schema()
                .get_type_spec(&row.entry_type)
                .and_then(|t| t.state_machine.as_ref())
            {
                let fields: serde_json::Map<String, serde_json::Value> =
                    serde_json::from_str(&row.fields_json).unwrap_or_default();
                if let Some(status) = fields.get(&sm.field).and_then(serde_json::Value::as_str) {
                    status_by_ref.insert(
                        (h.name().to_owned(), row.id),
                        (row.entry_type, status.to_owned()),
                    );
                }
            }
        }
    }

    let active_leases: Vec<LeaseRecord> = active_leases
        .into_iter()
        .filter(|l| valid_leases.contains(&(l.kb.clone(), l.id.clone())))
        .collect();

    let mut collected = CollectedQueue {
        items,
        settled_by_type,
        slots_by_type,
        status_by_ref,
        depends_on_by_ref,
        parked_by_ref,
        excluded_by_ref,
        active_leases,
        durable_claims,
    };
    let blocked_flags: Vec<bool> = collected
        .items
        .iter()
        .map(|i| has_unresolved_blocker(i, &collected, scoped, index))
        .collect();
    for (item, is_blocked) in collected.items.iter_mut().zip(blocked_flags) {
        item.blocked = is_blocked;
    }

    Ok(collected)
}

fn priority_sort_key(priority: Option<&str>) -> (u8, f64) {
    let Some(raw) = priority.map(str::trim).filter(|s| !s.is_empty()) else {
        return (4, f64::INFINITY);
    };
    match raw.to_ascii_lowercase().as_str() {
        "critical" => (0, f64::INFINITY),
        "high" => (1, f64::INFINITY),
        "medium" => (2, f64::INFINITY),
        "low" => (3, f64::INFINITY),
        _ => match raw.parse::<f64>() {
            Ok(n) if n.is_finite() => {
                let bucket = if n >= 9.0 {
                    0
                } else if n >= 7.0 {
                    1
                } else if n >= 5.0 {
                    2
                } else {
                    3
                };
                (bucket, -n)
            }
            _ => (4, f64::INFINITY),
        },
    }
}

pub(crate) fn sort_queue_items(items: &mut [QueueItem]) {
    items.sort_by(|a, b| {
        let (ab, an) = priority_sort_key(a.priority.as_deref());
        let (bb, bn) = priority_sort_key(b.priority.as_deref());
        ab.cmp(&bb)
            .then_with(|| an.total_cmp(&bn))
            .then_with(|| {
                let ra = a.rank.unwrap_or(f64::MAX);
                let rb = b.rank.unwrap_or(f64::MAX);
                ra.total_cmp(&rb)
            })
            .then_with(|| a.kb.cmp(&b.kb))
            .then_with(|| a.id.cmp(&b.id))
    });
}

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
    let ready_count = collected
        .items
        .iter()
        .filter(|i| is_item_ready(i, &collected, scoped, index, false))
        .count();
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

    Ok(QueueBoardOutcome {
        library: scoped.library_name().to_owned(),
        lane_order,
        lanes,
        lane_totals,
        summary: req.summary,
        active_leases: collected.active_leases,
        ready_count,
        proposed_count,
    })
}

fn resolve_ready_filter_matches(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueueReadyRequest,
) -> Result<Option<HashSet<(String, String)>>, FesError> {
    if req.entry_types.is_empty() && req.tags.is_empty() && req.where_clauses.is_empty() {
        return Ok(None);
    }
    let scope = scoped.read_scope();
    let mut query_req = QueryRequest {
        kbs: req.kb.iter().cloned().collect(),
        entry_type: (req.entry_types.len() == 1).then(|| req.entry_types[0].clone()),
        entry_types: req.entry_types.clone(),
        tag: (req.tags.len() == 1).then(|| req.tags[0].clone()),
        tags: req.tags.clone(),
        where_clauses: req.where_clauses.clone(),
        limit: index.total_entries_in_scope(&scope).max(1),
        ..QueryRequest::default()
    };
    if let Some(expanded_types) =
        crate::ops_read_locate::resolve_and_validate_query_types(scoped, index, &query_req)?
    {
        query_req.entry_type = None;
        query_req.entry_types = expanded_types;
    }
    let sem = fes2_index::SemanticQueryContext::default();
    let out = crate::ops_read::run_scoped_query(scoped, index, &scope, &query_req, &sem)?;
    Ok(Some(out.hits.into_iter().map(|h| (h.kb, h.id)).collect()))
}

pub fn exec_queue_ready(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueueReadyRequest,
) -> Result<QueueReadyOutcome, FesError> {
    let collected = collect_queue(scoped, index, req.kb.as_deref())?;
    let allowed_refs = resolve_ready_filter_matches(scoped, index, req)?;
    let mut ready: Vec<QueueItem> = collected
        .items
        .iter()
        .filter(|i| is_item_ready(i, &collected, scoped, index, req.include_future_retest))
        .filter(|i| {
            allowed_refs
                .as_ref()
                .is_none_or(|set| set.contains(&(i.kb.clone(), i.id.clone())))
        })
        .cloned()
        .collect();
    crate::ops_queue_helpers::rules::apply_queue_item_filters(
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
    Ok(QueueReadyOutcome {
        library: scoped.library_name().to_owned(),
        total_ready,
        items: ready,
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
    Ok(LeaseOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        action: action.to_owned(),
        lease: Some(claimed.lease),
    })
}

pub fn exec_queue_heartbeat(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueueHeartbeatRequest,
) -> Result<LeaseOutcome, FesError> {
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Claim)?;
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
    let worker = effective_worker(Some(&req.worker_id), scoped);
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
    Ok(LeaseOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        action: "heartbeat".to_owned(),
        lease: Some(lease),
    })
}

pub fn exec_queue_release(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueueReleaseRequest,
) -> Result<LeaseOutcome, FesError> {
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Claim)?;
    let info = require_claimable_entry(handle, index, &clean_id, Some(&rel_path))?;
    let caller = effective_worker(req.worker_id.as_deref(), scoped);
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
    Ok(LeaseOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        action: action.to_owned(),
        lease: None,
    })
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
    Ok(LeaseOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        action: format!("transition:{}", req.to_status),
        lease,
    })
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
