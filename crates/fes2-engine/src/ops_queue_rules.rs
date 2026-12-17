#[path = "ops_queue_asks_rules.rs"]
mod asks_rules;

pub(crate) use asks_rules::{parse_ask_or_fallback, AskExtractInput};

use crate::library::KbHandle;
use crate::ops_queue_durable::{active_durable_claim_holder, DurableHolderQuery};
use crate::ops_queue_helpers::{BoardLaneSpec, ClaimableSlots};
use chrono::{DateTime, NaiveDate, Utc};
use fes2_index::{QueueEntryRow, SqliteIndex};
use fes2_model::{
    is_default_settled_status, ErrorCode, FesError, LeaseRecord, QueueItem, ReadScope, TypeSpec,
};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Debug, Clone)]
pub(crate) enum ExcludeScalar {
    Str(String),
    Bool(bool),
    Num(f64, String),
}

impl ExcludeScalar {
    fn display(&self) -> String {
        match self {
            Self::Str(s) => s.clone(),
            Self::Bool(b) => b.to_string(),
            Self::Num(_, raw) => raw.clone(),
        }
    }

    fn matches_json_scalar(&self, val: &Value) -> bool {
        match (self, val) {
            (Self::Str(r), Value::String(s)) => s.trim().eq_ignore_ascii_case(r.trim()),
            (Self::Str(r), Value::Bool(b)) => {
                r.trim()
                    .eq_ignore_ascii_case(if *b { "true" } else { "false" })
            }
            (Self::Str(r), Value::Number(n)) => n.to_string() == r.trim(),
            (Self::Bool(rb), Value::Bool(b)) => b == rb,
            (Self::Bool(rb), Value::String(s)) => {
                s.trim()
                    .eq_ignore_ascii_case(if *rb { "true" } else { "false" })
            }
            (Self::Num(rn, raw), Value::Number(n)) => {
                n.as_f64().is_some_and(|v| (v - rn).abs() < f64::EPSILON) || n.to_string() == *raw
            }
            (Self::Num(_, raw), Value::String(s)) => s.trim() == raw,
            (
                Self::Str(_) | Self::Bool(_) | Self::Num(_, _),
                Value::Null | Value::Array(_) | Value::Object(_),
            )
            | (Self::Bool(_), Value::Number(_))
            | (Self::Num(_, _), Value::Bool(_)) => false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ClaimableExclusions {
    pub exclude_id_prefixes: Vec<String>,
    pub exclude_assignees: Vec<String>,
    pub exclude_fields: Vec<(String, Vec<ExcludeScalar>)>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ClaimableAskSlots {
    pub ask_for_field: Option<String>,
    pub ask_kind_field: Option<String>,
    pub park_until_field: Option<String>,
}

impl ClaimableAskSlots {
    pub(crate) fn has_explicit_config(&self) -> bool {
        self.ask_for_field.is_some()
            || self.ask_kind_field.is_some()
            || self.park_until_field.is_some()
    }
}

fn yaml_non_empty_strings(map: &serde_yaml::Mapping, key: &str) -> Vec<String> {
    map.get(serde_yaml::Value::String(key.to_owned()))
        .and_then(serde_yaml::Value::as_sequence)
        .map(|seq| {
            seq.iter()
                .filter_map(serde_yaml::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn yaml_to_exclude_scalar(v: &serde_yaml::Value) -> Option<ExcludeScalar> {
    match v {
        serde_yaml::Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| ExcludeScalar::Str(trimmed.to_owned()))
        }
        serde_yaml::Value::Bool(b) => Some(ExcludeScalar::Bool(*b)),
        serde_yaml::Value::Number(n) => {
            let raw = n.to_string();
            n.as_f64().map(|f| ExcludeScalar::Num(f, raw))
        }
        serde_yaml::Value::Null
        | serde_yaml::Value::Sequence(_)
        | serde_yaml::Value::Mapping(_)
        | serde_yaml::Value::Tagged(_) => None,
    }
}

pub(crate) fn parse_claimable_exclusions(
    proto_map: Option<&serde_yaml::Mapping>,
) -> ClaimableExclusions {
    let Some(map) = proto_map else {
        return ClaimableExclusions::default();
    };
    let exclude_id_prefixes = yaml_non_empty_strings(map, "exclude_id_prefixes");
    let exclude_assignees = yaml_non_empty_strings(map, "exclude_assignees");
    let mut exclude_fields = Vec::new();
    if let Some(ef_map) = map
        .get(serde_yaml::Value::String("exclude_fields".to_owned()))
        .and_then(serde_yaml::Value::as_mapping)
    {
        for (k, v) in ef_map {
            let Some(field) = k.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let vals: Vec<ExcludeScalar> = match v {
                serde_yaml::Value::Sequence(seq) => {
                    seq.iter().filter_map(yaml_to_exclude_scalar).collect()
                }
                serde_yaml::Value::String(_)
                | serde_yaml::Value::Bool(_)
                | serde_yaml::Value::Number(_) => yaml_to_exclude_scalar(v).into_iter().collect(),
                serde_yaml::Value::Null
                | serde_yaml::Value::Mapping(_)
                | serde_yaml::Value::Tagged(_) => Vec::new(),
            };
            if !vals.is_empty() {
                exclude_fields.push((field.to_owned(), vals));
            }
        }
    }
    ClaimableExclusions {
        exclude_id_prefixes,
        exclude_assignees,
        exclude_fields,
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

fn value_matches_exclude(val: &Value, expected: &ExcludeScalar) -> bool {
    match val {
        Value::Array(arr) => arr.iter().any(|el| expected.matches_json_scalar(el)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_) => {
            expected.matches_json_scalar(val)
        }
    }
}

fn field_assignees(fields: &serde_json::Map<String, Value>, assignee_field: &str) -> Vec<String> {
    match fields.get(assignee_field) {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![trimmed.to_owned()]
            }
        }
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        None | Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_)) => {
            Vec::new()
        }
    }
}

fn resolve_dotted_map_path<'a>(
    fields: &'a serde_json::Map<String, Value>,
    path: &str,
) -> Option<&'a Value> {
    let mut parts = path.split('.');
    let mut cur = fields.get(parts.next()?)?;
    for part in parts {
        cur = cur.as_object()?.get(part)?;
    }
    Some(cur)
}

fn collect_entry_assignees(
    fields: &serde_json::Map<String, Value>,
    assignee_field: &str,
) -> Vec<String> {
    let primary = field_assignees(fields, assignee_field);
    if !primary.is_empty() {
        return primary;
    }
    for fallback in ["assignee", "owner"] {
        if fallback != assignee_field {
            let found = field_assignees(fields, fallback);
            if !found.is_empty() {
                return found;
            }
        }
    }
    Vec::new()
}

pub(crate) fn claimable_exclusion_reasons(
    id: &str,
    fields: &serde_json::Map<String, Value>,
    slots: &ClaimableSlots,
) -> Vec<String> {
    let mut reasons = Vec::new();
    let lower_id = id.to_ascii_lowercase();
    for prefix in &slots.exclusions.exclude_id_prefixes {
        if lower_id.starts_with(&prefix.to_ascii_lowercase()) {
            reasons.push(format!("excluded by claimable rule: id prefix '{prefix}'"));
            break;
        }
    }
    if !slots.exclusions.exclude_assignees.is_empty() {
        for assignee in collect_entry_assignees(fields, &slots.assignee_field) {
            if slots
                .exclusions
                .exclude_assignees
                .iter()
                .any(|ex| ex.eq_ignore_ascii_case(&assignee))
            {
                reasons.push(format!("excluded by claimable rule: assignee '{assignee}'"));
                break;
            }
        }
    }
    for (field, disallowed) in &slots.exclusions.exclude_fields {
        let val_opt = fields.get(field).or_else(|| {
            field
                .contains('.')
                .then(|| resolve_dotted_map_path(fields, field))
                .flatten()
        });
        if let Some(val) = val_opt {
            if let Some(hit) = disallowed
                .iter()
                .find(|exp| value_matches_exclude(val, exp))
            {
                reasons.push(format!(
                    "excluded by claimable rule: field '{field}'={}",
                    hit.display()
                ));
            }
        }
    }
    reasons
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
    let durable_claimed = lease.is_none()
        && handle
            .schema()
            .types
            .get(&row.entry_type)
            .is_some_and(|tspec| {
                let current_assignee = fields
                    .get(&slots.assignee_field)
                    .and_then(Value::as_str)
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
        .and_then(Value::as_str)
        .map(str::to_owned);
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
    let exclusion_reasons = claimable_exclusion_reasons(&row.id, &fields, slots);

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
    let exclusions = claimable_exclusion_reasons(clean_id, fields, slots);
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
