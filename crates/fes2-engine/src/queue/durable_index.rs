//! Reads durable-claim state from the index table `idx_durable_claim`, so that `queue ready` and
//! `queue board` do not read a `.kb/meta/*.jsonl` file for every entry.

use crate::authz::ScopedLibrary;
use crate::queue::durable::{
    can_set_in_progress_state, frontmatter_fallback_claim_state, is_disk_status_claimable_for,
    parse_rfc3339_utc, DiskClaimState,
};
use crate::queue::slots::ClaimableSlots;
use chrono::{DateTime, Utc};
use fes2_index::{IndexedDurableClaim, SqliteIndex};
use fes2_model::{Capability, FesError, QueueItem, TypeSpec};

pub(crate) struct IndexedClaimQuery<'a> {
    pub tspec: &'a TypeSpec,
    pub slots: &'a ClaimableSlots,
    pub disk_status: &'a str,
    pub current_assignee: Option<&'a str>,
    pub enforce_frontmatter_holder: bool,
    pub indexed_claim: Option<&'a IndexedDurableClaim>,
}

pub(crate) fn latest_indexed_claim_released_after(
    claim: Option<&IndexedDurableClaim>,
    since: DateTime<Utc>,
) -> bool {
    let since_ns = since.timestamp_nanos_opt().unwrap_or_else(|| {
        if since.timestamp() < 0 {
            i64::MIN
        } else {
            i64::MAX
        }
    });
    claim
        .and_then(|c| c.released_at_ns)
        .is_some_and(|rel_ns| rel_ns >= since_ns)
}

/// Evaluates durable claim state purely from SQLite `idx_durable_claim` + frontmatter (zero `.kb/meta/` disk I/O).
pub(crate) fn inspect_indexed_claim_state(q: &IndexedClaimQuery<'_>) -> DiskClaimState {
    if q.tspec.is_status_settled(q.disk_status)
        || q.disk_status.eq_ignore_ascii_case(&q.slots.review_state)
    {
        return DiskClaimState::Unclaimed;
    }
    let in_claimed_state = q
        .disk_status
        .eq_ignore_ascii_case(&q.slots.effective_in_progress_state);
    if can_set_in_progress_state(q.tspec, q.slots) && !in_claimed_state {
        return DiskClaimState::Unclaimed;
    }
    let check_assignee_match =
        q.tspec.fields.contains_key(&q.slots.assignee_field) || q.slots.write_through;
    if let Some(claim) = q.indexed_claim {
        if let Some(meta_state) =
            eval_indexed_claim_row(claim, q.slots, q.current_assignee, check_assignee_match)
        {
            return meta_state;
        }
    }
    frontmatter_fallback_claim_state(
        q.slots,
        in_claimed_state,
        q.current_assignee,
        q.enforce_frontmatter_holder,
    )
}

pub(crate) fn active_durable_claim_holder_from_index(q: &IndexedClaimQuery<'_>) -> Option<String> {
    inspect_indexed_claim_state(q)
        .active_holder()
        .map(str::to_owned)
}

fn eval_indexed_claim_row(
    claim: &IndexedDurableClaim,
    slots: &ClaimableSlots,
    current_assignee: Option<&str>,
    check_assignee_match: bool,
) -> Option<DiskClaimState> {
    if !matches!(claim.action.as_str(), "claimed" | "renewed") {
        return None;
    }
    if claim
        .post_claim_transitions
        .iter()
        .any(|to| !to.eq_ignore_ascii_case(&slots.effective_in_progress_state))
    {
        return None;
    }
    let worker = claim
        .worker_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    if check_assignee_match && current_assignee.map(str::trim) != Some(worker) {
        return None;
    }
    let expired = claim
        .expires_at
        .as_deref()
        .and_then(parse_rfc3339_utc)
        .is_some_and(|dt| dt <= Utc::now());
    if expired {
        return Some(DiskClaimState::Expired {
            previous_holder: worker.to_owned(),
        });
    }
    Some(DiskClaimState::Active {
        holder: worker.to_owned(),
        from_meta: true,
        run_id: claim.run_id.clone(),
    })
}

/// Returns `true` if `item` is eligible to be dispatched given its disk status and SQLite-projected durable claim state.
pub(crate) fn item_status_and_claim_ready(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    item: &QueueItem,
    slots: &ClaimableSlots,
    indexed_claim: Option<&IndexedDurableClaim>,
) -> Result<bool, FesError> {
    let mut disk_state = DiskClaimState::Unclaimed;
    if let Ok(handle) = scoped.resolve_kb_for(Some(&item.kb), Capability::Read) {
        if let Some(tspec) = handle.schema().get_type_spec(&item.entry_type) {
            let current_assignee =
                index.scalar_field_value(&item.kb, &item.id, &slots.assignee_field)?;
            disk_state = inspect_indexed_claim_state(&IndexedClaimQuery {
                tspec,
                slots,
                disk_status: &item.disk_status,
                current_assignee: current_assignee.as_deref(),
                enforce_frontmatter_holder: false,
                indexed_claim,
            });
        }
    }
    Ok(is_disk_status_claimable_for(
        slots,
        &item.disk_status,
        &disk_state,
    ))
}
