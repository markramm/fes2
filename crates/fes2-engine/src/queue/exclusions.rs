//! The `exclude_*` rules of a type's `claimable:` block: which items dispatch leaves out, by id
//! prefix, type, assignee or field value, and the reason given for each.

use crate::queue::slots::ClaimableSlots;
use fes2_model::{ClaimableBinding, ExcludeScalarValue, QueueItem};
use serde_json::Value;

#[derive(Debug, Clone)]
pub(crate) enum ExcludeScalar {
    Str(String),
    Bool(bool),
    Num(f64, String),
}

impl ExcludeScalar {
    pub(crate) fn display(&self) -> String {
        match self {
            Self::Str(s) => s.clone(),
            Self::Bool(b) => b.to_string(),
            Self::Num(_, raw) => raw.clone(),
        }
    }

    pub(crate) fn to_json_value(&self) -> Value {
        match self {
            Self::Str(s) => Value::String(s.clone()),
            Self::Bool(b) => Value::Bool(*b),
            Self::Num(n, raw) => raw
                .parse::<i64>()
                .map(|i| Value::Number(i.into()))
                .ok()
                .or_else(|| serde_json::Number::from_f64(*n).map(Value::Number))
                .unwrap_or_else(|| Value::String(raw.clone())),
        }
    }

    pub(crate) fn matches_json_scalar(&self, val: &Value) -> bool {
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

#[derive(Debug, Clone)]
pub(crate) struct ClaimableExclusions {
    pub exclude_id_prefixes: Vec<String>,
    pub exclude_types: Vec<String>,
    pub exclude_assignees: Vec<String>,
    pub exclude_if_present: Vec<String>,
    pub exclude_blocked: bool,
    pub exclude_fields: Vec<(String, Vec<ExcludeScalar>)>,
}

impl Default for ClaimableExclusions {
    fn default() -> Self {
        Self {
            exclude_id_prefixes: Vec::new(),
            exclude_types: Vec::new(),
            exclude_assignees: Vec::new(),
            exclude_if_present: Vec::new(),
            exclude_blocked: true,
            exclude_fields: Vec::new(),
        }
    }
}

/// Case-insensitive wildcard matcher supporting `*` (0+ chars) and `?` (1 char) in `O(T)` space.
pub(crate) fn wildcard_matches_ci(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.trim().to_ascii_lowercase().chars().collect();
    let txt: Vec<char> = text.trim().to_ascii_lowercase().chars().collect();
    let mut prev = vec![false; txt.len() + 1];
    let mut curr = vec![false; txt.len() + 1];
    prev[0] = true;
    for &p in &pat {
        curr[0] = p == '*' && prev[0];
        for (j, &t) in txt.iter().enumerate() {
            curr[j + 1] = match p {
                '*' => prev[j + 1] || curr[j],
                '?' => prev[j],
                ch => prev[j] && ch == t,
            };
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[txt.len()]
}

/// Returns `true` when `val` counts as present for `exclude_if_present`:
/// non-null, non-empty string/array/object, any number, or boolean `true`.
/// Boolean `false`, `null`, empty/whitespace strings, and empty arrays/objects do NOT exclude.
pub(crate) fn value_is_present_for_exclusion(val: &Value) -> bool {
    match val {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(_) => true,
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(arr) => !arr.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

pub(crate) fn parse_claimable_exclusions(claimable: &ClaimableBinding) -> ClaimableExclusions {
    let exclude_fields = claimable
        .exclude_fields
        .iter()
        .map(|(field, vals)| {
            let mapped = vals
                .iter()
                .map(|v| match v {
                    ExcludeScalarValue::Str(s) => ExcludeScalar::Str(s.clone()),
                    ExcludeScalarValue::Bool(b) => ExcludeScalar::Bool(*b),
                    ExcludeScalarValue::Num(f, raw) => ExcludeScalar::Num(*f, raw.clone()),
                })
                .collect();
            (field.clone(), mapped)
        })
        .collect();
    ClaimableExclusions {
        exclude_id_prefixes: claimable.exclude_id_prefixes.clone(),
        exclude_types: claimable.exclude_types.clone(),
        exclude_assignees: claimable.exclude_assignees.clone(),
        exclude_if_present: claimable.exclude_if_present.clone(),
        exclude_blocked: claimable.exclude_blocked,
        exclude_fields,
    }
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

fn lookup_field<'a>(fields: &'a serde_json::Map<String, Value>, field: &str) -> Option<&'a Value> {
    fields.get(field).or_else(|| {
        field
            .contains('.')
            .then(|| resolve_dotted_map_path(fields, field))
            .flatten()
    })
}

fn collect_entry_assignees(
    fields: &serde_json::Map<String, Value>,
    assignee_field: &str,
    has_explicit_assignee_slot: bool,
) -> Vec<String> {
    let primary = field_assignees(fields, assignee_field);
    if !primary.is_empty() {
        return primary;
    }
    if has_explicit_assignee_slot {
        return Vec::new();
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
    entry_type: &str,
    fields: &serde_json::Map<String, Value>,
    slots: &ClaimableSlots,
) -> Vec<String> {
    claimable_exclusion_reasons_filtered(id, entry_type, fields, slots, None)
}

pub(crate) fn claimable_exclusion_reasons_filtered(
    id: &str,
    entry_type: &str,
    fields: &serde_json::Map<String, Value>,
    slots: &ClaimableSlots,
    skip_present_field: Option<&str>,
) -> Vec<String> {
    let mut reasons = Vec::new();
    let lower_id = id.to_ascii_lowercase();
    for prefix in &slots.exclusions.exclude_id_prefixes {
        if lower_id.starts_with(&prefix.to_ascii_lowercase()) {
            reasons.push(format!("excluded by claimable rule: id prefix '{prefix}'"));
            break;
        }
    }
    if !slots.exclusions.exclude_types.is_empty() {
        if slots
            .exclusions
            .exclude_types
            .iter()
            .any(|ty| ty.eq_ignore_ascii_case(entry_type))
        {
            reasons.push(format!("excluded by claimable rule: type '{entry_type}'"));
        } else if let Some(kind) = fields
            .get("kind")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if slots
                .exclusions
                .exclude_types
                .iter()
                .any(|ty| ty.eq_ignore_ascii_case(kind))
            {
                reasons.push(format!("excluded by claimable rule: kind '{kind}'"));
            }
        }
    }
    if !slots.exclusions.exclude_assignees.is_empty() {
        for assignee in collect_entry_assignees(
            fields,
            &slots.assignee_field,
            slots.has_explicit_assignee_slot,
        ) {
            if slots
                .exclusions
                .exclude_assignees
                .iter()
                .any(|pat| wildcard_matches_ci(pat, &assignee))
            {
                reasons.push(format!("excluded by claimable rule: assignee '{assignee}'"));
                break;
            }
        }
    }
    for field in &slots.exclusions.exclude_if_present {
        if skip_present_field.is_some_and(|skip| skip.eq_ignore_ascii_case(field)) {
            continue;
        }
        if lookup_field(fields, field).is_some_and(value_is_present_for_exclusion) {
            reasons.push(format!(
                "excluded by claimable rule: field '{field}' is present"
            ));
        }
    }
    for (field, disallowed) in &slots.exclusions.exclude_fields {
        if let Some(val) = lookup_field(fields, field) {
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

/// Applies the shared declarative dispatch exclusion filter to `queue retest-due`.
pub(crate) fn is_excluded_for_retest_due(
    item: &QueueItem,
    fields: &serde_json::Map<String, Value>,
    slots: &ClaimableSlots,
    undated_mode: bool,
) -> bool {
    if slots.exclusions.exclude_blocked && item.blocked {
        return true;
    }
    let skip_field = undated_mode.then_some(slots.parked_awaiting_field.as_str());
    !claimable_exclusion_reasons_filtered(&item.id, &item.entry_type, fields, slots, skip_field)
        .is_empty()
}

#[cfg(test)]
mod tests {
    use super::{value_is_present_for_exclusion, wildcard_matches_ci};
    use serde_json::json;

    #[test]
    fn wildcard_matches_exact_prefix_suffix_and_multi_star_case_insensitively() {
        assert!(wildcard_matches_ci("alice", "Alice"));
        assert!(!wildcard_matches_ci("alice", "alice-2"));
        assert!(wildcard_matches_ci("conductor:*", "conductor:auto"));
        assert!(wildcard_matches_ci("conductor:*", "CONDUCTOR:epic"));
        assert!(!wildcard_matches_ci(
            "conductor:*",
            "research-conductor:auto"
        ));
        assert!(wildcard_matches_ci(
            "*-conductor:*",
            "research-conductor:epic"
        ));
        assert!(wildcard_matches_ci("*-conductor:*", "ops-conductor:auto"));
        assert!(!wildcard_matches_ci("*-conductor:*", "conductor:auto"));
        assert!(wildcard_matches_ci("*:epic", "research-conductor:epic"));
        assert!(!wildcard_matches_ci("*:epic", "research-conductor:auto"));
        assert!(wildcard_matches_ci("worker-?", "worker-1"));
        assert!(!wildcard_matches_ci("worker-?", "worker-12"));
    }

    #[test]
    fn field_presence_semantics_handle_all_json_types() {
        assert!(value_is_present_for_exclusion(&json!(true)));
        assert!(value_is_present_for_exclusion(&json!("approve draft")));
        assert!(value_is_present_for_exclusion(&json!(1)));
        assert!(value_is_present_for_exclusion(&json!(["step-1"])));
        assert!(value_is_present_for_exclusion(&json!({"who": "alice"})));

        assert!(!value_is_present_for_exclusion(&json!(false)));
        assert!(!value_is_present_for_exclusion(&json!(null)));
        assert!(!value_is_present_for_exclusion(&json!("")));
        assert!(!value_is_present_for_exclusion(&json!("   ")));
        assert!(!value_is_present_for_exclusion(&json!([])));
        assert!(!value_is_present_for_exclusion(&json!({})));
    }
}
