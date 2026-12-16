use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_queue_helpers::{
    append_transition_work_log, claimable_slots_for, extract_blocked_by, has_unresolved_blocker,
    is_item_ready, project_board_lanes, ClaimableSlots, CollectedQueue, TransitionLogParams,
};
use crate::ops_read::locate_entry;
use crate::ops_write::exec_patch;
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    Capability, EntryId, EpistemicState, FesError, LeaseOutcome, LeaseRecord, PatchOp,
    PatchRequest, PulseEvent, QueueBoardOutcome, QueueBoardRequest, QueueClaimRequest,
    QueueHeartbeatRequest, QueueItem, QueuePulseOutcome, QueuePulseRequest, QueueReadyOutcome,
    QueueReadyRequest, QueueReleaseRequest, QueueTransitionRequest,
};
use fes2_patch::parse_meta_jsonl;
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

pub(crate) fn build_queue_item(
    index: &SqliteIndex,
    kb_name: &str,
    eid: &str,
    slots: &ClaimableSlots,
    lease: Option<LeaseRecord>,
) -> Option<(QueueItem, Vec<String>, Option<String>)> {
    let summary = index.get_entry_summary(kb_name, eid)?;
    let fields: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&summary.fields_json).unwrap_or_default();
    let disk_status = fields
        .get(&slots.state_field)
        .and_then(serde_json::Value::as_str)
        .or_else(|| fields.get("status").and_then(serde_json::Value::as_str))
        .unwrap_or("open")
        .to_owned();
    let effective_status = if lease.is_some() {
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
    let parked_awaiting = fields
        .get(&slots.parked_awaiting_field)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let epistemic_state = compute_epistemic_summary(index, kb_name, eid)
        .map_or(EpistemicState::Unverified, |ep| ep.state);

    Some((
        QueueItem {
            entry_ref: format!("{kb_name}:{eid}"),
            kb: kb_name.to_owned(),
            id: eid.to_owned(),
            title: summary.title,
            entry_type: summary.entry_type,
            disk_status,
            effective_status,
            priority,
            rank,
            blocked_by,
            depends_on: depends_on.clone(),
            blocked: false,
            lease,
            epistemic_state,
        },
        depends_on,
        parked_awaiting,
    ))
}

pub(crate) fn collect_queue(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    kb_opt: Option<&str>,
) -> Result<CollectedQueue, FesError> {
    let handles = target_handles(scoped, kb_opt)?;
    let scope = scoped.read_scope();
    let mut active_leases = index.list_active_leases(kb_opt)?;
    active_leases.retain(|l| scope.contains(&l.kb));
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
        for (tname, tspec) in &h.schema().types {
            if let Some(slots) = claimable_slots_for(tspec) {
                settled_by_type.insert((h.name().to_owned(), tname.clone()), slots.settled.clone());
                slots_by_type.insert((h.name().to_owned(), tname.clone()), slots);
            } else if let Some(sm) = &tspec.state_machine {
                settled_by_type.insert((h.name().to_owned(), tname.clone()), sm.settled.clone());
            }
        }
        for (eid, etype, _) in index.list_kb_entries_with_paths(h.name())? {
            if let Some(slots) = slots_by_type.get(&(h.name().to_owned(), etype.clone())) {
                let lease = lease_map.get(&(h.name().to_owned(), eid.clone())).cloned();
                if let Some((item, deps, parked_opt)) =
                    build_queue_item(index, h.name(), &eid, slots, lease)
                {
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
                }
            } else {
                let state_field = h
                    .schema()
                    .types
                    .get(&etype)
                    .and_then(|t| t.state_machine.as_ref())
                    .map_or("status", |sm| sm.field.as_str());
                if let Some(status) = index.scalar_field_value(h.name(), &eid, state_field) {
                    status_by_ref.insert((h.name().to_owned(), eid), (etype, status));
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

    let mut lanes = project_board_lanes(scoped, &handles, collected.items);
    for items in lanes.values_mut() {
        sort_queue_items(items);
    }

    Ok(QueueBoardOutcome {
        library: scoped.library_name().to_owned(),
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
    let worker = if req.worker_id.trim().is_empty() {
        &scoped.principal().actor
    } else {
        &req.worker_id
    };
    let lease = index.claim_lease(
        handle.name(),
        &clean_id,
        worker,
        req.run_id.as_deref(),
        req.ttl_secs,
    )?;
    Ok(LeaseOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        action: "claimed".to_owned(),
        lease: Some(lease),
    })
}

pub fn exec_queue_heartbeat(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueueHeartbeatRequest,
) -> Result<LeaseOutcome, FesError> {
    let (handle, clean_id, _) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Claim)?;
    let worker = if req.worker_id.trim().is_empty() {
        &scoped.principal().actor
    } else {
        &req.worker_id
    };
    let lease = index.heartbeat_lease(handle.name(), &clean_id, worker, req.ttl_secs)?;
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
    let removed = index.release_lease(handle.name(), &clean_id, req.worker_id.as_deref())?;
    Ok(LeaseOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        action: if removed { "released" } else { "noop" }.to_owned(),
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
    let summary_opt = index.get_entry_summary(handle.name(), &clean_id);
    let state_field = summary_opt
        .as_ref()
        .and_then(|s| handle.schema().types.get(&s.entry_type))
        .and_then(claimable_slots_for)
        .map_or_else(|| "status".to_owned(), |sl| sl.state_field);
    let from_status = summary_opt
        .as_ref()
        .and_then(|s| {
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&s.fields_json).ok()
        })
        .and_then(|f| {
            f.get(&state_field)
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "unknown".to_owned());

    let patch_req = PatchRequest {
        kb: Some(handle.name().to_owned()),
        id: clean_id.clone(),
        expect_hash: req.expect_hash.clone(),
        reason: req.reason.clone(),
        ops: vec![PatchOp::Set {
            field: state_field,
            value: serde_json::Value::String(req.to_status.clone()),
        }],
        dry_run: false,
    };
    let write_out = exec_patch(scoped, index, &patch_req)?;
    if write_out.changed || from_status != req.to_status {
        append_transition_work_log(
            handle,
            index,
            &TransitionLogParams {
                actor: &scoped.principal().actor,
                id: &clean_id,
                from_status: &from_status,
                to_status: &req.to_status,
                reason: req.reason.as_deref(),
            },
        )?;
    }
    if req.release_lease {
        let _ = index.release_lease(handle.name(), &clean_id, None)?;
    }
    let lease = index.active_lease_for(handle.name(), &clean_id)?;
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

    let mut recent_meta = Vec::new();
    for h in target_handles(scoped, req.kb.as_deref())? {
        for (eid, _, _) in index.list_kb_entries_with_paths(h.name())? {
            let Ok(eid_parsed) = EntryId::parse_lenient(&eid) else {
                continue;
            };
            let Ok(Some(meta_raw)) = h.read_meta_raw(&eid_parsed) else {
                continue;
            };
            if let Ok(recs) = parse_meta_jsonl(&meta_raw) {
                for record in recs {
                    if let Some(since) = req.since {
                        if record.ts < since {
                            continue;
                        }
                    }
                    recent_meta.push(PulseEvent {
                        kb: h.name().to_owned(),
                        id: eid.clone(),
                        entry_ref: format!("{}:{eid}", h.name()),
                        record,
                    });
                }
            }
        }
    }
    recent_meta.sort_by_key(|a| std::cmp::Reverse(a.record.ts));
    if req.limit > 0 && recent_meta.len() > req.limit {
        recent_meta.truncate(req.limit);
    }

    Ok(QueuePulseOutcome {
        library: scoped.library_name().to_owned(),
        active_leases: collected.active_leases,
        proposed,
        recent_meta,
    })
}
