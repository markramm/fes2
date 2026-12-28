//! Reads the question a parked item is waiting on: from its `ask` object, or from flat frontmatter
//! fields when it has none.

use super::rules::ClaimableAskSlots;
use crate::queue::durable::{active_durable_claim_holder_from_index, IndexedClaimQuery};
use crate::queue::slots::ClaimableSlots;
use fes2_index::IndexedDurableClaim;
use fes2_model::{QueueAskSpec, TypeSpec};
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) struct AskExtractInput<'a> {
    pub tspec: Option<&'a TypeSpec>,
    pub slots: Option<&'a ClaimableSlots>,
    pub disk_status: &'a str,
    pub fields: &'a serde_json::Map<String, Value>,
    pub parked_awaiting: Option<&'a str>,
    pub retest_after: Option<&'a str>,
    pub filter_for: Option<&'a str>,
    pub filter_kind: Option<&'a str>,
    pub indexed_claim: Option<&'a IndexedDurableClaim>,
}

fn scalar_str<'a>(fields: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    fields
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn scalar_or_first_str<'a>(
    fields: &'a serde_json::Map<String, Value>,
    key: &str,
) -> Option<&'a str> {
    match fields.get(key) {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        }
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .find(|s| !s.is_empty()),
        None | Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_)) => None,
    }
}

pub(crate) fn parse_ask_or_fallback(
    input: &AskExtractInput<'_>,
) -> Option<(QueueAskSpec, bool, Option<String>)> {
    let ask_field = input.slots.map_or("ask", |s| s.ask_field.as_str());
    if let Some(obj) = input.fields.get(ask_field).and_then(Value::as_object) {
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
        let mut extra = BTreeMap::new();
        for (key, val) in obj {
            if matches!(
                key.as_str(),
                "for" | "for_actor" | "kind" | "unblocks" | "cost" | "expires" | "dedupe"
            ) || val.is_null()
            {
                continue;
            }
            extra.insert(key.clone(), val.clone());
        }
        let spec = QueueAskSpec {
            for_actor: scalar_str(obj, "for")
                .or_else(|| scalar_str(obj, "for_actor"))
                .map(str::to_owned),
            kind: scalar_str(obj, "kind").map(str::to_owned),
            unblocks,
            cost: obj.get("cost").cloned().filter(|v| !v.is_null()),
            expires: scalar_str(obj, "expires").map(str::to_owned),
            dedupe: scalar_str(obj, "dedupe").map(str::to_owned),
            extra,
        };
        let has_any = spec.for_actor.is_some()
            || spec.kind.is_some()
            || !spec.unblocks.is_empty()
            || spec.cost.is_some()
            || spec.expires.is_some()
            || spec.dedupe.is_some()
            || !spec.extra.is_empty();
        if has_any {
            return Some((spec, false, input.retest_after.map(str::to_owned)));
        }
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
                extra: BTreeMap::new(),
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
    let flat_for = scalar_or_first_str(input.fields, for_field);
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

    let is_durable_agent_claim = explicit_ask_kind.is_none()
        && flat_park_until.is_none()
        && flat_for.is_some()
        && input.tspec.zip(input.slots).is_some_and(|(tspec, slots)| {
            for_field == slots.assignee_field
                && active_durable_claim_holder_from_index(&IndexedClaimQuery {
                    tspec,
                    slots,
                    disk_status: input.disk_status,
                    current_assignee: flat_for,
                    enforce_frontmatter_holder: false,
                    indexed_claim: input.indexed_claim,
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
                .any(|ex| super::rules::wildcard_matches_ci(ex, actor))
        })
    });
    let filter_matches_for = input
        .filter_for
        .zip(flat_for)
        .is_some_and(|(want, got)| got.eq_ignore_ascii_case(want));
    let filter_matches_kind = flat_for.is_some()
        && input
            .filter_kind
            .zip(flat_kind)
            .is_some_and(|(want, got)| got.eq_ignore_ascii_case(want));
    let has_any_flat_signal = explicit_ask_kind.is_some() || flat_park_until.is_some();
    let qualifies = (explicit_cfg && (flat_for.is_some() || has_any_flat_signal))
        || has_any_flat_signal
        || filter_matches_for
        || filter_matches_kind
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
            extra: BTreeMap::new(),
        },
        true,
        effective_retest.map(str::to_owned),
    ))
}
