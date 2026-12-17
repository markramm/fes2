use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_queue::{collect_queue, sort_queue_items};
use crate::ops_queue_durable::{
    apply_durable_claim_on_disk, durable_release_patch_ops, latest_durable_claim_meta_holder,
    record_durable_claim_released_meta, DurableClaimApply, DurableReleaseMeta,
};
use crate::ops_queue_gates::{
    effective_worker, ensure_lease_owner_or_force, require_claimable_entry, LeaseOwnerCheck,
};
use crate::ops_queue_helpers::{
    append_queue_meta_record, append_transition_work_log, is_item_ready, next_queue_meta_id,
    ClaimableSlots, TransitionLogParams,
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
        if req.durable {
            let _ = scoped.resolve_kb_for(Some(kb), Capability::Write)?;
        }
    }
    let collected = collect_queue(scoped, index, req.kb.as_deref())?;
    let mut candidates: Vec<_> = collected
        .items
        .iter()
        .filter(|item| {
            is_item_ready(item, &collected, scoped, index)
                && scoped.permits(&item.kb, Capability::Claim)
                && (!req.durable || scoped.permits(&item.kb, Capability::Write))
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

    let worker = effective_worker(req.worker_id.as_deref(), scoped);
    let mut last_lease_err: Option<FesError> = None;

    for mut cand in candidates {
        let handle = scoped.resolve_kb_for(Some(&cand.kb), Capability::Claim)?;
        let key = handle.lease_key(&cand.id);
        match index.claim_lease_if_unleased(&key, worker, req.run_id.as_deref(), req.ttl_secs) {
            Ok(lease) => {
                if req.durable {
                    let info = require_claimable_entry(handle, index, &cand.id)?;
                    match apply_durable_claim_on_disk(
                        scoped,
                        index,
                        &DurableClaimApply {
                            handle,
                            clean_id: &cand.id,
                            worker,
                            run_id: req.run_id.as_deref(),
                            expires_at: lease.expires_at,
                            info: &info,
                        },
                    ) {
                        Ok(new_status) => {
                            cand.disk_status = new_status;
                        }
                        Err(err) if err.code == ErrorCode::Conflict => {
                            let _ = index.release_lease(&key, Some(worker));
                            last_lease_err = Some(FesError::new(
                                ErrorCode::LeaseHeld,
                                format!(
                                    "entry '{}:{}' changed concurrently while acquiring durable claim: {}",
                                    cand.kb, cand.id, err.message
                                ),
                            ));
                            continue;
                        }
                        Err(err) => {
                            let _ = index.release_lease(&key, Some(worker));
                            return Err(err);
                        }
                    }
                }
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
    let info = require_claimable_entry(handle, index, &clean_id)?;
    let caller = effective_worker(req.worker_id.as_deref(), scoped);
    let durable_holder = ensure_lease_owner_or_force(
        &LeaseOwnerCheck {
            handle,
            clean_id: &clean_id,
            caller,
            force: req.force,
            action_label: "submit",
            info: &info,
        },
        index,
    )?;

    let state_field = info.slots.state_field.clone();
    let from_status = info.disk_status.clone();
    let review_state = info.slots.review_state.clone();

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
    if write_out.changed || from_status != review_state {
        append_transition_work_log(
            handle,
            index,
            &TransitionLogParams {
                actor: caller,
                id: &clean_id,
                from_status: &from_status,
                to_status: &review_state,
                reason: req.note.as_deref(),
            },
        )?;
    }
    let key = handle.lease_key(&clean_id);
    let owner_check = (!req.force).then_some(caller);
    let _ = index.release_lease(&key, owner_check)?;
    if let Some(prev_holder) = durable_holder.as_deref() {
        record_durable_claim_released_meta(
            handle,
            index,
            &DurableReleaseMeta {
                clean_id: &clean_id,
                caller,
                previous_holder: prev_holder,
                force: req.force,
            },
        )?;
    }
    let lease = index.active_lease_for(&key)?;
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
    let info = require_claimable_entry(handle, index, &clean_id)?;
    let state_field = info.slots.state_field.clone();
    let from_status = info.disk_status.clone();
    let expected_review = info.slots.review_state.as_str();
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
        ReviewVerdict::Approved => info.slots.approved_state.clone(),
        ReviewVerdict::ChangesRequested => {
            pick_changes_requested_target(Some(info.tspec), Some(&info.slots), &from_status)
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

    let reviewer = effective_worker(req.reviewer.as_deref(), scoped);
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

    let key = handle.lease_key(&clean_id);
    let _ = index.release_lease(&key, None)?;
    if let Some(prev_holder) = latest_durable_claim_meta_holder(handle, &clean_id) {
        record_durable_claim_released_meta(
            handle,
            index,
            &DurableReleaseMeta {
                clean_id: &clean_id,
                caller: reviewer,
                previous_holder: &prev_holder,
                force: false,
            },
        )?;
    }
    let lease = index.active_lease_for(&key)?;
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
    let info = require_claimable_entry(handle, index, &clean_id)?;
    let caller = effective_worker(req.worker_id.as_deref(), scoped);
    let durable_holder = ensure_lease_owner_or_force(
        &LeaseOwnerCheck {
            handle,
            clean_id: &clean_id,
            caller,
            force: req.force,
            action_label: "park",
            info: &info,
        },
        index,
    )?;
    let parked_field = info.slots.parked_awaiting_field.clone();
    let retest_field = info.slots.retest_after_field.clone();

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
    let mut patch_reason = None;
    if let Some(prev_holder) = durable_holder.as_deref() {
        let release_ops = durable_release_patch_ops(
            info.tspec,
            &info.slots,
            &info.disk_status,
            &info.fields,
            prev_holder,
        );
        if !release_ops.is_empty() {
            ops.extend(release_ops);
            patch_reason = Some(format!("parked awaiting {awaiting}"));
        }
    }

    let write_out = exec_patch(
        scoped,
        index,
        &PatchRequest {
            kb: Some(handle.name().to_owned()),
            id: clean_id.clone(),
            expect_hash: req.expect_hash.clone(),
            reason: patch_reason,
            ops,
            dry_run: false,
        },
    )?;
    let key = handle.lease_key(&clean_id);
    let owner_check = (!req.force).then_some(caller);
    let _ = index.release_lease(&key, owner_check)?;
    if let Some(prev_holder) = durable_holder.as_deref() {
        record_durable_claim_released_meta(
            handle,
            index,
            &DurableReleaseMeta {
                clean_id: &clean_id,
                caller,
                previous_holder: prev_holder,
                force: req.force,
            },
        )?;
    }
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
            let match_allowed = |cand: &str| -> Option<String> {
                sm.transitions.iter().find_map(|r| {
                    if !r.from.eq_ignore_ascii_case(from_status) {
                        return None;
                    }
                    r.to.iter().find(|t| t.eq_ignore_ascii_case(cand)).cloned()
                })
            };
            if let Some(target) = match_allowed(&cand1) {
                return target;
            }
            if let Some(target) = match_allowed(&cand2) {
                return target;
            }
        }
        if let Some(canonical) = sm.states.iter().find(|s| s.eq_ignore_ascii_case(&cand1)) {
            return canonical.clone();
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

#[cfg(test)]
mod tests {
    use super::pick_changes_requested_target;
    use crate::ops_queue_helpers::claimable_slots_for;
    use fes2_model::KbSchema;

    #[test]
    fn pick_changes_requested_target_matches_from_and_to_case_insensitively() {
        let yaml = r#"version: 2
name: ci_review
types:
  task:
    protocols:
      claimable:
        state: status
        dispatchable_states: [Accepted]
        effective_in_progress_state: In_Progress
        review_state: Review
    state_machine:
      field: status
      initial: Accepted
      states: [Accepted, In_Progress, Review, Done]
      transitions:
        - { from: Review, to: [In_Progress, Done] }
    fields:
      status: { type: select, options: [Accepted, In_Progress, Review, Done] }
"#;
        let schema = KbSchema::parse_yaml(yaml).unwrap();
        let tspec = &schema.types["task"];
        let slots = claimable_slots_for(tspec).unwrap();
        assert_eq!(
            pick_changes_requested_target(Some(tspec), Some(&slots), "review"),
            "In_Progress"
        );
        assert_eq!(
            pick_changes_requested_target(Some(tspec), Some(&slots), "REVIEW"),
            "In_Progress"
        );
    }
}
