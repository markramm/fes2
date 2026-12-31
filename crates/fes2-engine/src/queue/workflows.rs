//! Queue commands that move an item through its states: `pull-next`, `submit`, `review`, `park`
//! and `absorb`.

use crate::authz::ScopedLibrary;
use crate::lease_scope::{lease_outcome, local_lease_warnings, with_lease_scope};
use crate::library::KbHandle;
use crate::queue::collect::{collect_queue, sort_queue_items};
use crate::queue::durable::{
    can_unset_assignee, durable_release_patch_ops, latest_durable_claim_meta_holder,
    release_after_workflow, release_review_leases,
};
use crate::queue::gates::{
    effective_worker, enforce_review_approve_gates, enforce_submit_gates,
    ensure_lease_owner_or_force, require_claimable_entry, LeaseOwnerCheck, ReviewApproveGateCheck,
};
use crate::queue::pull_orient::load_pull_orient;
use crate::queue::readiness::ready_items;
use crate::queue::rules::apply_queue_item_filters;
use crate::queue::slots::ClaimableSlots;
use crate::queue::work_log::{
    append_queue_meta_record, append_transition_work_log, next_queue_meta_id, TransitionLogParams,
};
use crate::queue::write_through::{claim_write_through_locked, WriteThroughClaimParams};
use crate::read::locate_entry;
use crate::read::meta::read_meta_with_status_and_warnings;
use crate::write::lock::exec_patch_for_expected_id;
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

fn collect_pull_next_candidates(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &QueuePullNextRequest,
) -> Result<
    (
        crate::queue::collect::CollectedQueue,
        Vec<fes2_model::QueueItem>,
    ),
    FesError,
> {
    let collected = collect_queue(scoped, index, req.kb.as_deref())?;
    let mut candidates: Vec<_> = ready_items(&collected, scoped, index, false)?
        .into_iter()
        .filter(|item| {
            let needs_write = req.durable
                || collected
                    .slots_by_type
                    .get(&(item.kb.clone(), item.entry_type.clone()))
                    .is_some_and(|sl| sl.write_through);
            scoped.permits(&item.kb, Capability::Claim)
                && (!needs_write || scoped.permits(&item.kb, Capability::Write))
        })
        .cloned()
        .collect();
    let scope = scoped.read_scope();
    apply_queue_item_filters(
        &mut candidates,
        index,
        &scope,
        &req.exclude_prefixes,
        req.leaf_only,
    )?;
    sort_queue_items(&mut candidates);
    Ok((collected, candidates))
}

pub fn exec_queue_pull_next(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueuePullNextRequest,
) -> Result<QueuePullNextOutcome, FesError> {
    if let Some(kb) = req.kb.as_deref() {
        let handle = scoped.resolve_kb_for(Some(kb), Capability::Claim)?;
        let any_wt = handle
            .schema()
            .types
            .values()
            .filter_map(crate::queue::slots::claimable_slots_for)
            .any(|sl| sl.write_through);
        if req.durable || any_wt {
            let _ = scoped.resolve_kb_for(Some(kb), Capability::Write)?;
        }
    }
    let (collected, candidates) = collect_pull_next_candidates(scoped, index, req)?;

    if candidates.is_empty() {
        return Ok(QueuePullNextOutcome {
            library: scoped.library_name().to_owned(),
            claimed: false,
            item: None,
            lease: None,
            orient: None,
            warnings: Vec::new(),
        });
    }

    let worker = effective_worker(req.worker_id.as_deref(), scoped);
    let mut last_lease_err: Option<FesError> = None;

    for mut cand in candidates {
        let handle = scoped.resolve_kb_for(Some(&cand.kb), Capability::Claim)?;
        super::pull_orient::validate_pull_orient_ready(scoped, handle, req)?;
        let slots_opt = collected
            .slots_by_type
            .get(&(cand.kb.clone(), cand.entry_type.clone()));
        let use_write_through = req.durable || slots_opt.is_some_and(|sl| sl.write_through);
        let claim_res = if use_write_through {
            claim_write_through_locked(
                scoped,
                index,
                &WriteThroughClaimParams {
                    handle,
                    clean_id: &cand.id,
                    rel_path: None,
                    worker,
                    run_id: req.run_id.as_deref(),
                    ttl_secs: req.ttl_secs,
                    allow_same_worker_renewal: false,
                },
            )
            .map(|out| out.lease)
        } else {
            let key = handle.lease_key(&cand.id);
            let ttl = slots_opt.map_or(
                req.ttl_secs
                    .unwrap_or(fes2_model::param_bounds::DEFAULT_LEASE_TTL_SECS),
                |sl| sl.effective_ttl_secs(req.ttl_secs),
            );
            index.claim_lease_if_unleased(&key, worker, req.run_id.as_deref(), ttl)
        };
        match claim_res {
            Ok(lease) => {
                let lease = with_lease_scope(handle, lease);
                let claimed_state = slots_opt.map_or_else(
                    || "in_progress".to_owned(),
                    |sl| sl.effective_in_progress_state.clone(),
                );
                if use_write_through {
                    // The claim is made: if this read fails, the item keeps the status it had.
                    if let Ok(Some(status)) = index.scalar_field_value(
                        &cand.kb,
                        &cand.id,
                        slots_opt.map_or("status", |sl| sl.state_field.as_str()),
                    ) {
                        cand.disk_status = status;
                    }
                }
                cand.effective_status = claimed_state;
                cand.lease = Some(lease.clone());
                let mut warnings = local_lease_warnings(scoped, [&lease]);
                let orient = load_pull_orient(scoped, index, &lease, req, &mut warnings)?;
                return Ok(QueuePullNextOutcome {
                    library: scoped.library_name().to_owned(),
                    claimed: true,
                    warnings,
                    item: Some(cand),
                    lease: Some(lease),
                    orient,
                });
            }
            Err(err) if matches!(err.code, ErrorCode::LeaseHeld | ErrorCode::Conflict) => {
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
            action_label: "submit",
            info: &info,
        },
        index,
    )?;
    enforce_submit_gates(scoped, index, handle, &clean_id, &info)?;

    let from_status = info.disk_status.clone();
    let review_state = info.slots.review_state.clone();

    let (_, raw_id_or_path) = fes2_model::split_entry_ref(&req.id);
    let write_out = exec_patch_for_expected_id(
        scoped,
        index,
        &PatchRequest {
            kb: Some(handle.name().to_owned()),
            id: raw_id_or_path.to_owned(),
            expect_hash: req.expect_hash.clone(),
            reason: req.note.clone(),
            ops: vec![PatchOp::Set {
                field: info.slots.state_field.clone(),
                value: Value::String(review_state.clone()),
            }],
            ..PatchRequest::default()
        },
        &clean_id,
    )?;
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
    let release_holder =
        durable_holder.or_else(|| latest_durable_claim_meta_holder(handle, &clean_id));
    release_after_workflow(
        handle,
        index,
        &clean_id,
        caller,
        release_holder.as_deref(),
        req.force,
    )?;
    let lease = index.active_lease_for(&handle.lease_key(&clean_id))?;
    let action = format!("transition:{review_state}");
    Ok(lease_outcome(scoped, handle, clean_id, action, lease))
}

pub fn exec_queue_review(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueueReviewRequest,
) -> Result<QueueReviewOutcome, FesError> {
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Write)?;
    let info = require_claimable_entry(handle, index, &clean_id, Some(&rel_path))?;
    let from_status = info.disk_status.clone();
    if !from_status.eq_ignore_ascii_case(&info.slots.review_state) {
        return Err(FesError::new(
            ErrorCode::TransitionDenied,
            format!(
                "entry '{clean_id}' is in status '{from_status}', expected '{}' before review",
                info.slots.review_state
            ),
        )
        .with_suggestion(
            "Submit the entry with 'fes queue submit' before recording a review verdict.",
        ));
    }
    let reviewer = effective_worker(req.reviewer.as_deref(), scoped);
    let target_status = match req.verdict {
        ReviewVerdict::Approved => {
            enforce_review_approve_gates(
                scoped,
                index,
                &ReviewApproveGateCheck {
                    handle,
                    clean_id: &clean_id,
                    info: &info,
                    reviewer,
                    force: req.force,
                },
            )?;
            info.slots.approved_state.clone()
        }
        ReviewVerdict::ChangesRequested => {
            pick_changes_requested_target(Some(info.tspec), Some(&info.slots), &from_status)
        }
    };
    let mut ops = vec![PatchOp::Set {
        field: info.slots.state_field.clone(),
        value: Value::String(target_status.clone()),
    }];
    if req.verdict == ReviewVerdict::ChangesRequested
        && target_status.eq_ignore_ascii_case(&info.slots.effective_in_progress_state)
        && can_unset_assignee(info.tspec, &info.slots, &info.fields)
    {
        ops.push(PatchOp::Unset {
            field: info.slots.assignee_field.clone(),
        });
    }
    let patch_req = PatchRequest {
        kb: Some(handle.name().to_owned()),
        id: fes2_model::split_entry_ref(&req.id).1.to_owned(),
        expect_hash: req.expect_hash.clone(),
        reason: req.reason.clone(),
        ops,
        ..PatchRequest::default()
    };
    let write_out = exec_patch_for_expected_id(scoped, index, &patch_req, &clean_id)?;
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

    let lease = release_review_leases(handle, index, &clean_id, reviewer)?;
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
            let parsed = fes2_model::param_bounds::validate_strict_iso_date(raw, "retest_after")?;
            Some(parsed.format("%Y-%m-%d").to_string())
        }
        None => None,
    };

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
    let release_holder =
        durable_holder.or_else(|| latest_durable_claim_meta_holder(handle, &clean_id));
    let mut patch_reason = None;
    if let Some(prev_holder) = release_holder.as_deref() {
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

    let (_, raw_id_or_path) = fes2_model::split_entry_ref(&req.id);
    let write_out = exec_patch_for_expected_id(
        scoped,
        index,
        &PatchRequest {
            kb: Some(handle.name().to_owned()),
            id: raw_id_or_path.to_owned(),
            expect_hash: req.expect_hash.clone(),
            reason: patch_reason,
            ops,
            ..PatchRequest::default()
        },
        &clean_id,
    )?;
    release_after_workflow(
        handle,
        index,
        &clean_id,
        caller,
        release_holder.as_deref(),
        req.force,
    )?;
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
    let actor = effective_worker(req.worker_id.as_deref(), scoped);
    let (now, rec_id) = next_queue_meta_id();
    let record = MetaRecord::simple(
        rec_id,
        now,
        actor.to_owned(),
        MetaKind::Absorption,
        note.to_owned(),
    );
    append_queue_meta_record(handle, &clean_id, &record, index)?;

    let raw = handle.read_entry_raw(&rel_path)?;
    let parsed = parse_entry_lenient(&raw, &clean_id)?;
    let eid = EntryId::parse_lenient(&clean_id)?;
    let known_kbs = scoped.all_library_kb_names();
    let (records, warnings) =
        read_meta_with_status_and_warnings(handle, &eid, &parsed, &known_kbs)?;
    let scope = scoped.read_scope();
    let epistemic = compute_epistemic_summary(index, handle.name(), &clean_id, &scope)?;
    Ok(MetaOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        records,
        epistemic,
        warnings,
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
            serde_json::json!({ "from": params.from_status, "to": params.to_status }),
        );
    }
    let mut record = MetaRecord::simple(
        rec_id.clone(),
        now,
        params.reviewer.to_owned(),
        MetaKind::Review,
        params
            .reason
            .map(str::to_owned)
            .unwrap_or_else(|| params.verdict.as_str().to_owned()),
    );
    record.verdict = Some(params.verdict.as_str().to_owned());
    record.data = data;
    append_queue_meta_record(handle, params.id, &record, index)?;
    Ok(rec_id)
}

#[cfg(test)]
mod tests {
    use super::pick_changes_requested_target;
    use crate::queue::slots::claimable_slots_for;
    use fes2_model::KbSchema;

    #[test]
    fn pick_changes_requested_target_matches_from_and_to_case_insensitively() {
        let yaml = "version: 2\nname: ci_review\ntypes:\n  task:\n    protocols: { claimable: { state: status, dispatchable_states: [Accepted], effective_in_progress_state: In_Progress, review_state: Review } }\n    state_machine: { field: status, initial: Accepted, states: [Accepted, In_Progress, Review, Done], transitions: [{ from: Review, to: [In_Progress, Done] }] }\n    fields: { status: { type: select, options: [Accepted, In_Progress, Review, Done] } }\n";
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
