//! YAML deserialization and normalization of `TypeSpec.protocols` (mapping form and ADR-0056
//! `protocols: [...]` + `slots:` form) into strongly-typed [`ProtocolBindings`].

use crate::protocol_bindings::{
    ConnectiveBinding, ConnectiveEndpoint, IdentifiableBinding, LocatableBinding, ProtocolBindings,
    QuantifiableBinding, QuantitySlotBinding, SynthesizingBinding, TemporalBinding,
    VerifiableBinding,
};
use crate::protocol_bindings_claimable::{parse_claimable, ALLOWED_CLAIMABLE_KEYS};
use serde_yaml::{Mapping, Value as YamlValue};
use std::collections::BTreeMap;

/// Parses `protocols:` (either a mapping or an ADR-0056 sequence of names) combined with optional
/// sibling `slots:` mapping into strongly-typed [`ProtocolBindings`].
pub(crate) fn parse_protocol_bindings(
    protocols_val: Option<YamlValue>,
    slots_val: Option<YamlValue>,
) -> Result<ProtocolBindings, String> {
    let slots_map = match slots_val.as_ref() {
        None | Some(YamlValue::Null) => None,
        Some(YamlValue::Mapping(m)) => Some(m),
        Some(
            YamlValue::Bool(_)
            | YamlValue::Number(_)
            | YamlValue::String(_)
            | YamlValue::Sequence(_)
            | YamlValue::Tagged(_),
        ) => {
            return Err("slots must be a mapping (`slots: { ... }`)".to_owned());
        }
    };
    let mut entries: Vec<(String, YamlValue)> = Vec::new();
    match protocols_val {
        None | Some(YamlValue::Null) => {}
        Some(YamlValue::Mapping(map)) => {
            for (k, v) in map {
                let name = k
                    .as_str()
                    .ok_or_else(|| "protocols keys must be strings".to_owned())?;
                let merged = merge_slots_for_protocol(name, v, slots_map);
                entries.push((name.to_owned(), merged));
            }
        }
        Some(YamlValue::Sequence(seq)) => {
            let mut proto_names: Vec<String> = Vec::with_capacity(seq.len());
            for item in seq {
                let name = item
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        "protocols list entries must be non-empty protocol name strings".to_owned()
                    })?;
                proto_names.push(name.to_owned());
            }
            entries = resolve_slots_for_list_protocols(&proto_names, slots_map)?;
        }
        Some(
            YamlValue::Bool(_) | YamlValue::Number(_) | YamlValue::String(_) | YamlValue::Tagged(_),
        ) => {
            return Err(
                "protocols must be a mapping (`protocols: { ... }`) or a list of protocol names (`protocols: [...]`)"
                    .to_owned(),
            );
        }
    }

    let mut out = ProtocolBindings::default();
    for (name, val) in entries {
        if val.is_null() || val.as_bool() == Some(false) {
            continue;
        }
        match name.as_str() {
            "temporal" => out.temporal = Some(parse_temporal(&val)),
            "locatable" => out.locatable = Some(parse_locatable(&val)),
            "quantifiable" => out.quantifiable = Some(parse_quantifiable(&val)),
            "financial" => out.financial = Some(parse_quantifiable(&val)),
            "connective" => out.connective = Some(parse_connective(&val)),
            "identifiable" => out.identifiable = Some(parse_identifiable(&val)),
            "synthesizing" => out.synthesizing = Some(parse_synthesizing(&val)),
            "verifiable" => out.verifiable = Some(parse_verifiable(&val)),
            "claimable" => out.claimable = Some(parse_claimable(&val)),
            _ => {
                out.unknown.insert(name, val);
            }
        }
    }
    Ok(out)
}

fn merge_slots_for_protocol(
    proto_name: &str,
    val: YamlValue,
    slots_map: Option<&Mapping>,
) -> YamlValue {
    let Some(extra) = slots_map
        .and_then(|s| s.get(YamlValue::String(proto_name.to_owned())))
        .and_then(YamlValue::as_mapping)
    else {
        return val;
    };
    match val {
        YamlValue::Mapping(mut map) => {
            for (k, v) in extra {
                map.entry(k.clone()).or_insert_with(|| v.clone());
            }
            YamlValue::Mapping(map)
        }
        YamlValue::Bool(true) | YamlValue::Null => YamlValue::Mapping(extra.clone()),
        other @ (YamlValue::Bool(false)
        | YamlValue::Number(_)
        | YamlValue::String(_)
        | YamlValue::Sequence(_)
        | YamlValue::Tagged(_)) => other,
    }
}

fn resolve_slots_for_list_protocols(
    proto_names: &[String],
    slots_map: Option<&Mapping>,
) -> Result<Vec<(String, YamlValue)>, String> {
    let Some(smap) = slots_map else {
        return Ok(proto_names
            .iter()
            .map(|p| (p.clone(), YamlValue::Bool(true)))
            .collect());
    };
    if proto_names.len() == 1 {
        let p = &proto_names[0];
        if let Some(sub) = smap.get(YamlValue::String(p.clone())) {
            if smap.len() > 1 {
                return Err(format!(
                    "slots: cannot mix nested '{p}:' section with sibling top-level keys"
                ));
            }
            return Ok(vec![(p.clone(), sub.clone())]);
        }
        return Ok(vec![(p.clone(), YamlValue::Mapping(smap.clone()))]);
    }
    let mut nested: BTreeMap<String, YamlValue> = BTreeMap::new();
    let mut flat: BTreeMap<String, Mapping> = BTreeMap::new();
    for (k, v) in smap {
        let ks = k
            .as_str()
            .ok_or_else(|| "slots keys must be strings".to_owned())?;
        if proto_names.iter().any(|p| p == ks) {
            nested.insert(ks.to_owned(), v.clone());
        }
    }
    for (k, v) in smap {
        let ks = k
            .as_str()
            .ok_or_else(|| "slots keys must be strings".to_owned())?;
        if nested.contains_key(ks) {
            continue;
        }
        let matching: Vec<&str> = proto_names
            .iter()
            .filter(|p| !nested.contains_key(p.as_str()) && known_slot_keys_for(p).contains(&ks))
            .map(String::as_str)
            .collect();
        match matching.as_slice() {
            [owner] => {
                flat.entry((*owner).to_owned())
                    .or_default()
                    .insert(k.clone(), v.clone());
            }
            [] => {
                return Err(format!(
                    "unknown key '{ks}' in slots: does not match any declared protocol ({})",
                    proto_names.join(", ")
                ));
            }
            many => {
                return Err(format!(
                    "ambiguous flat slot '{ks}' in slots: matches multiple declared protocols ({}); nest per-protocol under slots: {{ <protocol>: {{ {ks}: ... }} }}",
                    many.join(", ")
                ));
            }
        }
    }
    Ok(proto_names
        .iter()
        .map(|p| {
            let val = if let Some(sub) = nested.get(p) {
                sub.clone()
            } else if let Some(m) = flat.remove(p) {
                YamlValue::Mapping(m)
            } else {
                YamlValue::Bool(true)
            };
            (p.clone(), val)
        })
        .collect())
}

fn known_slot_keys_for(proto_name: &str) -> &'static [&'static str] {
    match proto_name {
        "temporal" => &["point", "start", "end", "each", "when"],
        "locatable" => &[
            "slot",
            "lat",
            "lon",
            "place",
            "country",
            "region",
            "subregion",
            "code",
            "state",
            "fips",
            "address",
        ],
        "quantifiable" | "financial" => &[
            "slot",
            "value",
            "amount",
            "unit",
            "currency",
            "kind",
            "kind_literal",
            "summable",
            "as_of",
            "period",
            "fiscal_year",
            "denominator",
            "entries",
            "figures",
            "slots",
            "each",
            "when",
        ],
        "connective" => &[
            "relation",
            "weight",
            "epistemic_role",
            "symmetric",
            "from",
            "src",
            "to",
            "dst",
            "endpoints",
        ],
        "identifiable" => &["schemes", "scheme", "field"],
        "synthesizing" => &["spokes", "sources", "inputs"],
        "claimable" => ALLOWED_CLAIMABLE_KEYS,
        _ => &[],
    }
}

fn map_opt_str(map: &Mapping, key: &str) -> Option<String> {
    map.get(YamlValue::String(key.to_owned()))
        .and_then(YamlValue::as_str)
        .map(str::to_owned)
}

fn map_opt_trimmed(map: &Mapping, key: &str) -> Option<String> {
    map.get(YamlValue::String(key.to_owned()))
        .and_then(YamlValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn parse_when_map(map: &Mapping) -> BTreeMap<String, serde_json::Value> {
    let Some(wmap) = map
        .get(YamlValue::String("when".to_owned()))
        .and_then(YamlValue::as_mapping)
    else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (k, v) in wmap {
        if let Some(ks) = k.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            if let Ok(jv) = crate::jcs::yaml_value_to_jcs_json(v) {
                out.insert(ks.to_owned(), jv);
            }
        }
    }
    out
}

fn collect_extra(map: &Mapping, known: &[&str]) -> BTreeMap<String, YamlValue> {
    let mut extra = BTreeMap::new();
    for (k, v) in map {
        if let Some(ks) = k.as_str() {
            if !known.contains(&ks) {
                extra.insert(ks.to_owned(), v.clone());
            }
        }
    }
    extra
}

fn parse_temporal(val: &YamlValue) -> TemporalBinding {
    let Some(map) = val.as_mapping() else {
        return TemporalBinding::default();
    };
    TemporalBinding {
        point: map_opt_str(map, "point"),
        start: map_opt_str(map, "start"),
        end: map_opt_str(map, "end"),
        each: map_opt_trimmed(map, "each"),
        when: parse_when_map(map),
        is_mapping: true,
        extra: collect_extra(map, &["point", "start", "end", "each", "when"]),
    }
}

fn parse_locatable(val: &YamlValue) -> LocatableBinding {
    let Some(map) = val.as_mapping() else {
        return LocatableBinding::default();
    };
    let known = [
        "slot",
        "lat",
        "lon",
        "place",
        "country",
        "region",
        "subregion",
        "code",
        "state",
        "fips",
        "address",
    ];
    LocatableBinding {
        slot: map_opt_str(map, "slot"),
        lat: map_opt_str(map, "lat"),
        lon: map_opt_str(map, "lon"),
        place: map_opt_str(map, "place"),
        country: map_opt_str(map, "country"),
        region: map_opt_str(map, "region"),
        subregion: map_opt_str(map, "subregion"),
        code: map_opt_str(map, "code"),
        state: map_opt_str(map, "state"),
        fips: map_opt_str(map, "fips"),
        address: map_opt_str(map, "address"),
        is_mapping: true,
        extra: collect_extra(map, &known),
    }
}

fn parse_quantity_slot(map: &Mapping) -> QuantitySlotBinding {
    let known = [
        "slot",
        "value",
        "amount",
        "unit",
        "currency",
        "kind",
        "kind_literal",
        "summable",
        "as_of",
        "period",
        "fiscal_year",
        "denominator",
        "each",
        "when",
        "entries",
        "figures",
        "slots",
    ];
    QuantitySlotBinding {
        slot: map_opt_str(map, "slot"),
        value: map_opt_str(map, "value"),
        amount: map_opt_str(map, "amount"),
        unit: map_opt_str(map, "unit"),
        currency: map_opt_str(map, "currency"),
        kind: map_opt_str(map, "kind"),
        kind_literal: map_opt_str(map, "kind_literal"),
        summable: map
            .get(YamlValue::String("summable".to_owned()))
            .and_then(YamlValue::as_bool),
        as_of: map_opt_str(map, "as_of"),
        period: map_opt_str(map, "period"),
        fiscal_year: map_opt_str(map, "fiscal_year"),
        denominator: map_opt_str(map, "denominator"),
        each: map_opt_trimmed(map, "each"),
        when: parse_when_map(map),
        extra: collect_extra(map, &known),
    }
}

fn parse_quantifiable(val: &YamlValue) -> QuantifiableBinding {
    let Some(map) = val.as_mapping() else {
        return QuantifiableBinding::default();
    };
    let mut entries = Vec::new();
    for key in ["entries", "figures", "slots"] {
        if let Some(seq) = map
            .get(YamlValue::String(key.to_owned()))
            .and_then(YamlValue::as_sequence)
        {
            for item in seq {
                if let Some(sub) = item.as_mapping() {
                    entries.push(parse_quantity_slot(sub));
                }
            }
        }
    }
    let mut inline_slot = parse_quantity_slot(map);
    let top_extra = std::mem::take(&mut inline_slot.extra);
    let has_inline =
        inline_slot.value.is_some() || inline_slot.amount.is_some() || inline_slot.each.is_some();
    QuantifiableBinding {
        inline: has_inline.then_some(inline_slot),
        entries,
        is_mapping: true,
        extra: top_extra,
    }
}

fn parse_endpoint(val: &YamlValue) -> Option<ConnectiveEndpoint> {
    if let Some(field) = val.as_str() {
        let f = field.trim();
        return (!f.is_empty()).then(|| ConnectiveEndpoint {
            field: f.to_owned(),
            role: None,
        });
    }
    let m = val.as_mapping()?;
    let field = map_opt_trimmed(m, "field")?;
    let role = map_opt_trimmed(m, "role");
    Some(ConnectiveEndpoint { field, role })
}

fn parse_connective(val: &YamlValue) -> ConnectiveBinding {
    let Some(map) = val.as_mapping() else {
        return ConnectiveBinding::default();
    };
    let from = map
        .get(YamlValue::String("from".to_owned()))
        .or_else(|| map.get(YamlValue::String("src".to_owned())))
        .and_then(parse_endpoint);
    let to = map
        .get(YamlValue::String("to".to_owned()))
        .or_else(|| map.get(YamlValue::String("dst".to_owned())))
        .and_then(parse_endpoint);
    let endpoints = map
        .get(YamlValue::String("endpoints".to_owned()))
        .and_then(YamlValue::as_sequence)
        .map(|seq| seq.iter().filter_map(parse_endpoint).collect())
        .unwrap_or_default();
    let known = [
        "relation",
        "weight",
        "epistemic_role",
        "symmetric",
        "from",
        "src",
        "to",
        "dst",
        "endpoints",
    ];
    ConnectiveBinding {
        relation: map_opt_trimmed(map, "relation"),
        weight: map_opt_str(map, "weight"),
        epistemic_role: map_opt_trimmed(map, "epistemic_role"),
        symmetric: map
            .get(YamlValue::String("symmetric".to_owned()))
            .and_then(YamlValue::as_bool)
            .unwrap_or(false),
        from,
        to,
        endpoints,
        is_mapping: true,
        extra: collect_extra(map, &known),
    }
}

fn parse_identifiable(val: &YamlValue) -> IdentifiableBinding {
    let Some(map) = val.as_mapping() else {
        return IdentifiableBinding::default();
    };
    let mut schemes = BTreeMap::new();
    if let Some(sub) = map
        .get(YamlValue::String("schemes".to_owned()))
        .and_then(YamlValue::as_mapping)
    {
        for (k, v) in sub {
            if let (Some(sk), Some(fv)) = (k.as_str(), v.as_str()) {
                schemes.insert(sk.to_owned(), fv.to_owned());
            }
        }
    } else if let (Some(scheme), Some(field)) =
        (map_opt_str(map, "scheme"), map_opt_str(map, "field"))
    {
        schemes.insert(scheme, field);
    } else {
        for (k, v) in map {
            if let (Some(sk), Some(fv)) = (k.as_str(), v.as_str()) {
                schemes.insert(sk.to_owned(), fv.to_owned());
            }
        }
    }
    IdentifiableBinding {
        schemes,
        is_mapping: true,
    }
}

fn parse_synthesizing(val: &YamlValue) -> SynthesizingBinding {
    let Some(map) = val.as_mapping() else {
        return SynthesizingBinding::default();
    };
    SynthesizingBinding {
        spokes: map_opt_str(map, "spokes"),
        sources: map_opt_str(map, "sources"),
        inputs: map_opt_str(map, "inputs"),
        is_mapping: true,
        extra: collect_extra(map, &["spokes", "sources", "inputs"]),
    }
}

fn parse_verifiable(val: &YamlValue) -> VerifiableBinding {
    let Some(map) = val.as_mapping() else {
        return VerifiableBinding::default();
    };
    VerifiableBinding {
        is_mapping: true,
        extra: collect_extra(map, &[]),
    }
}
