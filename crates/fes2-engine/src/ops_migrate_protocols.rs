use crate::ops_migrate_task::task_claimable_binding;
use fes2_model::{
    EpistemicRole, FieldSpec, FieldType, RelationSpec, RelationTopology, TreeParent,
    UNIVERSAL_OPTIONAL_FIELDS, UNIVERSAL_REQUIRED_FIELDS,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const QUANTIFIABLE_FIELD_NAMES: &[&str] = &[
    "amount",
    "award_amount",
    "obligation",
    "obligated_amount",
    "budget",
    "cost",
    "ceiling",
    "total_amount",
    "price",
    "salary",
    "funding",
    "grant_amount",
    "per_diem",
    "quantity",
    "headcount",
    "capacity",
    "value",
];

pub(crate) fn normalize_relation_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_us = false;
    for ch in raw.trim().chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            out.push(lower);
            prev_us = false;
        } else if !out.is_empty() && !prev_us {
            out.push('_');
            prev_us = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        return "related".to_owned();
    }
    if out.as_bytes()[0].is_ascii_digit()
        || UNIVERSAL_REQUIRED_FIELDS.contains(&out.as_str())
        || UNIVERSAL_OPTIONAL_FIELDS.contains(&out.as_str())
    {
        return format!("rel_{out}");
    }
    out
}

pub(crate) fn infer_relation_spec(
    rel_name: &str,
    v1_relations: Option<&serde_json::Map<String, Value>>,
) -> RelationSpec {
    let v1_val = v1_relations.and_then(|m| {
        m.get(rel_name).or_else(|| {
            m.iter()
                .find(|(k, _)| normalize_relation_name(k) == rel_name)
                .map(|(_, v)| v)
        })
    });
    let v1_obj = v1_val.and_then(Value::as_object);

    let inverse = v1_obj
        .and_then(|o| o.get("inverse"))
        .and_then(Value::as_str)
        .or_else(|| v1_val.and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| default_inverse_for(rel_name));

    let epistemic_role = v1_obj
        .and_then(|o| o.get("epistemic_role"))
        .and_then(Value::as_str)
        .and_then(parse_epistemic_role)
        .or_else(|| default_epistemic_role_for(rel_name));

    let topology = v1_obj
        .and_then(|o| o.get("topology"))
        .and_then(Value::as_str)
        .and_then(parse_topology);

    let raw_parent = v1_obj
        .and_then(|o| o.get("parent"))
        .and_then(Value::as_str)
        .and_then(parse_tree_parent);

    let parent = match topology {
        Some(RelationTopology::Tree) => Some(raw_parent.unwrap_or(TreeParent::Dst)),
        Some(RelationTopology::Dag | RelationTopology::Network | RelationTopology::Symmetric)
        | None => None,
    };

    RelationSpec {
        inverse,
        epistemic_role,
        topology,
        parent,
    }
}

fn default_inverse_for(rel_name: &str) -> String {
    match rel_name {
        "related" => "related".to_owned(),
        "depends_on" => "depended_on_by".to_owned(),
        "supports" => "supported_by".to_owned(),
        "contradicts" => "contradicted_by".to_owned(),
        "blocked_by" => "blocks".to_owned(),
        "blocks" => "blocked_by".to_owned(),
        "supersedes" => "superseded_by".to_owned(),
        "cites" => "cited_by".to_owned(),
        "funded_by" => "funds".to_owned(),
        "employed_by" => "employs".to_owned(),
        "authored_by" => "authored".to_owned(),
        "awarded_to" => "awarded_by".to_owned(),
        "located_in" => "contains_location".to_owned(),
        "part_of" => "has_part".to_owned(),
        "parent_of" => "child_of".to_owned(),
        "subtask_of" => "has_subtask".to_owned(),
        "tracks" => "tracked_by".to_owned(),
        "touches" => "touched_by".to_owned(),
        other => format!("inv_{other}"),
    }
}

fn default_epistemic_role_for(rel_name: &str) -> Option<EpistemicRole> {
    match rel_name {
        "supports" | "evidence_for" | "corroborates" | "evidences" => Some(EpistemicRole::Supports),
        "contradicts" | "refutes" | "disputes" | "challenges" => Some(EpistemicRole::Contradicts),
        "depends_on" | "requires" | "rests_on" | "premises" => Some(EpistemicRole::DependsOn),
        "supersedes" => Some(EpistemicRole::Supersedes),
        _ => None,
    }
}

fn parse_epistemic_role(raw: &str) -> Option<EpistemicRole> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "supports" => Some(EpistemicRole::Supports),
        "contradicts" => Some(EpistemicRole::Contradicts),
        "depends_on" => Some(EpistemicRole::DependsOn),
        "supersedes" => Some(EpistemicRole::Supersedes),
        _ => None,
    }
}

fn parse_topology(raw: &str) -> Option<RelationTopology> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "tree" => Some(RelationTopology::Tree),
        "dag" => Some(RelationTopology::Dag),
        "network" => Some(RelationTopology::Network),
        "symmetric" => Some(RelationTopology::Symmetric),
        _ => None,
    }
}

fn parse_tree_parent(raw: &str) -> Option<TreeParent> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "dst" => Some(TreeParent::Dst),
        "src" => Some(TreeParent::Src),
        _ => None,
    }
}

pub(crate) fn synthesize_type_protocols(
    etype: &str,
    fields: &BTreeMap<String, FieldSpec>,
    v1_type: Option<&serde_json::Map<String, Value>>,
    v1_fields: Option<&serde_json::Map<String, Value>>,
) -> BTreeMap<String, serde_yaml::Value> {
    let mut protocols = BTreeMap::new();
    let presets = extract_v1_presets(v1_type);

    if etype == "task" {
        protocols.insert("claimable".to_owned(), task_claimable_binding());
    }
    if let Some(binding) = synthesize_temporal(fields, &presets) {
        protocols.insert("temporal".to_owned(), binding);
    }
    if let Some(binding) = synthesize_locatable(fields, &presets) {
        protocols.insert("locatable".to_owned(), binding);
    }
    if let Some(binding) = synthesize_quantifiable(etype, fields, v1_fields, &presets) {
        protocols.insert("quantifiable".to_owned(), binding);
    }
    if let Some(binding) = synthesize_connective(etype, fields, v1_fields, &presets) {
        protocols.insert("connective".to_owned(), binding);
    }
    protocols
}

fn extract_v1_presets(v1_type: Option<&serde_json::Map<String, Value>>) -> BTreeSet<String> {
    let mut presets = BTreeSet::new();
    let Some(obj) = v1_type else {
        return presets;
    };
    if let Some(p) = obj.get("preset").and_then(Value::as_str) {
        let low = p.trim().to_ascii_lowercase();
        if !low.is_empty() {
            presets.insert(low);
        }
    }
    for key in ["presets", "protocols", "traits"] {
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            for item in arr.iter().filter_map(Value::as_str) {
                let low = item.trim().to_ascii_lowercase();
                if !low.is_empty() {
                    presets.insert(low);
                }
            }
        }
        if let Some(map) = obj.get(key).and_then(Value::as_object) {
            for k in map.keys() {
                presets.insert(k.trim().to_ascii_lowercase());
            }
        }
    }
    presets
}

fn synthesize_temporal(
    fields: &BTreeMap<String, FieldSpec>,
    presets: &BTreeSet<String>,
) -> Option<serde_yaml::Value> {
    let is_temporal_field = |name: &str| {
        fields.get(name).is_some_and(|f| {
            matches!(f.field_type, FieldType::Date | FieldType::Timestamp)
                || (presets.contains("temporal") && matches!(f.field_type, FieldType::Text))
        })
    };
    let s = |v: &str| serde_yaml::Value::String(v.to_owned());

    for (start, end) in [
        ("start_date", "end_date"),
        ("date_start", "date_end"),
        ("valid_from", "valid_to"),
        ("effective_date", "expiration_date"),
        ("period_start", "period_end"),
        ("start", "end"),
    ] {
        if is_temporal_field(start) {
            let mut m = serde_yaml::Mapping::new();
            m.insert(s("start"), s(start));
            if is_temporal_field(end) {
                m.insert(s("end"), s(end));
            }
            return Some(serde_yaml::Value::Mapping(m));
        }
    }

    for point in [
        "date",
        "event_date",
        "happened_on",
        "occurred_on",
        "published_date",
        "source_published_date",
        "timestamp",
    ] {
        if is_temporal_field(point) {
            let mut m = serde_yaml::Mapping::new();
            m.insert(s("point"), s(point));
            return Some(serde_yaml::Value::Mapping(m));
        }
    }
    None
}

fn synthesize_locatable(
    fields: &BTreeMap<String, FieldSpec>,
    presets: &BTreeSet<String>,
) -> Option<serde_yaml::Value> {
    let mut m = serde_yaml::Mapping::new();
    let s = |v: &str| serde_yaml::Value::String(v.to_owned());

    let find_num = |names: &[&'static str]| -> Option<&'static str> {
        names.iter().copied().find(|n| {
            fields
                .get(*n)
                .is_some_and(|f| matches!(f.field_type, FieldType::Number))
        })
    };
    let find_text = |names: &[&'static str]| -> Option<&'static str> {
        names.iter().copied().find(|n| {
            fields
                .get(*n)
                .is_some_and(|f| matches!(f.field_type, FieldType::Text | FieldType::Select))
        })
    };

    if let (Some(lat), Some(lon)) = (
        find_num(&["lat", "latitude"]),
        find_num(&["lon", "lng", "longitude"]),
    ) {
        m.insert(s("lat"), s(lat));
        m.insert(s("lon"), s(lon));
    }
    for (slot, candidates) in [
        ("country", &["country", "country_code"][..]),
        ("region", &["region", "province"][..]),
        ("subregion", &["subregion", "county", "city"][..]),
        ("fips", &["fips", "fips_code"][..]),
        ("address", &["address", "street_address"][..]),
        ("place", &["place", "location"][..]),
    ] {
        if let Some(field) = find_text(candidates) {
            m.insert(s(slot), s(field));
        }
    }

    let has_geo_preset = presets.contains("locatable")
        || presets.contains("geo")
        || presets.contains("location")
        || presets.contains("place")
        || presets.contains("facility");
    if !m.is_empty() || has_geo_preset {
        for (slot, candidates) in [
            ("state", &["state"][..]),
            ("code", &["code", "postal_code", "zip"][..]),
        ] {
            if let Some(field) = find_text(candidates) {
                m.insert(s(slot), s(field));
            }
        }
    }

    (!m.is_empty()).then_some(serde_yaml::Value::Mapping(m))
}

fn synthesize_quantifiable(
    etype: &str,
    fields: &BTreeMap<String, FieldSpec>,
    v1_fields: Option<&serde_json::Map<String, Value>>,
    presets: &BTreeSet<String>,
) -> Option<serde_yaml::Value> {
    let v1_quant_field = v1_fields.and_then(|vf| {
        vf.iter().find_map(|(fname, spec)| {
            let ty = spec
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let is_q = matches!(ty.as_str(), "currency" | "money" | "quantity" | "amount");
            let declared_num = fields
                .get(fname)
                .is_some_and(|f| matches!(f.field_type, FieldType::Number));
            (is_q && declared_num).then(|| fname.clone())
        })
    });

    let val_field = v1_quant_field.or_else(|| {
        QUANTIFIABLE_FIELD_NAMES.iter().find_map(|name| {
            if etype == "task" && *name == "value" {
                return None;
            }
            fields
                .get(*name)
                .filter(|f| matches!(f.field_type, FieldType::Number))
                .map(|_| (*name).to_owned())
        })
    });

    let val_field = val_field.or_else(|| {
        if presets.contains("quantifiable") || presets.contains("financial") {
            fields.iter().find_map(|(k, f)| {
                if etype == "task" && k == "rank" {
                    return None;
                }
                matches!(f.field_type, FieldType::Number).then(|| k.clone())
            })
        } else {
            None
        }
    })?;

    let s = |v: &str| serde_yaml::Value::String(v.to_owned());
    let mut m = serde_yaml::Mapping::new();
    m.insert(s("value"), s(&val_field));
    if let Some(unit_f) = ["unit", "currency"]
        .into_iter()
        .find(|n| fields.contains_key(*n))
    {
        m.insert(s("unit"), s(unit_f));
    }
    if let Some(period_f) = ["period", "fiscal_year"]
        .into_iter()
        .find(|n| fields.contains_key(*n))
    {
        m.insert(s("period"), s(period_f));
    }
    if let Some(as_of_f) = ["as_of", "date"]
        .into_iter()
        .find(|n| fields.contains_key(*n))
    {
        m.insert(s("as_of"), s(as_of_f));
    }
    Some(serde_yaml::Value::Mapping(m))
}

fn synthesize_connective(
    etype: &str,
    fields: &BTreeMap<String, FieldSpec>,
    v1_fields: Option<&serde_json::Map<String, Value>>,
    presets: &BTreeSet<String>,
) -> Option<serde_yaml::Value> {
    let has_preset = presets.contains("connective")
        || presets.contains("edge")
        || presets.contains("connection")
        || presets.contains("relation");

    let is_endpoint = |name: &str| -> bool {
        let Some(f) = fields.get(name) else {
            return false;
        };
        if matches!(f.field_type, FieldType::Ref | FieldType::RefList) {
            return true;
        }
        let v1_ref = v1_fields
            .and_then(|vf| vf.get(name))
            .and_then(|s| s.get("type"))
            .and_then(Value::as_str)
            .is_some_and(|t| {
                matches!(
                    t.trim().to_ascii_lowercase().as_str(),
                    "ref" | "entry_ref" | "ref_list" | "link" | "reference"
                )
            });
        (has_preset || v1_ref) && matches!(f.field_type, FieldType::Text | FieldType::List)
    };

    let (from_f, to_f) = [
        ("from", "to"),
        ("src", "dst"),
        ("source", "target"),
        ("actor", "target"),
        ("grantor", "recipient"),
        ("awarder", "recipient"),
        ("subject", "object"),
    ]
    .into_iter()
    .find(|(a, b)| is_endpoint(a) && is_endpoint(b))?;

    let s = |v: &str| serde_yaml::Value::String(v.to_owned());
    let mut m = serde_yaml::Mapping::new();
    m.insert(s("from"), s(from_f));
    m.insert(s("to"), s(to_f));
    m.insert(s("relation"), s(etype));
    if let Some(wf) = ["weight", "amount"].into_iter().find(|n| {
        fields
            .get(*n)
            .is_some_and(|f| matches!(f.field_type, FieldType::Number))
    }) {
        m.insert(s("weight"), s(wf));
    }
    Some(serde_yaml::Value::Mapping(m))
}
