//! Projects an entry's frontmatter into the rows each protocol stores in the index.

pub(crate) mod connective;
pub(crate) mod fields;
pub(crate) mod normalize;
mod rows;
pub(crate) mod verification;

pub use rows::{
    AliasRow, EdgeRow, HubSpokeRow, IdentifierRow, LocationRow, ProtocolProjections, QuantityRow,
    TemporalRow, VerificationEvalContext, VerificationRow,
};

use crate::project::connective::project_connective;
use crate::project::fields::{
    each_item_slot, field_as_f64, field_as_str, field_as_string_list, item_matches_when,
    json_val_to_str, resolve_slot_or_literal_opt, scale_to_micros,
};
use crate::project::normalize::{normalize_address, parse_temporal_bounds};
use crate::project::verification::{eval_verification_state, retires_superseded_record};
use fes2_model::{
    records_retired_by_inline, split_entry_ref, EpistemicPolicySpec, IdentifiableBinding,
    LocatableBinding, MetaKind, MetaRecord, QuantifiableBinding, QuantitySlotBinding,
    SynthesizingBinding, TemporalBinding, TypeSpec,
};
use fes2_patch::{collapse_ascii_whitespace, ParsedEntry};
use serde_json::Value as JsonValue;
use std::collections::BTreeSet;

/// Projects one entry's protocol bindings and verification records into index rows, under the
/// default epistemic policy. See ADR-0007.
pub fn project_entry_protocols(
    kb: &str,
    id: &str,
    type_spec: Option<&TypeSpec>,
    parsed: &ParsedEntry,
    meta_records: &[MetaRecord],
) -> ProtocolProjections {
    let default_policy = EpistemicPolicySpec::default();
    project_entry_protocols_with_context(
        kb,
        id,
        type_spec,
        parsed,
        meta_records,
        VerificationEvalContext {
            policy: &default_policy,
            known_kbs: None,
            superseded_layers: None,
        },
    )
}

/// Projects one entry's protocol bindings and verification records into index rows, under the
/// `epistemic` policy from `kb.yaml`. See ADR-0007 and ADR-0008.
pub fn project_entry_protocols_with_policy(
    kb: &str,
    id: &str,
    type_spec: Option<&TypeSpec>,
    parsed: &ParsedEntry,
    meta_records: &[MetaRecord],
    policy: &EpistemicPolicySpec,
) -> ProtocolProjections {
    project_entry_protocols_with_context(
        kb,
        id,
        type_spec,
        parsed,
        meta_records,
        VerificationEvalContext {
            policy,
            known_kbs: None,
            superseded_layers: None,
        },
    )
}

/// Projects protocol bindings and verification records honoring both `kb.yaml` policy and library KB names.
pub fn project_entry_protocols_with_context(
    kb: &str,
    id: &str,
    type_spec: Option<&TypeSpec>,
    parsed: &ParsedEntry,
    meta_records: &[MetaRecord],
    eval_ctx: VerificationEvalContext<'_>,
) -> ProtocolProjections {
    let mut out = ProtocolProjections::default();
    if let Some(tspec) = type_spec {
        if let Some(binding) = &tspec.protocols.temporal {
            project_temporal(kb, id, binding, parsed, &mut out.temporal);
        }
        if let Some(binding) = &tspec.protocols.locatable {
            project_locatable(kb, id, binding, parsed, &mut out.locations);
        }
        for binding in [&tspec.protocols.quantifiable, &tspec.protocols.financial]
            .into_iter()
            .flatten()
        {
            project_quantities(kb, id, binding, parsed, &mut out.quantities);
        }
        if let Some(binding) = &tspec.protocols.identifiable {
            project_identifiable(kb, id, binding, parsed, &mut out.identifiers);
        }
        if let Some(binding) = &tspec.protocols.synthesizing {
            project_synthesizing(kb, id, binding, parsed, &mut out.hub_spokes);
        }
        if let Some(binding) = tspec.protocols.connective.as_ref().filter(|b| b.is_mapping) {
            project_connective(kb, id, binding, parsed, &mut out.edges);
        }
    }
    project_aliases(kb, id, parsed, &mut out.aliases);
    project_verifications(
        kb,
        id,
        parsed,
        meta_records,
        eval_ctx,
        &mut out.verifications,
    );
    out
}

fn project_temporal(
    kb: &str,
    id: &str,
    binding: &TemporalBinding,
    parsed: &ParsedEntry,
    out: &mut Vec<TemporalRow>,
) {
    let default_binding;
    let effective = if binding.is_mapping {
        binding
    } else {
        default_binding = TemporalBinding {
            point: Some("date".to_owned()),
            start: Some("start_date".to_owned()),
            end: Some("end_date".to_owned()),
            ..TemporalBinding::default()
        };
        &default_binding
    };
    if let Some(list_field) = effective.each.as_deref() {
        let Some(items) = parsed.fields.get(list_field).and_then(JsonValue::as_array) else {
            return;
        };
        for (idx, item) in items.iter().enumerate() {
            let Some(obj) = item.as_object() else {
                continue;
            };
            if !item_matches_when(obj, &effective.when) {
                continue;
            }
            let slot_name = each_item_slot(list_field, obj, idx);
            push_temporal_from_lookup(kb, id, effective, Some(&slot_name), |k| obj.get(k), out);
        }
        return;
    }
    push_temporal_from_lookup(kb, id, effective, None, |k| parsed.fields.get(k), out);
}

fn push_temporal_from_lookup<'a, F>(
    kb: &str,
    id: &str,
    binding: &TemporalBinding,
    override_slot: Option<&str>,
    get: F,
    out: &mut Vec<TemporalRow>,
) where
    F: Fn(&str) -> Option<&'a JsonValue>,
{
    if let Some(point_field) = binding.point.as_deref() {
        if let Some(raw) = get(point_field).and_then(json_val_to_str) {
            if let Some((start_s, end_excl_s, precision)) = parse_temporal_bounds(&raw) {
                out.push(TemporalRow {
                    kb: kb.to_owned(),
                    id: id.to_owned(),
                    slot: override_slot.unwrap_or(point_field).to_owned(),
                    start_s,
                    end_excl_s,
                    end_open: false,
                    precision: precision.to_owned(),
                });
            }
        }
    }
    if let Some(start_field) = binding.start.as_deref() {
        if let Some(start_raw) = get(start_field).and_then(json_val_to_str) {
            if let Some((start_s, _, start_prec)) = parse_temporal_bounds(&start_raw) {
                let end_parsed = binding
                    .end
                    .as_deref()
                    .and_then(|ef| get(ef).and_then(json_val_to_str))
                    .and_then(|er| parse_temporal_bounds(&er));
                let (end_excl_s, end_open) = match end_parsed {
                    Some((_, e, _)) => (e.max(start_s.saturating_add(1)), false),
                    None => (i64::MAX, true),
                };
                out.push(TemporalRow {
                    kb: kb.to_owned(),
                    id: id.to_owned(),
                    slot: override_slot.unwrap_or(start_field).to_owned(),
                    start_s,
                    end_excl_s,
                    end_open,
                    precision: start_prec.to_owned(),
                });
            }
        }
    }
}

fn project_locatable(
    kb: &str,
    id: &str,
    binding: &LocatableBinding,
    parsed: &ParsedEntry,
    out: &mut Vec<LocationRow>,
) {
    let default_binding;
    let binding = if binding.is_mapping {
        binding
    } else {
        default_binding = LocatableBinding {
            lat: Some("lat".to_owned()),
            lon: Some("lon".to_owned()),
            place: Some("location".to_owned()),
            address: Some("address".to_owned()),
            ..LocatableBinding::default()
        };
        &default_binding
    };
    let fields = &parsed.fields;
    let slot_val = |f: Option<&str>| f.and_then(|name| field_as_str(fields, name));
    let country = slot_val(binding.country.as_deref());
    let region = slot_val(binding.region.as_deref()).or_else(|| slot_val(binding.state.as_deref()));
    let subregion = slot_val(binding.subregion.as_deref());
    let code = slot_val(binding.code.as_deref()).or_else(|| slot_val(binding.fips.as_deref()));
    let raw_addr =
        slot_val(binding.address.as_deref()).or_else(|| slot_val(binding.place.as_deref()));
    let normalized_address = raw_addr
        .as_deref()
        .map(normalize_address)
        .filter(|s| !s.is_empty());

    let raw_lat = binding.lat.as_deref().and_then(|f| field_as_f64(fields, f));
    let raw_lon = binding.lon.as_deref().and_then(|f| field_as_f64(fields, f));
    let (lat, lon) = match (raw_lat, raw_lon) {
        (Some(la), Some(lo))
            if la.is_finite()
                && lo.is_finite()
                && (-90.0..=90.0).contains(&la)
                && (-180.0..=180.0).contains(&lo) =>
        {
            (Some(la), Some(lo))
        }
        (Some(_), Some(_)) | (Some(_), None) | (None, Some(_)) | (None, None) => (None, None),
    };

    if country.is_none()
        && region.is_none()
        && subregion.is_none()
        && code.is_none()
        && normalized_address.is_none()
        && lat.is_none()
    {
        return;
    }

    let precision = if lat.is_some() {
        "point"
    } else if normalized_address.is_some() {
        "address"
    } else {
        "jurisdiction"
    };

    let slot = binding.slot.as_deref().unwrap_or("primary").to_owned();
    out.push(LocationRow {
        kb: kb.to_owned(),
        id: id.to_owned(),
        slot,
        precision: precision.to_owned(),
        country,
        region,
        subregion,
        code,
        normalized_address,
        lat,
        lon,
        min_lat: lat,
        max_lat: lat,
        min_lon: lon,
        max_lon: lon,
    });
}

fn project_quantities(
    kb: &str,
    id: &str,
    binding: &QuantifiableBinding,
    parsed: &ParsedEntry,
    out: &mut Vec<QuantityRow>,
) {
    if !binding.is_mapping {
        let unit_field = if parsed.fields.contains_key("unit") {
            Some("unit".to_owned())
        } else if parsed.fields.contains_key("currency") {
            Some("currency".to_owned())
        } else {
            None
        };
        for field in ["value", "amount"] {
            if parsed.fields.contains_key(field) {
                let default_slot = QuantitySlotBinding {
                    value: Some(field.to_owned()),
                    unit: unit_field.clone(),
                    ..QuantitySlotBinding::default()
                };
                project_quantity_slot(kb, id, &default_slot, parsed, out);
            }
        }
        return;
    }
    for entry_slot in &binding.entries {
        project_quantity_slot(kb, id, entry_slot, parsed, out);
    }
    if let Some(inline) = &binding.inline {
        project_quantity_slot(kb, id, inline, parsed, out);
    }
}

fn project_quantity_slot(
    kb: &str,
    id: &str,
    slot_spec: &QuantitySlotBinding,
    parsed: &ParsedEntry,
    out: &mut Vec<QuantityRow>,
) {
    if let Some(list_field) = slot_spec.each.as_deref() {
        let Some(items) = parsed.fields.get(list_field).and_then(JsonValue::as_array) else {
            return;
        };
        for (idx, item) in items.iter().enumerate() {
            let Some(obj) = item.as_object() else {
                continue;
            };
            if !item_matches_when(obj, &slot_spec.when) {
                continue;
            }
            let slot_name = each_item_slot(list_field, obj, idx);
            push_quantity_from_lookup(kb, id, slot_spec, Some(&slot_name), |k| obj.get(k), out);
        }
        return;
    }
    push_quantity_from_lookup(kb, id, slot_spec, None, |k| parsed.fields.get(k), out);
}

fn push_quantity_from_lookup<'a, F>(
    kb: &str,
    id: &str,
    spec: &QuantitySlotBinding,
    override_slot: Option<&str>,
    get: F,
    out: &mut Vec<QuantityRow>,
) where
    F: Fn(&str) -> Option<&'a JsonValue>,
{
    let Some(val_field) = spec.value.as_deref().or(spec.amount.as_deref()) else {
        return;
    };
    let Some(val) = get(val_field)
        .and_then(|v| match v {
            JsonValue::Number(n) => n.as_f64(),
            JsonValue::String(s) => s.trim().parse::<f64>().ok(),
            JsonValue::Null | JsonValue::Bool(_) | JsonValue::Array(_) | JsonValue::Object(_) => {
                None
            }
        })
        .filter(|v| v.is_finite())
    else {
        return;
    };
    let unit_spec = spec.unit.as_deref().or(spec.currency.as_deref());
    let unit = resolve_slot_or_literal_opt(unit_spec, &get, "UNIT").to_ascii_uppercase();
    let kind = if spec.kind.is_some() {
        resolve_slot_or_literal_opt(spec.kind.as_deref(), &get, val_field)
    } else if let Some(lit) = spec.kind_literal.as_deref() {
        lit.trim().to_owned()
    } else {
        val_field.to_owned()
    };
    let default_summable = !matches!(
        kind.to_ascii_lowercase().as_str(),
        "per_diem" | "rate" | "ratio" | "percent" | "pct"
    );
    let summable = spec.summable.unwrap_or(default_summable);
    let as_of = spec
        .as_of
        .as_deref()
        .and_then(&get)
        .and_then(json_val_to_str);
    let period = spec
        .period
        .as_deref()
        .or(spec.fiscal_year.as_deref())
        .and_then(&get)
        .and_then(json_val_to_str);
    let denominator = spec.denominator.as_deref().and_then(|d_spec| {
        let d = resolve_slot_or_literal_opt(Some(d_spec), &get, "");
        (!d.is_empty()).then_some(d)
    });
    let slot = override_slot
        .or(spec.slot.as_deref())
        .unwrap_or(val_field)
        .to_owned();
    out.push(QuantityRow {
        kb: kb.to_owned(),
        id: id.to_owned(),
        slot,
        value: val,
        value_micros: scale_to_micros(val),
        unit,
        kind,
        summable,
        as_of,
        period,
        denominator,
    });
}

fn project_identifiable(
    kb: &str,
    id: &str,
    binding: &IdentifiableBinding,
    parsed: &ParsedEntry,
    out: &mut Vec<IdentifierRow>,
) {
    let default_schemes: [(&str, &str); 2] = [
        ("canonical_id", "canonical_id"),
        ("external_id", "external_id"),
    ];
    let pairs: Vec<(&str, &str)> = if binding.is_mapping {
        binding
            .schemes
            .iter()
            .map(|(s, f)| (s.as_str(), f.as_str()))
            .collect()
    } else {
        default_schemes.to_vec()
    };
    for (scheme, field) in pairs {
        for val in field_as_string_list(&parsed.fields, field) {
            let norm = collapse_ascii_whitespace(&val).to_ascii_uppercase();
            if !norm.is_empty() {
                out.push(IdentifierRow {
                    kb: kb.to_owned(),
                    id: id.to_owned(),
                    scheme: scheme.to_ascii_lowercase(),
                    value: val,
                    normalized: norm,
                });
            }
        }
    }
}

fn project_aliases(kb: &str, id: &str, parsed: &ParsedEntry, out: &mut Vec<AliasRow>) {
    let mut seen = BTreeSet::new();
    for alias in field_as_string_list(&parsed.fields, "aliases") {
        let norm = collapse_ascii_whitespace(&alias).to_ascii_lowercase();
        if !norm.is_empty() && seen.insert(norm.clone()) {
            out.push(AliasRow {
                kb: kb.to_owned(),
                id: id.to_owned(),
                alias,
                normalized: norm,
            });
        }
    }
}

fn project_synthesizing(
    kb: &str,
    id: &str,
    binding: &SynthesizingBinding,
    parsed: &ParsedEntry,
    out: &mut Vec<HubSpokeRow>,
) {
    let mut role_fields: Vec<(&str, &str)> = Vec::new();
    if let Some(f) = binding.spokes.as_deref() {
        role_fields.push(("spokes", f));
    }
    if let Some(f) = binding.sources.as_deref() {
        role_fields.push(("sources", f));
    }
    if let Some(f) = binding.inputs.as_deref() {
        role_fields.push(("inputs", f));
    }
    if role_fields.is_empty() {
        role_fields.push(("depends_on", "depends_on"));
        role_fields.push(("supports", "supports"));
    }
    let mut seen = BTreeSet::new();
    for (role, field) in role_fields {
        for raw_ref in field_as_string_list(&parsed.fields, field) {
            let (kb_opt, target_id) = split_entry_ref(&raw_ref);
            let spoke_kb = kb_opt.unwrap_or(kb).to_owned();
            let key = (spoke_kb.clone(), target_id.to_owned(), role.to_owned());
            if seen.insert(key) {
                out.push(HubSpokeRow {
                    kb: kb.to_owned(),
                    id: id.to_owned(),
                    spoke_kb,
                    spoke_id: target_id.to_owned(),
                    role: role.to_owned(),
                });
            }
        }
    }
}

fn project_verifications(
    kb: &str,
    id: &str,
    parsed: &ParsedEntry,
    records: &[MetaRecord],
    eval_ctx: VerificationEvalContext<'_>,
    out: &mut Vec<VerificationRow>,
) {
    let superseded_ids: BTreeSet<&str> = records
        .iter()
        .filter(|r| retires_superseded_record(r, eval_ctx.policy, eval_ctx.known_kbs))
        .filter_map(|r| r.supersedes.as_deref())
        .collect();
    let inlined = records_retired_by_inline(records);
    for (idx, rec) in records.iter().enumerate() {
        if rec.kind != MetaKind::Verification {
            continue;
        }
        let data_str = |k: &str| {
            rec.data
                .get(k)
                .and_then(JsonValue::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let is_retired = superseded_ids.contains(rec.id.as_str()) || inlined.contains_key(&idx);
        let state = eval_verification_state(parsed, rec, is_retired, eval_ctx.superseded_layers);
        out.push(VerificationRow {
            kb: kb.to_owned(),
            id: id.to_owned(),
            record_id: rec.id.clone(),
            target: rec.target.clone(),
            verdict: rec.verdict.clone(),
            source_tier: data_str("source_tier"),
            source_ref: rec.source_ref.clone(),
            source_hash: data_str("source_hash"),
            layer_hash: data_str("layer_hash"),
            as_of: data_str("as_of"),
            state: state.to_owned(),
        });
    }
}
