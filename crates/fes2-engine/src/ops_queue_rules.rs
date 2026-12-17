use crate::library::KbHandle;
use crate::ops_queue_durable::{active_durable_claim_holder, DurableHolderQuery};
use crate::ops_queue_helpers::ClaimableSlots;
use chrono::{DateTime, NaiveDate, Utc};
use fes2_index::QueueEntryRow;
use fes2_model::{LeaseRecord, QueueAskSpec, QueueItem, TypeSpec};
use serde_json::Value;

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
        for assignee in field_assignees(fields, &slots.assignee_field) {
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

pub(crate) struct AskExtractInput<'a> {
    pub handle: &'a KbHandle,
    pub tspec: Option<&'a TypeSpec>,
    pub slots: Option<&'a ClaimableSlots>,
    pub clean_id: &'a str,
    pub disk_status: &'a str,
    pub fields: &'a serde_json::Map<String, Value>,
    pub parked_awaiting: Option<&'a str>,
    pub retest_after: Option<&'a str>,
    pub filter_for: Option<&'a str>,
}

fn scalar_str<'a>(fields: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    fields
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(crate) fn parse_ask_or_fallback(
    input: &AskExtractInput<'_>,
) -> Option<(QueueAskSpec, bool, Option<String>)> {
    if let Some(obj) = input.fields.get("ask").and_then(Value::as_object) {
        let unblocks = match obj.get("unblocks") {
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            Some(Value::String(s)) if !s.trim().is_empty() => vec![s.trim().to_owned()],
            None
            | Some(
                Value::Null
                | Value::Bool(_)
                | Value::Number(_)
                | Value::String(_)
                | Value::Object(_),
            ) => Vec::new(),
        };
        let spec = QueueAskSpec {
            for_actor: scalar_str(obj, "for").map(str::to_owned),
            kind: scalar_str(obj, "kind").map(str::to_owned),
            unblocks,
            cost: obj.get("cost").cloned().filter(|v| !v.is_null()),
            expires: scalar_str(obj, "expires").map(str::to_owned),
            dedupe: scalar_str(obj, "dedupe").map(str::to_owned),
        };
        return Some((spec, false, input.retest_after.map(str::to_owned)));
    }
    if let Some(awaiting) = input.parked_awaiting {
        return Some((
            QueueAskSpec {
                for_actor: Some(awaiting.to_owned()),
                kind: Some("parked_awaiting".to_owned()),
                unblocks: Vec::new(),
                cost: None,
                expires: None,
                dedupe: None,
            },
            true,
            input.retest_after.map(str::to_owned),
        ));
    }
    parse_flat_ask_fallback(input)
}

fn parse_flat_ask_fallback(
    input: &AskExtractInput<'_>,
) -> Option<(QueueAskSpec, bool, Option<String>)> {
    let ask_slots = input.slots.map(|s| &s.ask_slots);
    let explicit_cfg = ask_slots.is_some_and(ClaimableAskSlots::has_explicit_config);
    let for_field = ask_slots
        .and_then(|a| a.ask_for_field.as_deref())
        .unwrap_or_else(|| {
            input
                .slots
                .map_or("assignee", |s| s.assignee_field.as_str())
        });
    let flat_for = scalar_str(input.fields, for_field);
    let configured_kind = ask_slots.and_then(|a| a.ask_kind_field.as_deref());
    let explicit_ask_kind = match configured_kind {
        Some(k) => scalar_str(input.fields, k),
        None => scalar_str(input.fields, "ask_kind"),
    };
    let flat_kind = explicit_ask_kind.or_else(|| {
        if configured_kind.is_none() {
            scalar_str(input.fields, "kind")
        } else {
            None
        }
    });
    let park_until_field = ask_slots
        .and_then(|a| a.park_until_field.as_deref())
        .unwrap_or("park_until");
    let flat_park_until = scalar_str(input.fields, park_until_field);
    let effective_retest = input.retest_after.or(flat_park_until);

    let has_explicit_for_slot = ask_slots.and_then(|a| a.ask_for_field.as_deref()).is_some();
    let is_durable_agent_claim = !has_explicit_for_slot
        && explicit_ask_kind.is_none()
        && flat_park_until.is_none()
        && flat_for.is_some()
        && input.tspec.zip(input.slots).is_some_and(|(tspec, slots)| {
            active_durable_claim_holder(&DurableHolderQuery {
                handle: input.handle,
                tspec,
                slots,
                clean_id: input.clean_id,
                disk_status: input.disk_status,
                current_assignee: flat_for,
            })
            .is_some()
        });
    if is_durable_agent_claim {
        return None;
    }

    let is_human_excluded_assignee = flat_for.is_some_and(|actor| {
        input.slots.is_some_and(|sl| {
            sl.exclusions
                .exclude_assignees
                .iter()
                .any(|ex| ex.eq_ignore_ascii_case(actor))
        })
    });
    let filter_matches_for = input
        .filter_for
        .zip(flat_for)
        .is_some_and(|(want, got)| got.eq_ignore_ascii_case(want));
    let has_any_flat_signal = explicit_ask_kind.is_some() || flat_park_until.is_some();
    let qualifies = (explicit_cfg && (flat_for.is_some() || has_any_flat_signal))
        || has_any_flat_signal
        || filter_matches_for
        || is_human_excluded_assignee;
    if !qualifies {
        return None;
    }

    Some((
        QueueAskSpec {
            for_actor: flat_for.map(str::to_owned),
            kind: flat_kind.map(str::to_owned),
            unblocks: Vec::new(),
            cost: None,
            expires: effective_retest.map(str::to_owned),
            dedupe: None,
        },
        true,
        effective_retest.map(str::to_owned),
    ))
}
