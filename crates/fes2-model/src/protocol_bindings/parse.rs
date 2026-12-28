//! Parses a type's `protocols:` from `kb.yaml` into `ProtocolBindings`. Accepts both forms: a
//! mapping of protocol name to slots, and a list of names with a sibling `slots:` mapping
//! (see ADR-0056).

use crate::protocol_bindings::claimable::{parse_claimable, ALLOWED_CLAIMABLE_KEYS};
use crate::protocol_bindings::{
    ConnectiveBinding, ConnectiveEndpoint, IdentifiableBinding, LocatableBinding, ProtocolBindings,
    QuantifiableBinding, QuantitySlotBinding, SynthesizingBinding, TemporalBinding,
    VerifiableBinding,
};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Parses `protocols:` (either a mapping or a sequence of names) combined with an optional
/// sibling `slots:` mapping into [`ProtocolBindings`]. See ADR-0056 for the sequence form.
pub(crate) fn parse_protocol_bindings(
    protocols_val: Option<Value>,
    slots_val: Option<Value>,
) -> Result<ProtocolBindings, String> {
    let slots_map = match slots_val.as_ref() {
        None | Some(Value::Null) => None,
        Some(Value::Object(m)) => Some(m),
        Some(Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_)) => {
            return Err("slots must be a mapping (`slots: { ... }`)".to_owned());
        }
    };
    let mut entries: Vec<(String, Value)> = Vec::new();
    match protocols_val {
        None | Some(Value::Null) => {}
        Some(Value::Object(map)) => {
            for (name, v) in map {
                let merged = merge_slots_for_protocol(&name, v, slots_map);
                entries.push((name, merged));
            }
        }
        Some(Value::Array(seq)) => {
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
        Some(Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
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
    val: Value,
    slots_map: Option<&Map<String, Value>>,
) -> Value {
    let Some(extra) = slots_map
        .and_then(|s| s.get(proto_name))
        .and_then(Value::as_object)
    else {
        return val;
    };
    match val {
        Value::Object(mut map) => {
            for (k, v) in extra {
                map.entry(k.clone()).or_insert_with(|| v.clone());
            }
            Value::Object(map)
        }
        Value::Bool(true) | Value::Null => Value::Object(extra.clone()),
        other @ (Value::Bool(false) | Value::Number(_) | Value::String(_) | Value::Array(_)) => {
            other
        }
    }
}

fn resolve_slots_for_list_protocols(
    proto_names: &[String],
    slots_map: Option<&Map<String, Value>>,
) -> Result<Vec<(String, Value)>, String> {
    let Some(smap) = slots_map else {
        return Ok(proto_names
            .iter()
            .map(|p| (p.clone(), Value::Bool(true)))
            .collect());
    };
    if proto_names.len() == 1 {
        let p = &proto_names[0];
        if let Some(sub) = smap.get(p) {
            if smap.len() > 1 {
                return Err(format!(
                    "slots: cannot mix nested '{p}:' section with sibling top-level keys"
                ));
            }
            return Ok(vec![(p.clone(), sub.clone())]);
        }
        return Ok(vec![(p.clone(), Value::Object(smap.clone()))]);
    }
    let mut nested: BTreeMap<String, Value> = BTreeMap::new();
    let mut flat: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    for (k, v) in smap {
        if proto_names.iter().any(|p| p == k) {
            nested.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in smap {
        let ks = k.as_str();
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
                Value::Object(m)
            } else {
                Value::Bool(true)
            };
            (p.clone(), val)
        })
        .collect())
}

pub fn known_slot_keys_for(proto_name: &str) -> &'static [&'static str] {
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
        "verifiable" => &[],
        "claimable" => ALLOWED_CLAIMABLE_KEYS,
        _ => &[],
    }
}

fn map_opt_str(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn map_opt_trimmed(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn parse_when_map(map: &Map<String, Value>) -> BTreeMap<String, Value> {
    let Some(wmap) = map.get("when").and_then(Value::as_object) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (k, v) in wmap {
        let ks = k.trim();
        if !ks.is_empty() {
            out.insert(ks.to_owned(), v.clone());
        }
    }
    out
}

fn collect_extra(map: &Map<String, Value>, known: &[&str]) -> BTreeMap<String, Value> {
    let mut extra = BTreeMap::new();
    for (k, v) in map {
        if !known.contains(&k.as_str()) {
            extra.insert(k.clone(), v.clone());
        }
    }
    extra
}

fn parse_temporal(val: &Value) -> TemporalBinding {
    let Some(map) = val.as_object() else {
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

fn parse_locatable(val: &Value) -> LocatableBinding {
    let Some(map) = val.as_object() else {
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

fn parse_quantity_slot(map: &Map<String, Value>) -> QuantitySlotBinding {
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
        summable: map.get("summable").and_then(Value::as_bool),
        as_of: map_opt_str(map, "as_of"),
        period: map_opt_str(map, "period"),
        fiscal_year: map_opt_str(map, "fiscal_year"),
        denominator: map_opt_str(map, "denominator"),
        each: map_opt_trimmed(map, "each"),
        when: parse_when_map(map),
        extra: collect_extra(map, &known),
    }
}

fn parse_quantifiable(val: &Value) -> QuantifiableBinding {
    if val.is_array() {
        return QuantifiableBinding {
            bare_list: true,
            is_mapping: true,
            ..QuantifiableBinding::default()
        };
    }
    let Some(map) = val.as_object() else {
        return QuantifiableBinding::default();
    };
    let mut entries = Vec::new();
    let mut unsupported_lists = Vec::new();
    for key in ["entries", "figures", "slots"] {
        let mut unsupported = false;
        match map.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::Array(seq)) => {
                for item in seq {
                    match item.as_object() {
                        Some(sub) => entries.push(parse_quantity_slot(sub)),
                        None => unsupported = true,
                    }
                }
            }
            Some(_) => unsupported = true,
        }
        if unsupported {
            unsupported_lists.push(key.to_owned());
        }
    }
    let mut inline_slot = parse_quantity_slot(map);
    let top_extra = std::mem::take(&mut inline_slot.extra);
    let has_inline =
        inline_slot.value.is_some() || inline_slot.amount.is_some() || inline_slot.each.is_some();
    QuantifiableBinding {
        inline: has_inline.then_some(inline_slot),
        entries,
        unsupported_lists,
        bare_list: false,
        is_mapping: true,
        extra: top_extra,
    }
}

fn parse_endpoint(val: &Value) -> Option<ConnectiveEndpoint> {
    if let Some(field) = val.as_str() {
        let f = field.trim();
        return (!f.is_empty()).then(|| ConnectiveEndpoint {
            field: f.to_owned(),
            role: None,
        });
    }
    let m = val.as_object()?;
    let field = map_opt_trimmed(m, "field")?;
    let role = map_opt_trimmed(m, "role");
    Some(ConnectiveEndpoint { field, role })
}

fn parse_connective(val: &Value) -> ConnectiveBinding {
    let Some(map) = val.as_object() else {
        return ConnectiveBinding::default();
    };
    let from = map
        .get("from")
        .or_else(|| map.get("src"))
        .and_then(parse_endpoint);
    let to = map
        .get("to")
        .or_else(|| map.get("dst"))
        .and_then(parse_endpoint);
    let endpoints = map
        .get("endpoints")
        .and_then(Value::as_array)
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
            .get("symmetric")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        from,
        to,
        endpoints,
        is_mapping: true,
        extra: collect_extra(map, &known),
    }
}

fn parse_identifiable(val: &Value) -> IdentifiableBinding {
    let Some(map) = val.as_object() else {
        return IdentifiableBinding::default();
    };
    let mut schemes = BTreeMap::new();
    let mut extra = BTreeMap::new();
    if let Some(sub) = map.get("schemes").and_then(Value::as_object) {
        for (sk, v) in sub {
            if let Some(fv) = v.as_str() {
                schemes.insert(sk.clone(), fv.to_owned());
            } else {
                extra.insert(format!("schemes.{sk}"), v.clone());
            }
        }
        extra.extend(collect_extra(map, &["schemes"]));
    } else if let (Some(scheme), Some(field)) =
        (map_opt_str(map, "scheme"), map_opt_str(map, "field"))
    {
        schemes.insert(scheme, field);
        extra.extend(collect_extra(map, &["scheme", "field"]));
    } else {
        for (sk, v) in map {
            if let Some(fv) = v.as_str() {
                schemes.insert(sk.clone(), fv.to_owned());
            } else {
                extra.insert(sk.clone(), v.clone());
            }
        }
    }
    IdentifiableBinding {
        schemes,
        is_mapping: true,
        extra,
    }
}

fn parse_synthesizing(val: &Value) -> SynthesizingBinding {
    let Some(map) = val.as_object() else {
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

fn parse_verifiable(val: &Value) -> VerifiableBinding {
    let Some(map) = val.as_object() else {
        return VerifiableBinding::default();
    };
    VerifiableBinding {
        is_mapping: true,
        extra: collect_extra(map, &[]),
    }
}
