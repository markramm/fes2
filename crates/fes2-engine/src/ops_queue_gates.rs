use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_queue::collect_queue;
use crate::ops_queue_durable::{
    active_durable_claim_holder, inspect_disk_claim_state, DiskClaimQuery, DiskClaimState,
    DurableHolderQuery,
};
use crate::ops_queue_helpers::rules::check_claim_retest_and_exclusions;
use crate::ops_queue_helpers::{
    blocker_is_settled, claimable_slots_for, dep_is_settled_or_absent, extract_blocked_by,
    missing_board_gates, ClaimableSlots,
};
use crate::ops_queue_inspect::latest_submitter_for_review;
use crate::ops_queue_write_through::{claim_write_through_locked, WriteThroughClaimParams};
use chrono::SecondsFormat;
use fes2_index::{ClaimLeaseOutcome, SqliteIndex};
use fes2_model::{split_entry_ref, Capability, ErrorCode, FesError, TypeSpec};
use serde_json::Value;

pub(crate) struct ClaimableEntryInfo<'a> {
    pub entry_type: String,
    pub tspec: &'a TypeSpec,
    pub slots: ClaimableSlots,
    pub fields: serde_json::Map<String, Value>,
    pub disk_status: String,
    pub content_hash: String,
}

pub(crate) struct LeaseOwnerCheck<'a> {
    pub handle: &'a KbHandle,
    pub clean_id: &'a str,
    pub caller: &'a str,
    pub force: bool,
    pub action_label: &'a str,
    pub info: &'a ClaimableEntryInfo<'a>,
}

pub(crate) struct ClaimGateParams<'a> {
    pub handle: &'a KbHandle,
    pub clean_id: &'a str,
    pub worker: &'a str,
    pub run_id: Option<&'a str>,
    pub ttl_secs: Option<u64>,
    pub durable: bool,
}

pub(crate) fn effective_worker<'a>(
    explicit: Option<&'a str>,
    scoped: &'a ScopedLibrary<'_>,
) -> &'a str {
    explicit
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&scoped.principal().actor)
}

pub(crate) fn require_claimable_entry<'a>(
    handle: &'a KbHandle,
    index: &SqliteIndex,
    clean_id: &str,
) -> Result<ClaimableEntryInfo<'a>, FesError> {
    let summary = index
        .get_entry_summary(handle.name(), clean_id)
        .ok_or_else(|| {
            FesError::new(
                ErrorCode::NotFound,
                format!("entry '{}:{clean_id}' not found in index", handle.name()),
            )
        })?;
    let tspec = handle
        .schema()
        .types
        .get(&summary.entry_type)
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

pub(crate) fn ensure_lease_owner_or_force(
    params: &LeaseOwnerCheck<'_>,
    index: &SqliteIndex,
) -> Result<Option<String>, FesError> {
    let key = params.handle.lease_key(params.clean_id);
    if let Some(lease) = index.active_lease_for(&key)? {
        if !params.force && lease.worker_id != params.caller {
            return Err(FesError::new(
                ErrorCode::LeaseHeld,
                format!(
                    "cannot {} '{}:{}': lease held by '{}', not '{}'",
                    params.action_label,
                    params.handle.name(),
                    params.clean_id,
                    lease.worker_id,
                    params.caller
                ),
            )
            .with_suggestion("Pass --force to override another worker's active lease."));
        }
    }
    let current_assignee = params
        .info
        .fields
        .get(&params.info.slots.assignee_field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let durable_holder = active_durable_claim_holder(&DurableHolderQuery {
        handle: params.handle,
        tspec: params.info.tspec,
        slots: &params.info.slots,
        clean_id: params.clean_id,
        disk_status: &params.info.disk_status,
        current_assignee,
    });
    if let Some(holder) = &durable_holder {
        if !params.force && holder != params.caller {
            return Err(FesError::new(
                ErrorCode::LeaseHeld,
                format!(
                    "cannot {} '{}:{}': durable claim held by '{}', not '{}'",
                    params.action_label,
                    params.handle.name(),
                    params.clean_id,
                    holder,
                    params.caller
                ),
            )
            .with_suggestion("Pass --force to override another worker's active durable claim."));
        }
    }
    Ok(durable_holder)
}

pub(crate) fn validate_keep_lease_transition(
    kb: &str,
    clean_id: &str,
    info: &ClaimableEntryInfo<'_>,
    to_status: &str,
    has_wal_lease: bool,
    has_durable_holder: bool,
) -> Result<(), FesError> {
    if info.tspec.is_status_settled(to_status) && (has_wal_lease || has_durable_holder) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "cannot keep lease (--keep-lease) when transitioning '{kb}:{clean_id}' to settled status '{to_status}'"
            ),
        )
        .with_suggestion(
            "Omit --keep-lease (set release_lease=true) when transitioning to a settled status.",
        ));
    }
    let left_in_progress = !to_status.eq_ignore_ascii_case(&info.slots.effective_in_progress_state);
    if left_in_progress && has_durable_holder {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "cannot keep durable lease (--keep-lease) when transitioning '{kb}:{clean_id}' out of '{}' to '{to_status}'",
                info.slots.effective_in_progress_state
            ),
        )
        .with_suggestion(
            "Omit --keep-lease (set release_lease=true) so both the WAL lease and durable claim are released together.",
        ));
    }
    Ok(())
}

pub(crate) fn claim_entry_with_gates(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    params: &ClaimGateParams<'_>,
) -> Result<ClaimLeaseOutcome, FesError> {
    if params.durable {
        scoped.require_capability(params.handle.name(), Capability::Write)?;
    }
    let info = require_claimable_entry(params.handle, index, params.clean_id)?;
    if params.durable || info.slots.write_through {
        return claim_write_through_locked(
            scoped,
            index,
            &WriteThroughClaimParams {
                handle: params.handle,
                clean_id: params.clean_id,
                worker: params.worker,
                run_id: params.run_id,
                ttl_secs: params.ttl_secs,
                allow_same_worker_renewal: true,
            },
        );
    }
    if info.tspec.is_status_settled(&info.disk_status) {
        return Err(FesError::new(
            ErrorCode::TransitionDenied,
            format!(
                "cannot claim '{}:{}': entry is in settled status '{}'",
                params.handle.name(),
                params.clean_id,
                info.disk_status
            ),
        )
        .with_suggestion("Settled items cannot be leased; pick an item from `fes queue ready`."));
    }

    let current_assignee = info
        .fields
        .get(&info.slots.assignee_field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let disk_claim = inspect_disk_claim_state(&DiskClaimQuery {
        handle: params.handle,
        tspec: info.tspec,
        slots: &info.slots,
        clean_id: params.clean_id,
        disk_status: &info.disk_status,
        current_assignee,
        enforce_frontmatter_holder: false,
    });
    let ttl = info.slots.effective_ttl_secs(params.ttl_secs);
    if let Some(out) =
        try_renew_existing_claim(index, params, &info, disk_claim.active_holder(), ttl)?
    {
        return Ok(out);
    }

    let reclaim_expired = matches!(disk_claim, DiskClaimState::Expired { .. });
    enforce_claim_readiness_gates_with_reclaim(
        scoped,
        index,
        params.handle,
        params.clean_id,
        &info,
        reclaim_expired,
    )?;
    let key = params.handle.lease_key(params.clean_id);
    index.claim_lease(&key, params.worker, params.run_id, ttl)
}

fn check_not_parked(
    kb: &str,
    clean_id: &str,
    info: &ClaimableEntryInfo<'_>,
    action: &str,
) -> Result<(), FesError> {
    let parked = info
        .fields
        .get(&info.slots.parked_awaiting_field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(awaiting) = parked {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!("cannot {action} '{kb}:{clean_id}': parked awaiting '{awaiting}'"),
        )
        .with_suggestion(format!(
            "Clear '{}' before claiming, or inspect with `fes queue check-ready {kb}:{clean_id}`.",
            info.slots.parked_awaiting_field
        )));
    }
    Ok(())
}

pub(crate) fn ensure_renewable_claim_state(
    kb: &str,
    clean_id: &str,
    info: &ClaimableEntryInfo<'_>,
    action: &str,
) -> Result<(), FesError> {
    let slots = &info.slots;
    let is_claimable_state = slots
        .dispatchable_states
        .iter()
        .any(|s| s.eq_ignore_ascii_case(&info.disk_status))
        || info
            .disk_status
            .eq_ignore_ascii_case(&slots.effective_in_progress_state);
    if !is_claimable_state {
        return Err(FesError::new(
            ErrorCode::TransitionDenied,
            format!(
                "cannot {action} '{kb}:{clean_id}': status is '{}', expected one of [{}] or '{}'",
                info.disk_status,
                slots.dispatchable_states.join(", "),
                slots.effective_in_progress_state
            ),
        )
        .with_suggestion(format!(
            "Run `fes queue check-ready {kb}:{clean_id}` to inspect readiness gates."
        )));
    }
    check_not_parked(kb, clean_id, info, action)
}

fn try_renew_existing_claim(
    index: &mut SqliteIndex,
    params: &ClaimGateParams<'_>,
    info: &ClaimableEntryInfo<'_>,
    durable_holder: Option<&str>,
    ttl_secs: u64,
) -> Result<Option<ClaimLeaseOutcome>, FesError> {
    let kb = params.handle.name();
    let key = params.handle.lease_key(params.clean_id);
    if let Some(existing) = index.active_lease_for(&key)? {
        if existing.worker_id != params.worker {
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
        ensure_renewable_claim_state(kb, params.clean_id, info, "claim")?;
        let renewed = index.claim_lease(&key, params.worker, params.run_id, ttl_secs)?;
        return Ok(Some(renewed));
    }

    if let Some(holder) = durable_holder {
        if holder != params.worker {
            return Err(FesError::new(
                ErrorCode::LeaseHeld,
                format!(
                    "entry '{kb}:{}' is durably claimed on disk by '{holder}'",
                    params.clean_id
                ),
            )
            .with_suggestion(format!(
                "Wait for '{holder}' to release, or run `fes queue release {kb}:{} --force` to take over.",
                params.clean_id
            )));
        }
        ensure_renewable_claim_state(kb, params.clean_id, info, "claim")?;
        let mut out = index.claim_lease(&key, params.worker, params.run_id, ttl_secs)?;
        out.renewed = true;
        return Ok(Some(out));
    }
    Ok(None)
}

pub(crate) fn enforce_claim_readiness_gates_with_reclaim(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    handle: &KbHandle,
    clean_id: &str,
    info: &ClaimableEntryInfo<'_>,
    reclaim_expired: bool,
) -> Result<(), FesError> {
    let kb = handle.name();
    let slots = &info.slots;
    let status_ok = slots.is_state_claimable(&info.disk_status)
        || (reclaim_expired
            && info
                .disk_status
                .eq_ignore_ascii_case(&slots.effective_in_progress_state));
    if !status_ok {
        return Err(FesError::new(
            ErrorCode::TransitionDenied,
            format!(
                "cannot claim '{kb}:{clean_id}': status is '{}', expected one of [{}]",
                info.disk_status,
                slots.dispatchable_states.join(", ")
            ),
        )
        .with_suggestion(format!(
            "Run `fes queue check-ready {kb}:{clean_id}` to inspect readiness gates."
        )));
    }

    check_not_parked(kb, clean_id, info, "claim")?;
    check_claim_retest_and_exclusions(kb, clean_id, &info.entry_type, &info.fields, slots)?;
    check_blockers_and_gates(
        scoped,
        index,
        &GateCheckSpec {
            kb,
            clean_id,
            info,
            action: "claim",
            gates: &slots.ready_gates,
            always_check_depends_on: slots.exclusions.exclude_blocked,
        },
    )
}

struct GateCheckSpec<'a> {
    kb: &'a str,
    clean_id: &'a str,
    info: &'a ClaimableEntryInfo<'a>,
    action: &'a str,
    gates: &'a [String],
    always_check_depends_on: bool,
}

fn check_blockers_and_gates(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    spec: &GateCheckSpec<'_>,
) -> Result<(), FesError> {
    let enforce_blockers = spec.action != "claim"
        || spec.info.slots.exclusions.exclude_blocked
        || spec.gates.iter().any(|g| g == "no_unresolved_blockers");
    let check_deps =
        spec.always_check_depends_on || spec.gates.iter().any(|g| g == "no_unresolved_blockers");
    let unresolved = if enforce_blockers {
        collect_unresolved_blockers(scoped, index, spec.kb, spec.info, check_deps)?
    } else {
        Vec::new()
    };
    if !unresolved.is_empty() {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!(
                "cannot {} '{}:{}': unresolved blocker(s): {}",
                spec.action,
                spec.kb,
                spec.clean_id,
                unresolved.join(", ")
            ),
        )
        .with_suggestion(format!(
            "Settle blocking entries first or inspect with `fes queue check-ready {}:{}`.",
            spec.kb, spec.clean_id
        )));
    }
    let missing = missing_board_gates(scoped, index, spec.kb, spec.clean_id, spec.gates);
    if !missing.is_empty() {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!(
                "cannot {} '{}:{}': unsatisfied gate(s): {}",
                spec.action,
                spec.kb,
                spec.clean_id,
                missing.join(", ")
            ),
        )
        .with_suggestion(format!(
            "Satisfy configured board gates before running `fes queue {}`.",
            spec.action
        )));
    }
    Ok(())
}

fn collect_unresolved_blockers(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    kb: &str,
    info: &ClaimableEntryInfo<'_>,
    include_depends_on: bool,
) -> Result<Vec<String>, FesError> {
    let blocked_by_refs = extract_blocked_by(&info.fields, &info.slots.blocked_by_field);
    let depends_on_refs = if include_depends_on {
        extract_blocked_by(&info.fields, "depends_on")
    } else {
        Vec::new()
    };
    if blocked_by_refs.is_empty() && depends_on_refs.is_empty() {
        return Ok(Vec::new());
    }
    let collected = collect_queue(scoped, index, None)?;
    let mut unresolved = Vec::new();
    for raw in blocked_by_refs {
        let (kb_opt, bid) = split_entry_ref(&raw);
        let bkb = kb_opt.unwrap_or(kb);
        if !blocker_is_settled(scoped, index, &collected, bkb, bid) {
            unresolved.push(format!("blocked_by '{raw}'"));
        }
    }
    for raw in depends_on_refs {
        let (kb_opt, did) = split_entry_ref(&raw);
        let dkb = kb_opt.unwrap_or(kb);
        if !dep_is_settled_or_absent(scoped, index, &collected, dkb, did) {
            unresolved.push(format!("depends_on '{raw}'"));
        }
    }
    Ok(unresolved)
}

pub(crate) fn enforce_submit_gates(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    handle: &KbHandle,
    clean_id: &str,
    info: &ClaimableEntryInfo<'_>,
) -> Result<(), FesError> {
    let mut gates = info.slots.ready_gates.clone();
    for g in &info.slots.review_gates {
        if !gates.contains(g) {
            gates.push(g.clone());
        }
    }
    check_blockers_and_gates(
        scoped,
        index,
        &GateCheckSpec {
            kb: handle.name(),
            clean_id,
            info,
            action: "submit",
            gates: &gates,
            always_check_depends_on: false,
        },
    )
}

pub(crate) struct ReviewApproveGateCheck<'a> {
    pub handle: &'a KbHandle,
    pub clean_id: &'a str,
    pub info: &'a ClaimableEntryInfo<'a>,
    pub reviewer: &'a str,
    pub force: bool,
}

pub(crate) fn enforce_review_approve_gates(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    check: &ReviewApproveGateCheck<'_>,
) -> Result<(), FesError> {
    let kb = check.handle.name();
    if !check.force {
        if let Some(submitter) =
            latest_submitter_for_review(check.handle, check.clean_id, check.info)
        {
            if submitter.eq_ignore_ascii_case(check.reviewer.trim()) {
                return Err(FesError::new(
                    ErrorCode::TransitionDenied,
                    format!(
                        "cannot self-approve '{kb}:{}': reviewer '{}' matches submitter '{submitter}'",
                        check.clean_id, check.reviewer
                    ),
                )
                .with_suggestion(
                    "Have an independent reviewer run `fes queue review --approve --reviewer <other>`, or pass `--force` to override.",
                ));
            }
        }
    }
    check_blockers_and_gates(
        scoped,
        index,
        &GateCheckSpec {
            kb,
            clean_id: check.clean_id,
            info: check.info,
            action: "approve",
            gates: &check.info.slots.done_gates,
            always_check_depends_on: false,
        },
    )
}
