use crate::project_connective::project_connective;
pub use crate::project_connective::EdgeRow;
use crate::project_helpers::{
    eval_verification_state, field_as_f64, field_as_str, field_as_string_list,
    is_promoting_verification_with_kbs, normalize_address, parse_temporal_bounds,
    resolve_slot_or_literal, scale_to_micros, yaml_map_bool, yaml_map_str,
};
use fes2_model::{
    split_entry_ref, EpistemicPolicySpec, MetaKind, MetaRecord, SupersededLayerIndex, TypeSpec,
};
use fes2_patch::{collapse_ascii_whitespace, ParsedEntry};
use serde_yaml::{Mapping, Value as YamlValue};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemporalRow {
    pub kb: String,
    pub id: String,
    pub slot: String,
    pub start_s: i64,
    pub end_excl_s: i64,
    pub end_open: bool,
    pub precision: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LocationRow {
    pub kb: String,
    pub id: String,
    pub slot: String,
    pub precision: String,
    pub country: Option<String>,
    pub region: Option<String>,
    pub subregion: Option<String>,
    pub code: Option<String>,
    pub normalized_address: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub min_lat: Option<f64>,
    pub max_lat: Option<f64>,
    pub min_lon: Option<f64>,
    pub max_lon: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QuantityRow {
    pub kb: String,
    pub id: String,
    pub slot: String,
    pub value: f64,
    pub value_micros: i64,
    pub unit: String,
    pub kind: String,
    pub summable: bool,
    pub as_of: Option<String>,
    pub period: Option<String>,
    pub denominator: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentifierRow {
    pub kb: String,
    pub id: String,
    pub scheme: String,
    pub value: String,
    pub normalized: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasRow {
    pub kb: String,
    pub id: String,
    pub alias: String,
    pub normalized: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubSpokeRow {
    pub kb: String,
    pub id: String,
    pub spoke_kb: String,
    pub spoke_id: String,
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationRow {
    pub kb: String,
    pub id: String,
    pub record_id: String,
    pub target: String,
    pub verdict: Option<String>,
    pub source_tier: Option<String>,
    pub source_ref: Option<String>,
    pub source_hash: Option<String>,
    pub layer_hash: Option<String>,
    pub as_of: Option<String>,
    pub state: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProtocolProjections {
    pub temporal: Vec<TemporalRow>,
    pub locations: Vec<LocationRow>,
    pub quantities: Vec<QuantityRow>,
    pub identifiers: Vec<IdentifierRow>,
    pub aliases: Vec<AliasRow>,
    pub hub_spokes: Vec<HubSpokeRow>,
    pub verifications: Vec<VerificationRow>,
    pub edges: Vec<EdgeRow>,
}

/// Policy and optional library KB name list used when evaluating verification records.
#[derive(Debug, Clone, Copy)]
pub struct VerificationEvalContext<'a> {
    pub policy: &'a EpistemicPolicySpec,
    pub known_kbs: Option<&'a [String]>,
    pub superseded_layers: Option<&'a SupersededLayerIndex>,
}

/// Projects protocol bindings and verification records for one entry into canonical row structs (ADR-0007).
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

/// Projects protocol bindings and verification records honoring `kb.yaml` `epistemic` policy (ADR-0007, ADR-0008).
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
        if let Some(binding) = tspec
            .protocols
            .get("temporal")
            .and_then(YamlValue::as_mapping)
        {
            project_temporal(kb, id, binding, parsed, &mut out.temporal);
        }
        if let Some(binding) = tspec
            .protocols
            .get("locatable")
            .and_then(YamlValue::as_mapping)
        {
            project_locatable(kb, id, binding, parsed, &mut out.locations);
        }
        for key in ["quantifiable", "financial"] {
            if let Some(binding) = tspec.protocols.get(key) {
                project_quantities(kb, id, binding, parsed, &mut out.quantities);
            }
        }
        if let Some(binding) = tspec
            .protocols
            .get("identifiable")
            .and_then(YamlValue::as_mapping)
        {
            project_identifiable(kb, id, binding, parsed, &mut out.identifiers);
        }
        if let Some(binding) = tspec.protocols.get("synthesizing") {
            project_synthesizing(kb, id, binding, parsed, &mut out.hub_spokes);
        }
        if let Some(binding) = tspec.protocols.get("connective") {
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
    map: &Mapping,
    parsed: &ParsedEntry,
    out: &mut Vec<TemporalRow>,
) {
    if let Some(point_field) = yaml_map_str(map, "point") {
        if let Some(raw) = field_as_str(&parsed.fields, point_field) {
            if let Some((start_s, end_excl_s, precision)) = parse_temporal_bounds(&raw) {
                out.push(TemporalRow {
                    kb: kb.to_owned(),
                    id: id.to_owned(),
                    slot: point_field.to_owned(),
                    start_s,
                    end_excl_s,
                    end_open: false,
                    precision: precision.to_owned(),
                });
            }
        }
    }
    if let Some(start_field) = yaml_map_str(map, "start") {
        if let Some(start_raw) = field_as_str(&parsed.fields, start_field) {
            if let Some((start_s, _, start_prec)) = parse_temporal_bounds(&start_raw) {
                let end_field = yaml_map_str(map, "end");
                let end_parsed = end_field
                    .and_then(|ef| field_as_str(&parsed.fields, ef))
                    .and_then(|er| parse_temporal_bounds(&er));
                let (end_excl_s, end_open) = match end_parsed {
                    Some((_, e, _)) => (e.max(start_s.saturating_add(1)), false),
                    None => (i64::MAX, true),
                };
                out.push(TemporalRow {
                    kb: kb.to_owned(),
                    id: id.to_owned(),
                    slot: start_field.to_owned(),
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
    map: &Mapping,
    parsed: &ParsedEntry,
    out: &mut Vec<LocationRow>,
) {
    let fields = &parsed.fields;
    let slot_val = |k: &str| yaml_map_str(map, k).and_then(|f| field_as_str(fields, f));
    let country = slot_val("country");
    let region = slot_val("region").or_else(|| slot_val("state"));
    let subregion = slot_val("subregion");
    let code = slot_val("code").or_else(|| slot_val("fips"));
    let raw_addr = slot_val("address").or_else(|| slot_val("place"));
    let normalized_address = raw_addr
        .as_deref()
        .map(normalize_address)
        .filter(|s| !s.is_empty());

    let raw_lat = yaml_map_str(map, "lat").and_then(|f| field_as_f64(fields, f));
    let raw_lon = yaml_map_str(map, "lon").and_then(|f| field_as_f64(fields, f));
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

    let slot = yaml_map_str(map, "slot").unwrap_or("primary").to_owned();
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
    binding: &YamlValue,
    parsed: &ParsedEntry,
    out: &mut Vec<QuantityRow>,
) {
    let Some(map) = binding.as_mapping() else {
        return;
    };
    for key in ["entries", "figures", "slots"] {
        if let Some(seq) = map
            .get(YamlValue::String(key.to_owned()))
            .and_then(YamlValue::as_sequence)
        {
            for item in seq {
                if let Some(sub) = item.as_mapping() {
                    push_quantity_map(kb, id, sub, parsed, out);
                }
            }
        }
    }
    push_quantity_map(kb, id, map, parsed, out);
}

fn push_quantity_map(
    kb: &str,
    id: &str,
    map: &Mapping,
    parsed: &ParsedEntry,
    out: &mut Vec<QuantityRow>,
) {
    let Some(val_field) = yaml_map_str(map, "value").or_else(|| yaml_map_str(map, "amount")) else {
        return;
    };
    let Some(val) = field_as_f64(&parsed.fields, val_field).filter(|v| v.is_finite()) else {
        return;
    };
    let unit_slot = if yaml_map_str(map, "unit").is_some() {
        "unit"
    } else {
        "currency"
    };
    let unit = resolve_slot_or_literal(map, &parsed.fields, unit_slot, "UNIT").to_ascii_uppercase();
    let kind = if yaml_map_str(map, "kind").is_some() {
        resolve_slot_or_literal(map, &parsed.fields, "kind", val_field)
    } else if let Some(lit) = yaml_map_str(map, "kind_literal") {
        lit.trim().to_owned()
    } else {
        val_field.to_owned()
    };
    let default_summable = !matches!(
        kind.to_ascii_lowercase().as_str(),
        "per_diem" | "rate" | "ratio" | "percent" | "pct"
    );
    let summable = yaml_map_bool(map, "summable").unwrap_or(default_summable);
    let as_of = yaml_map_str(map, "as_of").and_then(|f| field_as_str(&parsed.fields, f));
    let period = yaml_map_str(map, "period")
        .or_else(|| yaml_map_str(map, "fiscal_year"))
        .and_then(|f| field_as_str(&parsed.fields, f));
    let denominator = if yaml_map_str(map, "denominator").is_some() {
        let d = resolve_slot_or_literal(map, &parsed.fields, "denominator", "");
        (!d.is_empty()).then_some(d)
    } else {
        None
    };
    let slot = yaml_map_str(map, "slot").unwrap_or(val_field).to_owned();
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
    map: &Mapping,
    parsed: &ParsedEntry,
    out: &mut Vec<IdentifierRow>,
) {
    let mut pairs: BTreeMap<String, String> = BTreeMap::new();
    if let Some(schemes) = map
        .get(YamlValue::String("schemes".to_owned()))
        .and_then(YamlValue::as_mapping)
    {
        for (k, v) in schemes {
            if let (Some(sk), Some(fv)) = (k.as_str(), v.as_str()) {
                pairs.insert(sk.to_owned(), fv.to_owned());
            }
        }
    } else if let (Some(scheme), Some(field)) =
        (yaml_map_str(map, "scheme"), yaml_map_str(map, "field"))
    {
        pairs.insert(scheme.to_owned(), field.to_owned());
    } else {
        for (k, v) in map {
            if let (Some(sk), Some(fv)) = (k.as_str(), v.as_str()) {
                pairs.insert(sk.to_owned(), fv.to_owned());
            }
        }
    }
    for (scheme, field) in pairs {
        for val in field_as_string_list(&parsed.fields, &field) {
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
    binding: &YamlValue,
    parsed: &ParsedEntry,
    out: &mut Vec<HubSpokeRow>,
) {
    let mut role_fields: Vec<(&str, String)> = Vec::new();
    if let Some(map) = binding.as_mapping() {
        for role in ["spokes", "sources", "inputs"] {
            if let Some(field) = yaml_map_str(map, role) {
                role_fields.push((role, field.to_owned()));
            }
        }
    }
    if role_fields.is_empty() {
        role_fields.push(("depends_on", "depends_on".to_owned()));
        role_fields.push(("supports", "supports".to_owned()));
    }
    let mut seen = BTreeSet::new();
    for (role, field) in role_fields {
        for raw_ref in field_as_string_list(&parsed.fields, &field) {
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
        .filter(|r| {
            r.resolved || is_promoting_verification_with_kbs(r, eval_ctx.policy, eval_ctx.known_kbs)
        })
        .filter_map(|r| r.supersedes.as_deref())
        .collect();
    for rec in records {
        if rec.kind != MetaKind::Verification {
            continue;
        }
        let data_str = |k: &str| {
            rec.data
                .get(k)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let state =
            eval_verification_state(parsed, rec, &superseded_ids, eval_ctx.superseded_layers);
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
