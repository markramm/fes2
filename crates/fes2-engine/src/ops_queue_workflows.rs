use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_queue::{collect_queue, sort_queue_items};
use crate::ops_queue_helpers::{
    append_queue_meta_record, append_transition_work_log, claimable_slots_for, is_item_ready,
    next_queue_meta_id, ClaimableSlots, TransitionLogParams,
};
use crate::ops_read::{locate_entry, read_meta_with_status};
use crate::ops_write::exec_patch;
use chrono::NaiveDate;
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    Capability, EntryId, ErrorCode, FesError, LeaseOutcome, MetaKind, MetaOutcome, MetaRecord,
    PatchOp, PatchRequest, QueueAbsorbRequest, QueueParkRequest, QueuePullNextOutcome,
    QueuePullNextRequest, QueueReviewOutcome, QueueReviewRequest, QueueSubmitRequest,
    ReviewVerdict, TypeSpec,
};
use fes2_patch::parse_entry_lenient;
use serde_json::Value;
use std::collections::BTreeMap;

pub fn exec_queue_pull_next(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueuePullNextRequest,
) -> Result<QueuePullNextOutcome, FesError> {
    if let Some(kb) = req.kb.as_deref() {
        let _ = scoped.resolve_kb_for(Some(kb), Capability::Claim)?;
    }
    let collected = collect_queue(scoped, index, req.kb.as_deref())?;
    let mut candidates: Vec<_> = collected
        .items
        .iter()
        .filter(|item| {
            is_item_ready(item, &collected, scoped, index)
                && scoped.permits(&item.kb, Capability::Claim)
        })
        .cloned()
        .collect();
    sort_queue_items(&mut candidates);

    if candidates.is_empty() {
        return Ok(QueuePullNextOutcome {
            library: scoped.library_name().to_owned(),
            claimed: false,
            item: None,
            lease: None,
        });
    }

    let worker = req
        .worker_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&scoped.principal().actor);
    let mut last_lease_err: Option<FesError> = None;

    for mut cand in candidates {
        match index.claim_lease_if_unleased(
            &cand.kb,
            &cand.id,
            worker,
            req.run_id.as_deref(),
            req.ttl_secs,
        ) {
            Ok(lease) => {
                cand.effective_status = collected
                    .slots_by_type
                    .get(&(cand.kb.clone(), cand.entry_type.clone()))
                    .map_or_else(
                        || "in_progress".to_owned(),
                        |sl| sl.effective_in_progress_state.clone(),
                    );
                cand.lease = Some(lease.clone());
                return Ok(QueuePullNextOutcome {
                    library: scoped.library_name().to_owned(),
                    claimed: true,
                    item: Some(cand),
                    lease: Some(lease),
                });
            }
            Err(err) if err.code == ErrorCode::LeaseHeld => {
                last_lease_err = Some(err);
            }
            Err(err) => return Err(err),
        }
    }

    Err(last_lease_err.unwrap_or_else(|| {
        FesError::new(
            ErrorCode::LeaseHeld,
            "all ready queue candidates were claimed by competing workers",
        )
    }))
}

pub fn exec_queue_submit(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueueSubmitRequest,
) -> Result<LeaseOutcome, FesError> {
    let (handle, clean_id, _) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Write)?;
    let explicit_worker = req
        .worker_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(worker) = explicit_worker {
        if let Some(lease) = index.active_lease_for(handle.name(), &clean_id)? {
            if lease.worker_id != worker {
                return Err(FesError::new(
                    ErrorCode::LeaseHeld,
                    format!(
                        "cannot submit '{}:{clean_id}': lease held by '{}', not '{worker}'",
                        handle.name(),
                        lease.worker_id
                    ),
                ));
            }
        }
    }

    let (_, slots_opt, state_field, from_status) = read_entry_status(handle, index, &clean_id);
    let review_state = slots_opt.map_or_else(|| "review".to_owned(), |sl| sl.review_state);

    let patch_req = PatchRequest {
        kb: Some(handle.name().to_owned()),
        id: clean_id.clone(),
        expect_hash: req.expect_hash.clone(),
        reason: req.note.clone(),
        ops: vec![PatchOp::Set {
            field: state_field,
            value: Value::String(review_state.clone()),
        }],
        dry_run: false,
    };
    let write_out = exec_patch(scoped, index, &patch_req)?;
    let actor = explicit_worker.unwrap_or(&scoped.principal().actor);
    if write_out.changed || from_status != review_state {
        append_transition_work_log(
            handle,
            index,
            &TransitionLogParams {
                actor,
                id: &clean_id,
                from_status: &from_status,
                to_status: &review_state,
                reason: req.note.as_deref(),
            },
        )?;
    }
    let _ = index.release_lease(handle.name(), &clean_id, explicit_worker)?;
    let lease = index.active_lease_for(handle.name(), &clean_id)?;
    Ok(LeaseOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        action: format!("transition:{review_state}"),
        lease,
    })
}

pub fn exec_queue_review(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueueReviewRequest,
) -> Result<QueueReviewOutcome, FesError> {
    let (handle, clean_id, _) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Write)?;
    let (tspec_opt, slots_opt, state_field, from_status) =
        read_entry_status(handle, index, &clean_id);
    let expected_review = slots_opt
        .as_ref()
        .map_or("review", |sl| sl.review_state.as_str());
    if !from_status.eq_ignore_ascii_case(expected_review) {
        return Err(FesError::new(
            ErrorCode::TransitionDenied,
            format!(
                "entry '{clean_id}' is in status '{from_status}', expected '{expected_review}' before review"
            ),
        )
        .with_suggestion(
            "Submit the entry with 'fes queue submit' before recording a review verdict.",
        ));
    }
    let target_status = match req.verdict {
        ReviewVerdict::Approved => slots_opt
            .as_ref()
            .map_or("done", |sl| sl.approved_state.as_str())
            .to_owned(),
        ReviewVerdict::ChangesRequested => {
            pick_changes_requested_target(tspec_opt, slots_opt.as_ref(), &from_status)
        }
    };

    let patch_req = PatchRequest {
        kb: Some(handle.name().to_owned()),
        id: clean_id.clone(),
        expect_hash: req.expect_hash.clone(),
        reason: req.reason.clone(),
        ops: vec![PatchOp::Set {
            field: state_field,
            value: Value::String(target_status.clone()),
        }],
        dry_run: false,
    };
    let write_out = exec_patch(scoped, index, &patch_req)?;

    let reviewer = req
        .reviewer
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&scoped.principal().actor);
    let clean_reason = req
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let review_id = record_review_meta(
        handle,
        index,
        &ReviewMetaParams {
            id: &clean_id,
            reviewer,
            verdict: req.verdict,
            from_status: &from_status,
            to_status: &target_status,
            reason: clean_reason,
        },
    )?;

    if write_out.changed || from_status != target_status {
        append_transition_work_log(
            handle,
            index,
            &TransitionLogParams {
                actor: reviewer,
                id: &clean_id,
                from_status: &from_status,
                to_status: &target_status,
                reason: clean_reason,
            },
        )?;
    }

    let _ = index.release_lease(handle.name(), &clean_id, None)?;
    let lease = index.active_lease_for(handle.name(), &clean_id)?;
    Ok(QueueReviewOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        verdict: req.verdict,
        from_status,
        to_status: target_status,
        review_id,
        lease,
    })
}

pub fn exec_queue_park(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueueParkRequest,
) -> Result<fes2_model::WriteOutcome, FesError> {
    let awaiting = req.awaiting.trim();
    if awaiting.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "queue park requires a non-empty --awaiting reason",
        ));
    }
    let retest_clean = match req
        .retest_after
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            let parsed = NaiveDate::parse_from_str(raw, "%Y-%m-%d").map_err(|_| {
                FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("invalid retest_after date '{raw}'; expected YYYY-MM-DD"),
                )
            })?;
            Some(parsed.format("%Y-%m-%d").to_string())
        }
        None => None,
    };

    let (handle, clean_id, _) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Write)?;
    let (_, slots_opt, _, _) = read_entry_status(handle, index, &clean_id);
    let parked_field = slots_opt.as_ref().map_or_else(
        || "parked_awaiting".to_owned(),
        |sl| sl.parked_awaiting_field.clone(),
    );
    let retest_field = slots_opt.as_ref().map_or_else(
        || "retest_after".to_owned(),
        |sl| sl.retest_after_field.clone(),
    );

    let mut ops = vec![PatchOp::Set {
        field: parked_field,
        value: Value::String(awaiting.to_owned()),
    }];
    if let Some(date_str) = retest_clean {
        ops.push(PatchOp::Set {
            field: retest_field,
            value: Value::String(date_str),
        });
    }

    let write_out = exec_patch(
        scoped,
        index,
        &PatchRequest {
            kb: Some(handle.name().to_owned()),
            id: clean_id.clone(),
            expect_hash: req.expect_hash.clone(),
            reason: None,
            ops,
            dry_run: false,
        },
    )?;
    let _ = index.release_lease(handle.name(), &clean_id, None)?;
    Ok(write_out)
}

pub fn exec_queue_absorb(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueueAbsorbRequest,
) -> Result<MetaOutcome, FesError> {
    let note = req.note.trim();
    if note.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "queue absorb requires a non-empty --note",
        ));
    }
    let (handle, clean_id, rel_path) = locate_entry(
        scoped,
        index,
        req.kb.as_deref(),
        &req.id,
        Capability::MetaAppend,
    )?;
    let actor = req
        .worker_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&scoped.principal().actor);
    let (now, rec_id) = next_queue_meta_id();
    let record = MetaRecord {
        id: rec_id,
        ts: now,
        author: actor.to_owned(),
        kind: MetaKind::Absorption,
        target: "entry".to_owned(),
        quote: None,
        value_hash: None,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: note.to_owned(),
    };
    append_queue_meta_record(handle, &clean_id, &record, index)?;

    let raw = handle.read_entry_raw(&rel_path)?;
    let parsed = parse_entry_lenient(&raw, &clean_id)?;
    let eid = EntryId::parse_lenient(&clean_id)?;
    let known_kbs = scoped.all_library_kb_names();
    let records = read_meta_with_status(handle, &eid, &parsed, &known_kbs)?;
    let scope = scoped.read_scope();
    let epistemic = compute_epistemic_summary(index, handle.name(), &clean_id, &scope)?;
    Ok(MetaOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        records,
        epistemic,
    })
}

fn read_entry_status<'a>(
    handle: &'a KbHandle,
    index: &SqliteIndex,
    clean_id: &str,
) -> (Option<&'a TypeSpec>, Option<ClaimableSlots>, String, String) {
    let summary_opt = index.get_entry_summary(handle.name(), clean_id);
    let tspec_opt = summary_opt
        .as_ref()
        .and_then(|s| handle.schema().types.get(&s.entry_type));
    let slots_opt = tspec_opt.and_then(claimable_slots_for);
    let state_field = slots_opt
        .as_ref()
        .map(|sl| sl.state_field.clone())
        .or_else(|| {
            tspec_opt
                .and_then(|t| t.state_machine.as_ref())
                .map(|sm| sm.field.clone())
        })
        .unwrap_or_else(|| "status".to_owned());
    let from_status = summary_opt
        .as_ref()
        .and_then(|s| serde_json::from_str::<serde_json::Map<String, Value>>(&s.fields_json).ok())
        .and_then(|f| {
            f.get(&state_field)
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "unknown".to_owned());
    (tspec_opt, slots_opt, state_field, from_status)
}

fn pick_changes_requested_target(
    tspec_opt: Option<&TypeSpec>,
    slots_opt: Option<&ClaimableSlots>,
    from_status: &str,
) -> String {
    let cand1 = slots_opt
        .and_then(|sl| sl.dispatchable_states.first().cloned())
        .unwrap_or_else(|| "accepted".to_owned());
    let cand2 = slots_opt.map_or_else(
        || "in_progress".to_owned(),
        |sl| sl.effective_in_progress_state.clone(),
    );
    if let Some(sm) = tspec_opt.and_then(|t| t.state_machine.as_ref()) {
        if !sm.transitions.is_empty() {
            let allows = |to: &str| {
                sm.transitions
                    .iter()
                    .any(|r| r.from == from_status && r.to.iter().any(|t| t == to))
            };
            if allows(&cand1) {
                return cand1;
            }
            if allows(&cand2) {
                return cand2;
            }
        }
    }
    cand1
}

struct ReviewMetaParams<'a> {
    id: &'a str,
    reviewer: &'a str,
    verdict: ReviewVerdict,
    from_status: &'a str,
    to_status: &'a str,
    reason: Option<&'a str>,
}

fn record_review_meta(
    handle: &KbHandle,
    index: &mut SqliteIndex,
    params: &ReviewMetaParams<'_>,
) -> Result<String, FesError> {
    let (now, rec_id) = next_queue_meta_id();
    let mut data = BTreeMap::new();
    if params.from_status != params.to_status {
        data.insert(
            "transition".to_owned(),
            serde_json::json!({
                "from": params.from_status,
                "to": params.to_status,
            }),
        );
    }
    let record = MetaRecord {
        id: rec_id.clone(),
        ts: now,
        author: params.reviewer.to_owned(),
        kind: MetaKind::Review,
        target: "entry".to_owned(),
        quote: None,
        value_hash: None,
        source_ref: None,
        scope: None,
        verdict: Some(params.verdict.as_str().to_owned()),
        resolved: false,
        supersedes: None,
        data,
        note: params
            .reason
            .map(str::to_owned)
            .unwrap_or_else(|| params.verdict.as_str().to_owned()),
    };
    append_queue_meta_record(handle, params.id, &record, index)?;
    Ok(rec_id)
}
