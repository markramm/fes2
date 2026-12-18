#[path = "ops_queue_asks_rules.rs"]
mod asks_rules;
#[path = "ops_queue_exclusions.rs"]
mod exclusions;

pub(crate) use asks_rules::{parse_ask_or_fallback, AskExtractInput};
pub(crate) use exclusions::{
    claimable_exclusion_reasons, is_excluded_for_retest_due, parse_claimable_exclusions,
    wildcard_matches_ci, yaml_non_empty_strings, ClaimableExclusions,
};

use crate::library::KbHandle;
use crate::ops_queue_durable::{
    active_durable_claim_holder, inspect_disk_claim_state, latest_durable_claim_released_after,
    DiskClaimQuery, DiskClaimState, DurableHolderQuery,
};
use crate::ops_queue_helpers::{BoardLaneSpec, ClaimableSlots};
use chrono::{DateTime, NaiveDate, Utc};
use fes2_index::{QueueEntryRow, SqliteIndex};
use fes2_model::{
    is_default_settled_status, ErrorCode, FesError, FieldType, LeaseRecord, QueueItem, ReadScope,
    TypeSpec,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default)]
pub(crate) struct ClaimablePolicyConfig {
    pub write_through: bool,
    pub claimed_state: Option<String>,
    pub release_state: Option<String>,
    pub default_ttl_secs: Option<u64>,
    pub claimable_states: Vec<String>,
    pub allow_reclaim_in_progress: bool,
}

pub(crate) fn canonicalize_state_name(tspec: &TypeSpec, state_field: &str, raw: &str) -> String {
    if let Some(sm) = &tspec.state_machine {
        if let Some(found) = sm.states.iter().find(|s| s.eq_ignore_ascii_case(raw)) {
            return found.clone();
        }
    }
    if let Some(fspec) = tspec.fields.get(state_field) {
        if fspec.field_type == FieldType::Select {
            if let Some(found) = fspec.options.iter().find(|o| o.eq_ignore_ascii_case(raw)) {
                return found.clone();
            }
        }
    }
    raw.to_owned()
}

pub(crate) fn parse_claimable_policy_config(
    proto_map: Option<&serde_yaml::Mapping>,
) -> ClaimablePolicyConfig {
    let Some(map) = proto_map else {
        return ClaimablePolicyConfig::default();
    };
    let opt_str = |key: &str| -> Option<String> {
        map.get(serde_yaml::Value::String(key.to_owned()))
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let opt_bool = |key: &str| -> bool {
        map.get(serde_yaml::Value::String(key.to_owned()))
            .and_then(serde_yaml::Value::as_bool)
            .unwrap_or(false)
    };
    let default_ttl_secs = map
        .get(serde_yaml::Value::String("default_ttl_secs".to_owned()))
        .and_then(serde_yaml::Value::as_u64);
    let claimable_states: Vec<String> = yaml_non_empty_strings(map, "claimable_states")
        .into_iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    ClaimablePolicyConfig {
        write_through: opt_bool("write_through"),
        claimed_state: opt_str("claimed_state"),
        release_state: opt_str("release_state"),
        default_ttl_secs,
        claimable_states,
        allow_reclaim_in_progress: opt_bool("allow_reclaim_in_progress"),
    }
}

impl ClaimableSlots {
    pub(crate) fn allows_in_progress_reclaim(&self) -> bool {
        self.allow_reclaim_in_progress
            || self
                .claimable_states
                .iter()
                .any(|s| s.eq_ignore_ascii_case(&self.effective_in_progress_state))
    }

    pub(crate) fn is_state_claimable(&self, status: &str) -> bool {
        self.dispatchable_states
            .iter()
            .any(|s| s.eq_ignore_ascii_case(status))
            || self
                .claimable_states
                .iter()
                .any(|s| s.eq_ignore_ascii_case(status))
            || (self.allow_reclaim_in_progress
                && status.eq_ignore_ascii_case(&self.effective_in_progress_state))
    }

    pub(crate) fn effective_ttl_secs(&self, explicit: Option<u64>) -> u64 {
        explicit
            .or(self.default_ttl_secs)
            .unwrap_or(fes2_model::param_bounds::DEFAULT_LEASE_TTL_SECS)
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ClaimableAskSlots {
    pub ask_for_field: Option<String>,
    pub ask_kind_field: Option<String>,
    pub park_until_field: Option<String>,
    pub raw_ask_fields: BTreeMap<String, String>,
}

impl ClaimableAskSlots {
    pub(crate) fn has_explicit_config(&self) -> bool {
        self.ask_for_field.is_some()
            || self.ask_kind_field.is_some()
            || self.park_until_field.is_some()
    }
}

pub(crate) fn parse_claimable_ask_slots(
    proto_map: Option<&serde_yaml::Mapping>,
) -> ClaimableAskSlots {
    let Some(map) = proto_map else {
        return ClaimableAskSlots::default();
    };
    let opt_str = |m: &serde_yaml::Mapping, key: &str| -> Option<String> {
        m.get(serde_yaml::Value::String(key.to_owned()))
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let ask_fields = map
        .get(serde_yaml::Value::String("ask_fields".to_owned()))
        .and_then(serde_yaml::Value::as_mapping);
    let mut raw_ask_fields = BTreeMap::new();
    if let Some(af) = ask_fields {
        for (k, v) in af {
            if let (Some(ks), Some(vs)) = (
                k.as_str().map(str::trim).filter(|s| !s.is_empty()),
                v.as_str().map(str::trim).filter(|s| !s.is_empty()),
            ) {
                raw_ask_fields.insert(ks.to_owned(), vs.to_owned());
            }
        }
    }
    let ask_for_field =
        opt_str(map, "ask_for").or_else(|| ask_fields.and_then(|af| opt_str(af, "for")));
    let ask_kind_field =
        opt_str(map, "ask_kind").or_else(|| ask_fields.and_then(|af| opt_str(af, "kind")));
    let park_until_field = opt_str(map, "park_until")
        .or_else(|| ask_fields.and_then(|af| opt_str(af, "park_until")))
        .or_else(|| ask_fields.and_then(|af| opt_str(af, "expires")));
    ClaimableAskSlots {
        ask_for_field,
        ask_kind_field,
        park_until_field,
        raw_ask_fields,
    }
}

pub(crate) fn parse_naive_date(raw: &str) -> Option<NaiveDate> {
    let trimmed = raw.trim();
    if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        return Some(d);
    }
    DateTime::parse_from_rfc3339(trimmed)
        .ok()
        .map(|dt| dt.with_timezone(&Utc).date_naive())
}

pub(crate) fn future_retest_reason(retest_after: Option<&str>, today: NaiveDate) -> Option<String> {
    let raw = retest_after.map(str::trim).filter(|s| !s.is_empty())?;
    let date = parse_naive_date(raw)?;
    (date > today).then(|| format!("retest_after in future: {raw}"))
}

pub(crate) fn extract_blocked_by(
    fields: &serde_json::Map<String, Value>,
    field: &str,
) -> Vec<String> {
    match fields.get(field) {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        Some(Value::String(s)) if !s.trim().is_empty() => vec![s.clone()],
        None
        | Some(
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_),
        ) => Vec::new(),
    }
}

pub(crate) struct BuiltQueueRow {
    pub item: QueueItem,
    pub depends_on: Vec<String>,
    pub parked_awaiting: Option<String>,
    pub exclusion_reasons: Vec<String>,
}

fn reconcile_row_lease_with_disk(
    handle: &KbHandle,
    row: &QueueEntryRow,
    disk_status: &str,
    fields: &serde_json::Map<String, Value>,
    slots: &ClaimableSlots,
    lease: Option<LeaseRecord>,
) -> (Option<LeaseRecord>, String) {
    let current_assignee = fields
        .get(&slots.assignee_field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let tspec_opt = handle.schema().get_type_spec(&row.entry_type);
    if slots.write_through {
        if let Some(tspec) = tspec_opt {
            let disk_state = inspect_disk_claim_state(&DiskClaimQuery {
                handle,
                tspec,
                slots,
                clean_id: &row.id,
                disk_status,
                current_assignee,
                enforce_frontmatter_holder: true,
            });
            return match disk_state {
                DiskClaimState::Active { holder, .. } => {
                    let matching = lease.filter(|l| l.worker_id == holder);
                    (matching, slots.effective_in_progress_state.clone())
                }
                DiskClaimState::Expired { .. } | DiskClaimState::Unclaimed => {
                    (None, disk_status.to_owned())
                }
            };
        }
    }
    let lease =
        lease.filter(|l| !latest_durable_claim_released_after(handle, &row.id, l.claimed_at));
    let durable_claimed = lease.is_none()
        && tspec_opt.is_some_and(|tspec| {
            active_durable_claim_holder(&DurableHolderQuery {
                handle,
                tspec,
                slots,
                clean_id: &row.id,
                disk_status,
                current_assignee,
            })
            .is_some()
        });
    let effective_status = if lease.is_some() || durable_claimed {
        slots.effective_in_progress_state.clone()
    } else {
        disk_status.to_owned()
    };
    (lease, effective_status)
}

pub(crate) fn build_queue_item_from_row(
    handle: &KbHandle,
    row: QueueEntryRow,
    slots: &ClaimableSlots,
    lease: Option<LeaseRecord>,
) -> BuiltQueueRow {
    let kb_name = handle.name();
    let fields: serde_json::Map<String, Value> =
        serde_json::from_str(&row.fields_json).unwrap_or_default();
    let disk_status = fields
        .get(&slots.state_field)
        .and_then(Value::as_str)
        .or_else(|| fields.get("status").and_then(Value::as_str))
        .unwrap_or("open")
        .to_owned();
    let (lease, effective_status) =
        reconcile_row_lease_with_disk(handle, &row, &disk_status, &fields, slots, lease);
    let priority = fields
        .get(&slots.priority_field)
        .and_then(fes2_model::value_as_key_str);
    let rank = fields.get(&slots.rank_field).and_then(Value::as_f64);
    let blocked_by = extract_blocked_by(&fields, &slots.blocked_by_field);
    let depends_on = extract_blocked_by(&fields, "depends_on");
    let opt_str = |k: &str| {
        fields
            .get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let parked_awaiting = opt_str(&slots.parked_awaiting_field);
    let retest_after = opt_str(&slots.retest_after_field);
    let parked = parked_awaiting.is_some();
    let exclusion_reasons = claimable_exclusion_reasons(&row.id, &row.entry_type, &fields, slots);

    BuiltQueueRow {
        item: QueueItem {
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
        exclusion_reasons,
    }
}

pub(crate) fn is_settled_board_lane(tspec: &TypeSpec, spec: &BoardLaneSpec) -> bool {
    !spec.include_active_leases
        && !spec.states.is_empty()
        && spec
            .states
            .iter()
            .all(|st| tspec.is_status_settled(st) || is_default_settled_status(st))
}

pub(crate) fn check_claim_retest_and_exclusions(
    kb: &str,
    clean_id: &str,
    entry_type: &str,
    fields: &serde_json::Map<String, Value>,
    slots: &ClaimableSlots,
) -> Result<(), FesError> {
    let retest = fields
        .get(&slots.retest_after_field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(reason) = future_retest_reason(retest, Utc::now().date_naive()) {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!("cannot claim '{kb}:{clean_id}': {reason}"),
        )
        .with_suggestion(format!(
            "Wait until '{}' passes or clear it before claiming; inspect with `fes queue check-ready {kb}:{clean_id}`.",
            slots.retest_after_field
        )));
    }
    let exclusions = claimable_exclusion_reasons(clean_id, entry_type, fields, slots);
    if !exclusions.is_empty() {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!("cannot claim '{kb}:{clean_id}': {}", exclusions.join("; ")),
        )
        .with_suggestion(format!(
            "This entry is excluded by protocols.claimable rules in kb.yaml; inspect with `fes queue check-ready {kb}:{clean_id}`."
        )));
    }
    Ok(())
}

/// Applies per-request `--exclude-prefix` and `--leaf-only` filters to ready/pull-next queue items.
pub(crate) fn apply_queue_item_filters(
    items: &mut Vec<QueueItem>,
    index: &SqliteIndex,
    scope: &ReadScope,
    exclude_prefixes: &[String],
    leaf_only: bool,
) -> Result<(), FesError> {
    let mut clean_prefixes = Vec::with_capacity(exclude_prefixes.len());
    for raw in exclude_prefixes {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "exclude_prefixes entries must be non-empty",
            ));
        }
        clean_prefixes.push(trimmed.to_ascii_lowercase());
    }
    if clean_prefixes.is_empty() && !leaf_only {
        return Ok(());
    }
    let parent_targets: BTreeSet<(String, String)> = if leaf_only {
        index.referenced_parent_targets_in_scope(scope)?
    } else {
        BTreeSet::new()
    };
    items.retain(|item| {
        let lower_id = item.id.to_ascii_lowercase();
        if clean_prefixes.iter().any(|p| lower_id.starts_with(p)) {
            return false;
        }
        if leaf_only {
            if lower_id.starts_with("epic-") {
                return false;
            }
            if parent_targets.contains(&(item.kb.clone(), item.id.clone())) {
                return false;
            }
            if let Some(kind) = index.scalar_field_value(&item.kb, &item.id, "kind") {
                let k = kind.trim();
                if k.eq_ignore_ascii_case("epic") || k.eq_ignore_ascii_case("milestone") {
                    return false;
                }
            }
        }
        true
    });
    Ok(())
}
