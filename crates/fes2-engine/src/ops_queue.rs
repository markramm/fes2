use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_queue_durable::{
    active_durable_claim_holder, active_durable_claim_run_id, latest_durable_claim_meta_holder,
    record_durable_claim_released_meta, release_durable_claim_on_disk, DurableClaimRelease,
    DurableHolderQuery, DurableReleaseMeta,
};
use crate::ops_queue_gates::{
    claim_entry_with_gates, effective_worker, ensure_lease_owner_or_force,
    ensure_renewable_claim_state, require_claimable_entry, validate_keep_lease_transition,
    ClaimGateParams, LeaseOwnerCheck,
};
use crate::ops_queue_helpers::{
    append_transition_work_log, claimable_slots_for, extract_blocked_by, has_unresolved_blocker,
    is_item_ready, project_board_lanes, ClaimableSlots, CollectedQueue, TransitionLogParams,
};
use crate::ops_read::locate_entry;
use crate::ops_write::exec_patch;
use fes2_index::{list_entries_with_epistemic_by_types, QueueEntryRow, SqliteIndex};
use fes2_model::{
    Capability, ErrorCode, FesError, LeaseOutcome, LeaseRecord, PatchOp, PatchRequest,
    QueueBoardOutcome, QueueBoardRequest, QueueClaimRequest, QueueHeartbeatRequest, QueueItem,
    QueuePulseOutcome, QueuePulseRequest, QueueReadyOutcome, QueueReadyRequest,
    QueueReleaseRequest, QueueTransitionRequest,
};
use std::collections::HashMap;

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

fn build_queue_item_from_row(
    handle: &KbHandle,
    row: QueueEntryRow,
    slots: &ClaimableSlots,
    lease: Option<LeaseRecord>,
) -> (QueueItem, Vec<String>, Option<String>) {
    let kb_name = handle.name();
    let fields: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&row.fields_json).unwrap_or_default();
    let disk_status = fields
        .get(&slots.state_field)
        .and_then(serde_json::Value::as_str)
        .or_else(|| fields.get("status").and_then(serde_json::Value::as_str))
        .unwrap_or("open")
        .to_owned();
    let durable_claimed = lease.is_none()
        && handle
            .schema()
            .types
            .get(&row.entry_type)
            .is_some_and(|tspec| {
                let current_assignee = fields
                    .get(&slots.assignee_field)
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                active_durable_claim_holder(&DurableHolderQuery {
                    handle,
                    tspec,
                    slots,
                    clean_id: &row.id,
                    disk_status: &disk_status,
                    current_assignee,
                })
                .is_some()
            });
    let effective_status = if lease.is_some() || durable_claimed {
        slots.effective_in_progress_state.clone()
    } else {
        disk_status.clone()
    };
    let priority = fields
        .get(&slots.priority_field)
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let rank = fields
        .get(&slots.rank_field)
        .and_then(serde_json::Value::as_f64);
    let blocked_by = extract_blocked_by(&fields, &slots.blocked_by_field);
    let depends_on = extract_blocked_by(&fields, "depends_on");
    let opt_str = |k: &str| {
        fields
            .get(k)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let parked_awaiting = opt_str(&slots.parked_awaiting_field);
    let retest_after = opt_str(&slots.retest_after_field);
    let parked = parked_awaiting.is_some();

    (
        QueueItem {
            entry_ref: format!("{kb_name}:{}", row.id),
            kb: kb_name.to_owned(),
            id: row.id,
            title: row.title,
            entry_type: row.entry_type,
            disk_status,
            effective_status,
            priority,
            rank,
            blocked_by,
            depends_on: depends_on.clone(),
            blocked: false,
            parked,
            parked_awaiting: parked_awaiting.clone(),
            retest_after,
            lease,
            epistemic_state: row.epistemic_state,
        },
        depends_on,
        parked_awaiting,
    )
}

pub(crate) fn collect_queue(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    kb_opt: Option<&str>,
) -> Result<CollectedQueue, FesError> {
    let handles = target_handles(scoped, kb_opt)?;
    let kb_roots: Vec<(&str, &str)> = handles.iter().map(|h| (h.root_key(), h.name())).collect();
    let active_leases = index.list_active_leases_for_roots(&kb_roots)?;
    let lease_map: HashMap<(String, String), LeaseRecord> = active_leases
        .iter()
        .map(|l| ((l.kb.clone(), l.id.clone()), l.clone()))
        .collect();

    let mut settled_by_type = HashMap::new();
    let mut slots_by_type = HashMap::new();
    let mut status_by_ref = HashMap::new();
    let mut depends_on_by_ref = HashMap::new();
    let mut parked_by_ref = HashMap::new();
    let mut items = Vec::new();

    for h in handles {
        let mut relevant_types = Vec::new();
        for (tname, tspec) in &h.schema().types {
            if let Some(slots) = claimable_slots_for(tspec) {
                settled_by_type.insert((h.name().to_owned(), tname.clone()), slots.settled.clone());
                slots_by_type.insert((h.name().to_owned(), tname.clone()), slots);
                relevant_types.push(tname.clone());
            } else if let Some(sm) = &tspec.state_machine {
                settled_by_type.insert((h.name().to_owned(), tname.clone()), sm.settled.clone());
                relevant_types.push(tname.clone());
            }
        }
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
                let (item, deps, parked_opt) = build_queue_item_from_row(h, row, slots, lease);
                status_by_ref.insert(
                    (h.name().to_owned(), eid.clone()),
                    (etype, item.disk_status.clone()),
                );
                if !deps.is_empty() {
                    depends_on_by_ref.insert((h.name().to_owned(), eid.clone()), deps);
                }
                if let Some(parked) = parked_opt {
                    parked_by_ref.insert((h.name().to_owned(), eid), parked);
                }
                items.push(item);
            } else if let Some(sm) = h
                .schema()
                .types
                .get(&row.entry_type)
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

    let mut collected = CollectedQueue {
        items,
        settled_by_type,
        slots_by_type,
        status_by_ref,
        depends_on_by_ref,
        parked_by_ref,
        active_leases,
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

fn priority_weight(priority: Option<&str>) -> u8 {
    match priority.map(str::to_ascii_lowercase).as_deref() {
        Some("critical") => 0,
        Some("high") => 1,
        Some("medium") => 2,
        Some("low") => 3,
        _ => 4,
    }
}

pub(crate) fn sort_queue_items(items: &mut [QueueItem]) {
    items.sort_by(|a, b| {
        priority_weight(a.priority.as_deref())
            .cmp(&priority_weight(b.priority.as_deref()))
            .then_with(|| {
                let ra = a.rank.unwrap_or(f64::MAX);
                let rb = b.rank.unwrap_or(f64::MAX);
                ra.total_cmp(&rb)
            })
            .then_with(|| a.kb.cmp(&b.kb))
            .then_with(|| a.id.cmp(&b.id))
    });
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
        .filter(|i| is_item_ready(i, &collected, scoped, index))
        .count();
    let proposed_count = collected
        .items
        .iter()
        .filter(|i| i.disk_status.eq_ignore_ascii_case("proposed"))
        .count();

    let (lane_order, mut lanes) = project_board_lanes(scoped, &handles, collected.items);
    for items in lanes.values_mut() {
        sort_queue_items(items);
    }

    Ok(QueueBoardOutcome {
        library: scoped.library_name().to_owned(),
        lane_order,
        lanes,
        active_leases: collected.active_leases,
        ready_count,
        proposed_count,
    })
}

pub fn exec_queue_ready(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueueReadyRequest,
) -> Result<QueueReadyOutcome, FesError> {
    let collected = collect_queue(scoped, index, req.kb.as_deref())?;
    let mut ready: Vec<QueueItem> = collected
        .items
        .iter()
        .filter(|i| is_item_ready(i, &collected, scoped, index))
        .cloned()
        .collect();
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
    let (handle, clean_id, _) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Claim)?;
    let worker = effective_worker(Some(&req.worker_id), scoped);
    let claimed = claim_entry_with_gates(
        scoped,
        index,
        &ClaimGateParams {
            handle,
            clean_id: &clean_id,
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
    let (handle, clean_id, _) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Claim)?;
    let info = require_claimable_entry(handle, index, &clean_id)?;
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
    let key = handle.lease_key(&clean_id);
    let lease = if index.active_lease_for(&key)?.is_some() {
        index.heartbeat_lease(&key, worker, req.ttl_secs)?
    } else {
        let current_assignee = info
            .fields
            .get(&info.slots.assignee_field)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match active_durable_claim_holder(&DurableHolderQuery {
            handle,
            tspec: info.tspec,
            slots: &info.slots,
            clean_id: &clean_id,
            disk_status: &info.disk_status,
            current_assignee,
        }) {
            Some(holder) if holder != worker => {
                return Err(FesError::new(
                    ErrorCode::LeaseHeld,
                    format!(
                        "cannot heartbeat '{}:{clean_id}': durable claim held by '{holder}', not '{worker}'",
                        handle.name()
                    ),
                )
                .with_suggestion(format!(
                    "Wait for '{holder}' to release, or run `fes queue release {}:{clean_id} --force`.",
                    handle.name()
                )));
            }
            Some(_) => {
                ensure_renewable_claim_state(handle.name(), &clean_id, &info, "heartbeat")?;
                let run_id = active_durable_claim_run_id(handle, &clean_id);
                index
                    .claim_lease(&key, worker, run_id.as_deref(), req.ttl_secs)?
                    .lease
            }
            None => index.heartbeat_lease(&key, worker, req.ttl_secs)?,
        }
    };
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
    let (handle, clean_id, _) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Claim)?;
    let info = require_claimable_entry(handle, index, &clean_id)?;
    let caller = effective_worker(req.worker_id.as_deref(), scoped);
    let durable_holder = ensure_lease_owner_or_force(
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
    let removed_durable = if let Some(prev_holder) = durable_holder.as_deref() {
        scoped.require_capability(handle.name(), Capability::Write)?;
        release_durable_claim_on_disk(
            scoped,
            index,
            &DurableClaimRelease {
                handle,
                clean_id: &clean_id,
                caller,
                previous_holder: prev_holder,
                force: req.force,
                info: &info,
            },
        )?;
        true
    } else {
        false
    };
    let owner_check = (!req.force).then_some(caller);
    let key = handle.lease_key(&clean_id);
    let removed_wal = index.release_lease(&key, owner_check)?;
    let action = if removed_wal || removed_durable {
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
    let (handle, clean_id, _) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Write)?;
    let info = require_claimable_entry(handle, index, &clean_id)?;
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
    let write_out = exec_patch(
        scoped,
        index,
        &PatchRequest {
            kb: Some(handle.name().to_owned()),
            id: clean_id.clone(),
            expect_hash: req.expect_hash.clone(),
            reason: req.reason.clone(),
            ops: vec![PatchOp::Set {
                field: state_field,
                value: serde_json::Value::String(req.to_status.clone()),
            }],
            ..PatchRequest::default()
        },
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

pub(crate) fn release_after_workflow(
    handle: &KbHandle,
    index: &mut SqliteIndex,
    clean_id: &str,
    caller: &str,
    durable_holder: Option<&str>,
    force: bool,
) -> Result<(), FesError> {
    let key = handle.lease_key(clean_id);
    let _ = index.release_lease(&key, (!force).then_some(caller))?;
    if let Some(prev_holder) = durable_holder {
        let meta = DurableReleaseMeta {
            clean_id,
            caller,
            previous_holder: prev_holder,
            force,
        };
        record_durable_claim_released_meta(handle, index, &meta)?;
    }
    Ok(())
}
