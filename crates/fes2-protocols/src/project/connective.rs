//! Projects a `connective` binding into graph edges: one edge for each pair of entries its
//! endpoint fields reference (and the reverse edge when the binding is symmetric), each naming
//! the connecting entry it came from.

use crate::project::fields::{field_as_f64, field_as_str, field_as_string_list};
use fes2_model::{split_entry_ref, ConnectiveBinding, ConnectiveEndpoint};
use fes2_patch::ParsedEntry;
use std::collections::BTreeSet;

/// One edge between two entries that a `connective` entry joins, as stored in the SQLite
/// `idx_edge` table. `via_kb` and `via_id` name the connecting entry. See ADR-0007 §3.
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
    binding: &ConnectiveBinding,
    parsed: &ParsedEntry,
    out: &mut Vec<EdgeRow>,
) {
    let default_rel = field_as_str(&parsed.fields, "type").unwrap_or_else(|| "connects".into());
    let relation = binding
        .relation
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or(default_rel);
    let weight = binding
        .weight
        .as_deref()
        .and_then(|wf| field_as_f64(&parsed.fields, wf))
        .filter(|w| w.is_finite());
    let epistemic_role = binding
        .epistemic_role
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let meta = ConnectiveMeta {
        kb: kb.to_owned(),
        id: id.to_owned(),
        relation,
        weight,
        epistemic_role,
        symmetric: binding.symmetric,
    };

    let mut pairs: Vec<(&ConnectiveEndpoint, &ConnectiveEndpoint)> = Vec::new();
    if let (Some(src), Some(dst)) = (&binding.from, &binding.to) {
        pairs.push((src, dst));
    }
    let eps = &binding.endpoints;
    for i in 0..eps.len() {
        for j in (i + 1)..eps.len() {
            pairs.push((&eps[i], &eps[j]));
        }
    }

    emit_edge_pairs(&meta, &pairs, parsed, out);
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
    pairs: &[(&ConnectiveEndpoint, &ConnectiveEndpoint)],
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
