//! Queue commands that only read: `check-ready`, `review-queue`, `oldest`, `retest-due` and
//! `asks`.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::queue::collect::CollectedQueue;
use crate::queue::collect::{collect_queue, sort_queue_items, target_handles};
use crate::queue::durable::{
    inspect_disk_claim_state, is_disk_status_claimable_for, latest_durable_claim_released_after,
    DiskClaimQuery, DiskClaimState,
};
use crate::queue::gates::ClaimableEntryInfo;
use crate::queue::readiness::{
    blocker_is_settled, dep_is_settled_or_absent, missing_board_gates, ready_items,
};
use crate::queue::rules::extract_blocked_by;
use crate::queue::rules::{
    claimable_exclusion_reasons, future_retest_reason, is_excluded_for_retest_due,
    parse_ask_or_fallback, parse_naive_date, AskExtractInput,
};
use crate::queue::slots::{claimable_slots_for, ClaimableSlots};
use crate::read::locate_entry;
use chrono::{DateTime, NaiveDate, Utc};
use fes2_index::{IndexedEntrySummary, SqliteIndex};
use fes2_model::{
    is_default_settled_status, split_entry_ref, Capability, EntryKey, ErrorCode, FesError,
    MetaKind, QueueAskItem, QueueAsksOutcome, QueueAsksRequest, QueueCheckReadyOutcome,
    QueueCheckReadyRequest, QueueItem, QueueOldestItem, QueueOldestOutcome, QueueOldestRequest,
    QueueParkedItem, QueueRetestDueOutcome, QueueRetestDueRequest, QueueReviewQueueOutcome,
    QueueReviewQueueRequest,
};
use serde_json::Value;

pub fn exec_queue_check_ready(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueueCheckReadyRequest,
) -> Result<QueueCheckReadyOutcome, FesError> {
    let (handle, clean_id, _) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Read)?;
    let summary = index
        .get_entry_summary(handle.name(), &clean_id)?
        .ok_or_else(|| {
            FesError::new(
                ErrorCode::NotFound,
                format!("entry '{}:{clean_id}' not found in index", handle.name()),
            )
        })?;
    let fields: serde_json::Map<String, Value> =
        serde_json::from_str(&summary.fields_json).unwrap_or_default();
    let tspec_opt = handle.schema().get_type_spec(&summary.entry_type);
    let slots_opt = tspec_opt.and_then(claimable_slots_for);
    let key = handle.lease_key(&clean_id);
    let active_lease = index
        .active_lease_for(&key)?
        .map(|l| crate::lease_scope::with_lease_scope(handle, l));
    let lease_ttl_remaining_secs = active_lease
        .as_ref()
        .map(|l| (l.expires_at - Utc::now()).num_seconds().max(0));

    let Some(slots) = slots_opt else {
        let status = scalar_str(&fields, "status").unwrap_or("open").to_owned();
        let effective_status = if active_lease.is_some() {
            "in_progress".to_owned()
        } else {
            status.clone()
        };
        return Ok(QueueCheckReadyOutcome {
            library: scoped.library_name().to_owned(),
            entry_ref: format!("{}:{clean_id}", handle.name()),
            kb: handle.name().to_owned(),
            id: clean_id,
            title: summary.title,
            entry_type: summary.entry_type.clone(),
            ready: false,
            status,
            effective_status,
            active_lease,
            lease_ttl_remaining_secs,
            unresolved_blocked_by: Vec::new(),
            unresolved_depends_on: Vec::new(),
            missing_gates: Vec::new(),
            parked_awaiting: None,
            retest_after: None,
            reasons: vec![format!(
                "entry type '{}' does not bind the 'claimable' protocol",
                summary.entry_type
            )],
        });
    };

    let collected = collect_queue(scoped, index, None)?;
    diagnose_claimable_readiness(
        scoped,
        index,
        &collected,
        &CheckReadyTarget {
            handle,
            id: &clean_id,
            title: &summary.title,
            entry_type: &summary.entry_type,
            fields: &fields,
            slots: &slots,
            active_lease,
            lease_ttl_remaining_secs,
        },
    )
}

struct CheckReadyTarget<'a> {
    handle: &'a KbHandle,
    id: &'a str,
    title: &'a str,
    entry_type: &'a str,
    fields: &'a serde_json::Map<String, Value>,
    slots: &'a ClaimableSlots,
    active_lease: Option<fes2_model::LeaseRecord>,
    lease_ttl_remaining_secs: Option<i64>,
}

fn disk_claim_for_check_ready(target: &CheckReadyTarget<'_>, status: &str) -> DiskClaimState {
    if !target.slots.write_through && target.active_lease.is_some() {
        return DiskClaimState::Unclaimed;
    }
    let Some(tspec) = target.handle.schema().get_type_spec(target.entry_type) else {
        return DiskClaimState::Unclaimed;
    };
    inspect_disk_claim_state(&DiskClaimQuery {
        handle: target.handle,
        tspec,
        slots: target.slots,
        clean_id: target.id,
        disk_status: status,
        current_assignee: scalar_str(target.fields, &target.slots.assignee_field),
        enforce_frontmatter_holder: target.slots.write_through,
    })
}

fn collect_check_ready_blockers(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    collected: &CollectedQueue,
    target: &CheckReadyTarget<'_>,
    reasons: &mut Vec<String>,
) -> Result<(Vec<String>, Vec<String>), FesError> {
    let kb = target.handle.name();
    let slots = target.slots;
    let mut unresolved_blocked_by = Vec::new();
    for raw in extract_blocked_by(target.fields, &slots.blocked_by_field) {
        let (kb_opt, bid) = split_entry_ref(&raw);
        let bkb = kb_opt.unwrap_or(kb);
        if !blocker_is_settled(scoped, index, collected, bkb, bid)? {
            if slots.exclusions.exclude_blocked {
                reasons.push(format!("unresolved blocked_by '{raw}'"));
            }
            unresolved_blocked_by.push(raw);
        }
    }
    let mut unresolved_depends_on = Vec::new();
    for raw in extract_blocked_by(target.fields, "depends_on") {
        let (kb_opt, did) = split_entry_ref(&raw);
        let dkb = kb_opt.unwrap_or(kb);
        if !dep_is_settled_or_absent(scoped, index, collected, dkb, did)? {
            if slots.exclusions.exclude_blocked {
                reasons.push(format!("unresolved depends_on '{raw}'"));
            }
            unresolved_depends_on.push(raw);
        }
    }
    Ok((unresolved_blocked_by, unresolved_depends_on))
}

fn diagnose_claimable_readiness(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    collected: &CollectedQueue,
    target: &CheckReadyTarget<'_>,
) -> Result<QueueCheckReadyOutcome, FesError> {
    let kb = target.handle.name();
    let id = target.id;
    let fields = target.fields;
    let slots = target.slots;
    let status = scalar_str(fields, &slots.state_field)
        .or_else(|| scalar_str(fields, "status"))
        .unwrap_or("open")
        .to_owned();
    let disk_claim = disk_claim_for_check_ready(target, &status);
    let active_lease = target.active_lease.clone().filter(|l| {
        if slots.write_through {
            disk_claim.active_holder() == Some(l.worker_id.as_str())
        } else {
            !latest_durable_claim_released_after(target.handle, id, l.claimed_at)
        }
    });
    let lease_ttl_remaining_secs = active_lease.as_ref().and(target.lease_ttl_remaining_secs);
    let durable_holder = disk_claim.active_holder().map(str::to_owned);
    let effective_status = if active_lease.is_some() || durable_holder.is_some() {
        slots.effective_in_progress_state.clone()
    } else {
        status.clone()
    };
    let parked_awaiting = scalar_str(fields, &slots.parked_awaiting_field).map(str::to_owned);
    let retest_after = scalar_str(fields, &slots.retest_after_field).map(str::to_owned);
    let mut reasons = Vec::new();
    let mut missing_gates = Vec::new();

    let status_ok = if durable_holder.is_some() {
        slots.is_state_claimable(&status)
    } else {
        is_disk_status_claimable_for(slots, &status, &disk_claim)
    };
    if !status_ok {
        reasons.push(format!(
            "status is '{status}', expected one of [{}]",
            slots.dispatchable_states.join(", ")
        ));
    }
    if let Some(lease) = &active_lease {
        reasons.push(format!(
            "active lease held by '{}' ({}s remaining)",
            lease.worker_id,
            lease_ttl_remaining_secs.unwrap_or(0)
        ));
    } else if let Some(holder) = &durable_holder {
        reasons.push(format!("durable claim held by '{holder}'"));
    }
    if let Some(awaiting) = &parked_awaiting {
        reasons.push(format!("parked awaiting '{awaiting}'"));
    }
    if let Some(reason) = future_retest_reason(retest_after.as_deref(), Utc::now().date_naive()) {
        reasons.push(reason);
    }
    reasons.extend(claimable_exclusion_reasons(
        id,
        target.entry_type,
        fields,
        slots,
    ));

    let (unresolved_blocked_by, unresolved_depends_on) =
        collect_check_ready_blockers(scoped, index, collected, target, &mut reasons)?;

    if slots
        .ready_gates
        .iter()
        .any(|g| g == "no_unresolved_blockers")
        && (!unresolved_blocked_by.is_empty() || !unresolved_depends_on.is_empty())
    {
        missing_gates.push("no_unresolved_blockers".to_owned());
    }
    for gate in missing_board_gates(scoped, index, kb, id, &slots.ready_gates)? {
        reasons.push(format!("missing ready gate '{gate}'"));
        missing_gates.push(gate);
    }

    let ready = reasons.is_empty() && missing_gates.is_empty();
    Ok(QueueCheckReadyOutcome {
        library: scoped.library_name().to_owned(),
        entry_ref: format!("{kb}:{id}"),
        kb: kb.to_owned(),
        id: id.to_owned(),
        title: target.title.to_owned(),
        entry_type: target.entry_type.to_owned(),
        ready,
        status,
        effective_status,
        active_lease,
        lease_ttl_remaining_secs,
        unresolved_blocked_by,
        unresolved_depends_on,
        missing_gates,
        parked_awaiting,
        retest_after,
        reasons,
    })
}

pub fn exec_queue_review_queue(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueueReviewQueueRequest,
) -> Result<QueueReviewQueueOutcome, FesError> {
    let collected = collect_queue(scoped, index, req.kb.as_deref())?;
    let mut items: Vec<QueueItem> = collected
        .items
        .into_iter()
        .filter(|item| {
            collected
                .slots_by_type
                .get(&(item.kb.clone(), item.entry_type.clone()))
                .is_some_and(|sl| item.disk_status.eq_ignore_ascii_case(&sl.review_state))
        })
        .collect();
    sort_queue_items(&mut items);
    let total = items.len();
    if req.limit > 0 && items.len() > req.limit {
        items.truncate(req.limit);
    }
    Ok(QueueReviewQueueOutcome {
        library: scoped.library_name().to_owned(),
        total,
        items,
    })
}

pub fn exec_queue_oldest(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueueOldestRequest,
) -> Result<QueueOldestOutcome, FesError> {
    let collected = collect_queue(scoped, index, req.kb.as_deref())?;
    let mut ranked: Vec<(i128, QueueOldestItem)> = Vec::new();
    for item in ready_items(&collected, scoped, index, false)? {
        let fields = index
            .get_entry_summary(&item.kb, &item.id)?
            .and_then(|s| {
                serde_json::from_str::<serde_json::Map<String, Value>>(&s.fields_json).ok()
            })
            .unwrap_or_default();
        let created_at = ["created", "created_at", "date"]
            .iter()
            .find_map(|k| scalar_str(&fields, k))
            .map(str::to_owned);
        let mtime_ns = index.entry_mtime_ns(&item.kb, &item.id)?.unwrap_or(0);
        let age_ns = created_at
            .as_deref()
            .and_then(parse_timestamp_or_date_ns)
            .unwrap_or_else(|| i128::from(mtime_ns));
        ranked.push((
            age_ns,
            QueueOldestItem {
                item: item.clone(),
                created_at,
                mtime_ns,
            },
        ));
    }
    ranked.sort_by(|(age_a, a), (age_b, b)| {
        age_a
            .cmp(age_b)
            .then_with(|| a.item.kb.cmp(&b.item.kb))
            .then_with(|| a.item.id.cmp(&b.item.id))
    });
    let total_ready = ranked.len();
    let mut items: Vec<QueueOldestItem> = ranked.into_iter().map(|(_, item)| item).collect();
    if req.limit > 0 && items.len() > req.limit {
        items.truncate(req.limit);
    }
    Ok(QueueOldestOutcome {
        library: scoped.library_name().to_owned(),
        total_ready,
        items,
    })
}

pub fn exec_queue_retest_due(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueueRetestDueRequest,
) -> Result<QueueRetestDueOutcome, FesError> {
    let collected = collect_queue(scoped, index, req.kb.as_deref())?;
    let today = Utc::now().date_naive();
    let mut matched: Vec<QueueParkedItem> = Vec::new();
    for item in &collected.items {
        let Some(slots) = collected
            .slots_by_type
            .get(&(item.kb.clone(), item.entry_type.clone()))
        else {
            continue;
        };
        if slots
            .settled
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&item.disk_status))
        {
            continue;
        }
        let fields = index
            .get_entry_summary(&item.kb, &item.id)?
            .and_then(|s| {
                serde_json::from_str::<serde_json::Map<String, Value>>(&s.fields_json).ok()
            })
            .unwrap_or_default();
        if is_excluded_for_retest_due(item, &fields, slots, req.undated) {
            continue;
        }
        let parked_awaiting = scalar_str(&fields, &slots.parked_awaiting_field).map(str::to_owned);
        let retest_after = scalar_str(&fields, &slots.retest_after_field).map(str::to_owned);
        let retest_date = retest_after.as_deref().and_then(parse_naive_date);
        let include = if req.undated {
            parked_awaiting.is_some() && retest_after.is_none()
        } else {
            retest_date.is_some_and(|d| d <= today)
        };
        if include {
            matched.push(QueueParkedItem {
                item: item.clone(),
                parked_awaiting,
                retest_after,
            });
        }
    }
    matched.sort_by(|a, b| {
        a.retest_after
            .cmp(&b.retest_after)
            .then_with(|| a.item.kb.cmp(&b.item.kb))
            .then_with(|| a.item.id.cmp(&b.item.id))
    });
    let total = matched.len();
    if req.limit > 0 && matched.len() > req.limit {
        matched.truncate(req.limit);
    }
    Ok(QueueRetestDueOutcome {
        library: scoped.library_name().to_owned(),
        total,
        items: matched,
    })
}

pub fn exec_queue_asks(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueueAsksRequest,
) -> Result<QueueAsksOutcome, FesError> {
    let handles = target_handles(scoped, req.kb.as_deref())?;
    let kb_names: Vec<&str> = handles.iter().map(|h| h.name()).collect();
    let durable_claims = index.list_durable_claims_for_kbs(&kb_names)?;
    let mut items = Vec::new();
    for handle in handles {
        for (eid, etype, _) in index.list_kb_entries_with_paths(handle.name())? {
            let claim = durable_claims.get(&EntryKey::new(handle.name(), eid.clone()));
            let Some(summary) = index.get_entry_summary(handle.name(), &eid)? else {
                continue;
            };
            if let Some(item) = extract_ask_item(handle, summary, &etype, req, claim) {
                items.push(item);
            }
        }
    }
    items.sort_by(|a, b| a.kb.cmp(&b.kb).then_with(|| a.id.cmp(&b.id)));
    let total = items.len();
    if req.limit > 0 && items.len() > req.limit {
        items.truncate(req.limit);
    }
    Ok(QueueAsksOutcome {
        library: scoped.library_name().to_owned(),
        total,
        items,
    })
}

fn extract_ask_item(
    handle: &crate::library::KbHandle,
    summary: IndexedEntrySummary,
    etype: &str,
    req: &QueueAsksRequest,
    indexed_claim: Option<&fes2_index::IndexedDurableClaim>,
) -> Option<QueueAskItem> {
    let fields: serde_json::Map<String, Value> =
        serde_json::from_str(&summary.fields_json).unwrap_or_default();
    let tspec = handle.schema().get_type_spec(etype);
    let slots = tspec.and_then(claimable_slots_for);
    let state_field = slots
        .as_ref()
        .map(|s| s.state_field.as_str())
        .or_else(|| {
            tspec
                .and_then(|t| t.state_machine.as_ref())
                .map(|sm| sm.field.as_str())
        })
        .unwrap_or("status");
    let status = scalar_str(&fields, state_field)
        .unwrap_or("open")
        .to_owned();
    let is_settled = tspec.map_or_else(
        || is_default_settled_status(&status),
        |spec| spec.is_status_settled(&status),
    );
    if is_settled {
        return None;
    }
    let parked_field = slots
        .as_ref()
        .map_or("parked_awaiting", |s| s.parked_awaiting_field.as_str());
    let retest_field = slots
        .as_ref()
        .map_or("retest_after", |s| s.retest_after_field.as_str());
    let parked_awaiting = scalar_str(&fields, parked_field).map(str::to_owned);
    let retest_after = scalar_str(&fields, retest_field).map(str::to_owned);
    let filter_for = req
        .for_actor
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let filter_kind = req.kind.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let (ask, from_fallback, effective_retest) = parse_ask_or_fallback(&AskExtractInput {
        tspec,
        slots: slots.as_ref(),
        disk_status: &status,
        fields: &fields,
        parked_awaiting: parked_awaiting.as_deref(),
        retest_after: retest_after.as_deref(),
        filter_for,
        filter_kind,
        indexed_claim,
    })?;
    if let Some(expected_for) = filter_for {
        if !ask
            .for_actor
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case(expected_for))
        {
            return None;
        }
    }
    if let Some(expected_kind) = filter_kind {
        if !ask
            .kind
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case(expected_kind))
        {
            return None;
        }
    }
    let priority_field = slots
        .as_ref()
        .map_or("priority", |s| s.priority_field.as_str());
    let rank_field = slots.as_ref().map_or("rank", |s| s.rank_field.as_str());
    Some(QueueAskItem {
        entry_ref: format!("{}:{}", handle.name(), summary.id),
        kb: handle.name().to_owned(),
        id: summary.id,
        title: summary.title,
        entry_type: etype.to_owned(),
        status,
        priority: scalar_str(&fields, priority_field).map(str::to_owned),
        rank: fields.get(rank_field).and_then(Value::as_f64),
        ask,
        parked_awaiting,
        retest_after: effective_retest,
        from_fallback,
        content_hash: (!summary.content_hash.is_empty()).then_some(summary.content_hash),
    })
}

fn scalar_str<'a>(fields: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    fields
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn parse_timestamp_or_date_ns(raw: &str) -> Option<i128> {
    let trimmed = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(i128::from(dt.timestamp_nanos_opt().unwrap_or(0)));
    }
    if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        let dt = d.and_hms_opt(0, 0, 0)?.and_utc();
        return Some(i128::from(dt.timestamp_nanos_opt().unwrap_or(0)));
    }
    None
}

pub(crate) fn latest_submitter_for_review(
    handle: &KbHandle,
    clean_id: &str,
    info: &ClaimableEntryInfo<'_>,
) -> Option<String> {
    let from_meta = handle
        .read_active_meta_records_by_id(clean_id)
        .and_then(|records| {
            records.into_iter().rev().find_map(|rec| {
                if rec.kind != MetaKind::WorkLog {
                    return None;
                }
                let to_state = rec
                    .data
                    .get("transition")
                    .and_then(Value::as_object)
                    .and_then(|t| t.get("to"))
                    .and_then(Value::as_str)?;
                if !to_state.eq_ignore_ascii_case(&info.slots.review_state) {
                    return None;
                }
                let author = rec.author.trim();
                (!author.is_empty()).then(|| author.to_owned())
            })
        });
    from_meta.or_else(|| scalar_str(&info.fields, &info.slots.assignee_field).map(str::to_owned))
}
