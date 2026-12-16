use crate::project_helpers::{
    field_as_f64, field_as_str, field_as_string_list, yaml_map_bool, yaml_map_str,
};
use fes2_model::split_entry_ref;
use fes2_patch::ParsedEntry;
use serde_yaml::{Mapping, Value as YamlValue};
use std::collections::BTreeSet;

/// Canonical edge row projected into SQLite `idx_edge` for `connective` hyperedges (`ADR-0007` §3).
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeRow {
    pub src_kb: String,
    pub src_id: String,
    pub relation: String,
    pub dst_kb: String,
    pub dst_id: String,
    pub via_kb: Option<String>,
    pub via_id: Option<String>,
    pub src_role: Option<String>,
    pub dst_role: Option<String>,
    pub weight: Option<f64>,
    pub epistemic_role: Option<String>,
    pub source_kind: String,
}

#[derive(Debug, Clone)]
struct EndpointSpec {
    field: String,
    role: Option<String>,
}

struct ConnectiveMeta {
    kb: String,
    id: String,
    relation: String,
    weight: Option<f64>,
    epistemic_role: Option<String>,
    symmetric: bool,
}

/// Projects `connective` protocol bindings (`from`/`to`, `src`/`dst`, or `endpoints` list)
/// into `EdgeRow` records carrying `via_kb`, `via_id`, and `source_kind = "connective"`.
pub(crate) fn project_connective(
    kb: &str,
    id: &str,
    binding: &YamlValue,
    parsed: &ParsedEntry,
    out: &mut Vec<EdgeRow>,
) {
    let Some(map) = binding.as_mapping() else {
        return;
    };
    let default_rel = field_as_str(&parsed.fields, "type").unwrap_or_else(|| "connects".into());
    let relation = yaml_map_str(map, "relation")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or(default_rel);
    let weight = yaml_map_str(map, "weight")
        .and_then(|wf| field_as_f64(&parsed.fields, wf))
        .filter(|w| w.is_finite());
    let epistemic_role = yaml_map_str(map, "epistemic_role")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let symmetric = yaml_map_bool(map, "symmetric").unwrap_or(false);

    let meta = ConnectiveMeta {
        kb: kb.to_owned(),
        id: id.to_owned(),
        relation,
        weight,
        epistemic_role,
        symmetric,
    };

    let mut pairs: Vec<(EndpointSpec, EndpointSpec)> = Vec::new();
    let src_spec = parse_slot_endpoint(map, "from").or_else(|| parse_slot_endpoint(map, "src"));
    let dst_spec = parse_slot_endpoint(map, "to").or_else(|| parse_slot_endpoint(map, "dst"));
    if let (Some(src), Some(dst)) = (src_spec, dst_spec) {
        pairs.push((src, dst));
    }

    if let Some(seq) = map
        .get(YamlValue::String("endpoints".to_owned()))
        .and_then(YamlValue::as_sequence)
    {
        let eps: Vec<EndpointSpec> = seq.iter().filter_map(parse_endpoint_value).collect();
        for i in 0..eps.len() {
            for j in (i + 1)..eps.len() {
                pairs.push((eps[i].clone(), eps[j].clone()));
            }
        }
    }

    emit_edge_pairs(&meta, &pairs, parsed, out);
}

fn parse_slot_endpoint(map: &Mapping, key: &str) -> Option<EndpointSpec> {
    map.get(YamlValue::String(key.to_owned()))
        .and_then(parse_endpoint_value)
}

fn parse_endpoint_value(val: &YamlValue) -> Option<EndpointSpec> {
    if let Some(field) = val.as_str() {
        let f = field.trim();
        return (!f.is_empty()).then(|| EndpointSpec {
            field: f.to_owned(),
            role: None,
        });
    }
    let m = val.as_mapping()?;
    let field = yaml_map_str(m, "field")?.trim();
    if field.is_empty() {
        return None;
    }
    let role = yaml_map_str(m, "role")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some(EndpointSpec {
        field: field.to_owned(),
        role,
    })
}

type EdgeDedupKey = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
);

fn emit_edge_pairs(
    meta: &ConnectiveMeta,
    pairs: &[(EndpointSpec, EndpointSpec)],
    parsed: &ParsedEntry,
    out: &mut Vec<EdgeRow>,
) {
    let mut seen: BTreeSet<EdgeDedupKey> = BTreeSet::new();
    for (src_ep, dst_ep) in pairs {
        let src_refs = field_as_string_list(&parsed.fields, &src_ep.field);
        let dst_refs = field_as_string_list(&parsed.fields, &dst_ep.field);
        for raw_s in &src_refs {
            let (sk_opt, si) = split_entry_ref(raw_s);
            if si.is_empty() {
                continue;
            }
            let sk = sk_opt.unwrap_or(&meta.kb);
            for raw_d in &dst_refs {
                let (dk_opt, di) = split_entry_ref(raw_d);
                if di.is_empty() {
                    continue;
                }
                let dk = dk_opt.unwrap_or(&meta.kb);
                push_unique_edge(
                    &mut seen,
                    out,
                    meta,
                    (sk, si, src_ep.role.clone()),
                    (dk, di, dst_ep.role.clone()),
                );
                if meta.symmetric {
                    push_unique_edge(
                        &mut seen,
                        out,
                        meta,
                        (dk, di, dst_ep.role.clone()),
                        (sk, si, src_ep.role.clone()),
                    );
                }
            }
        }
    }
}

type EndpointTarget<'a> = (&'a str, &'a str, Option<String>);

fn push_unique_edge(
    seen: &mut BTreeSet<EdgeDedupKey>,
    out: &mut Vec<EdgeRow>,
    meta: &ConnectiveMeta,
    src: EndpointTarget<'_>,
    dst: EndpointTarget<'_>,
) {
    let key = (
        src.0.to_owned(),
        src.1.to_owned(),
        meta.relation.clone(),
        dst.0.to_owned(),
        dst.1.to_owned(),
        src.2.clone(),
        dst.2.clone(),
    );
    if !seen.insert(key) {
        return;
    }
    out.push(EdgeRow {
        src_kb: src.0.to_owned(),
        src_id: src.1.to_owned(),
        relation: meta.relation.clone(),
        dst_kb: dst.0.to_owned(),
        dst_id: dst.1.to_owned(),
        via_kb: Some(meta.kb.clone()),
        via_id: Some(meta.id.clone()),
        src_role: src.2,
        dst_role: dst.2,
        weight: meta.weight,
        epistemic_role: meta.epistemic_role.clone(),
        source_kind: "connective".to_owned(),
    });
}
