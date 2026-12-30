//! Builds the part of a query reply that reports on the query itself: which filters were applied,
//! which were dropped and why, which KBs were not searched, and whether `limit`, `offset` or
//! `facets_only` cut the hits short.

use crate::query::sort::SortSpec;
use fes2_model::{
    EntryHit, FacetBucket, MatchVerdict, QuantityAggregation, QueryOutcome, QueryRequest,
    ReadScope, SearchMode,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct FullOutcomeParts {
    pub verdict: MatchVerdict,
    pub match_basis: Vec<String>,
    pub searched: Vec<String>,
    pub not_searched: Vec<String>,
    pub total: usize,
    pub hits: Vec<EntryHit>,
    pub tag_matches: Vec<String>,
    pub identifier_matches: Vec<String>,
    pub facets: BTreeMap<String, Vec<FacetBucket>>,
    pub aggregations: BTreeMap<String, QuantityAggregation>,
    pub has_text: bool,
    pub reranked: bool,
    pub has_unembedded: bool,
    pub has_any_embedded: bool,
    pub effective_min_score: Option<String>,
    pub graph_truncated: bool,
}

pub(crate) fn build_full_query_outcome(
    library_name: &str,
    scope: &ReadScope,
    req: &QueryRequest,
    sort_spec: &SortSpec,
    parts: FullOutcomeParts,
) -> QueryOutcome {
    let body_truncated_by_model = parts.hits.iter().any(|h| h.body_truncated_by_model);
    let tr = compute_query_transparency(&TransparencyInputs {
        req,
        scope,
        searched: &parts.searched,
        has_text: parts.has_text,
        has_unembedded: parts.has_unembedded,
        has_any_embedded: parts.has_any_embedded,
        reranked: parts.reranked,
        effective_min_score: parts.effective_min_score.as_deref(),
        sort_spec,
        total: parts.total,
        returned_hits: parts.hits.len(),
        suppress_hits: req.facets_only,
    });
    QueryOutcome {
        library: library_name.to_owned(),
        match_verdict: parts.verdict,
        match_basis: parts.match_basis,
        searched: parts.searched,
        not_searched: parts.not_searched,
        total: parts.total,
        hits: parts.hits,
        tag_matches: parts.tag_matches,
        identifier_matches: parts.identifier_matches,
        facets: parts.facets,
        aggregations: parts.aggregations,
        unreadable_kbs: Vec::new(),
        skipped_files: Vec::new(),
        filters_applied: tr.filters_applied,
        filters_dropped: tr.filters_dropped,
        truncated_by: tr.truncated_by,
        graph_truncated: parts.graph_truncated,
        body_truncated_by_model,
    }
}

pub(crate) struct TransparencyInputs<'a> {
    pub req: &'a QueryRequest,
    pub scope: &'a ReadScope,
    pub searched: &'a [String],
    pub has_text: bool,
    pub has_unembedded: bool,
    pub has_any_embedded: bool,
    pub reranked: bool,
    pub effective_min_score: Option<&'a str>,
    pub sort_spec: &'a SortSpec,
    pub total: usize,
    pub returned_hits: usize,
    pub suppress_hits: bool,
}

pub(crate) struct QueryTransparency {
    pub filters_applied: Vec<String>,
    pub filters_dropped: Vec<String>,
    pub truncated_by: Option<String>,
}

pub(crate) fn compute_query_transparency(inp: &TransparencyInputs<'_>) -> QueryTransparency {
    let req = inp.req;
    let mut applied = Vec::new();
    let mut dropped = Vec::new();

    collect_mode_and_rerank(inp, &mut applied, &mut dropped);
    collect_kb_filters(req, inp.scope, inp.searched, &mut applied, &mut dropped);
    collect_type_and_tag_filters(req, &mut applied);
    collect_structured_filters(req, &mut applied);

    if inp.suppress_hits && (req.include_fields || !req.fields.is_empty()) {
        dropped.push("fields (ignored: facets_only)".to_owned());
    }

    let truncated_by = if inp.suppress_hits && inp.total > 0 {
        Some("facets_only".to_owned())
    } else if !inp.suppress_hits && inp.total > req.offset.saturating_add(inp.returned_hits) {
        Some("limit".to_owned())
    } else if !inp.suppress_hits && req.offset > 0 && inp.total > inp.returned_hits {
        Some("offset".to_owned())
    } else {
        None
    };

    QueryTransparency {
        filters_applied: applied,
        filters_dropped: dropped,
        truncated_by,
    }
}

fn collect_mode_and_rerank(
    inp: &TransparencyInputs<'_>,
    applied: &mut Vec<String>,
    dropped: &mut Vec<String>,
) {
    let req = inp.req;
    if inp.has_text {
        applied.push(format!("mode={}", req.mode.as_str()));
        let degraded_no_embeddings =
            req.mode != SearchMode::Lexical && inp.has_unembedded && !inp.has_any_embedded;
        if degraded_no_embeddings {
            if inp.effective_min_score.is_some() {
                dropped.push("min_score (ignored: degraded to lexical)".to_owned());
            }
        } else if let Some(ms) = inp.effective_min_score {
            applied.push(ms.to_owned());
        } else if req.min_score.is_some() && req.mode == SearchMode::Lexical {
            dropped.push("min_score (ignored: lexical mode)".to_owned());
        }
        if req.mode != SearchMode::Lexical && inp.has_unembedded {
            if !inp.has_any_embedded {
                match req.mode {
                    SearchMode::Hybrid => {
                        dropped
                            .push("mode=hybrid (degraded to lexical: unembedded KBs)".to_owned());
                    }
                    SearchMode::Semantic => {
                        dropped.push("mode=semantic (degraded: unembedded KBs)".to_owned());
                    }
                    SearchMode::Lexical => {}
                }
            } else {
                dropped.push(format!(
                    "mode={} (partial: unembedded KBs)",
                    req.mode.as_str()
                ));
            }
        }
        if inp.reranked {
            applied.push("rerank=true".to_owned());
        } else if req.rerank {
            if !matches!(inp.sort_spec, SortSpec::ScoreDesc) {
                dropped.push("rerank (ignored: non-score sort)".to_owned());
            } else if req.offset >= 64 {
                dropped.push("rerank (ignored: offset >= 64)".to_owned());
            }
        }
    } else {
        if req.min_score.is_some() {
            dropped.push("min_score (ignored: no text query)".to_owned());
        }
        if req.mode != SearchMode::Lexical {
            dropped.push(format!(
                "mode={} (ignored: no query text)",
                req.mode.as_str()
            ));
        }
        if req.rerank {
            dropped.push("rerank (ignored: no query text)".to_owned());
        }
    }
}

fn collect_kb_filters(
    req: &QueryRequest,
    scope: &ReadScope,
    searched: &[String],
    applied: &mut Vec<String>,
    dropped: &mut Vec<String>,
) {
    let mut seen_kbs = Vec::new();
    for raw in &req.kbs {
        let kb = raw.trim();
        if kb.is_empty() || seen_kbs.contains(&kb) {
            continue;
        }
        seen_kbs.push(kb);
        if searched.iter().any(|s| s == kb) {
            applied.push(format!("kb={kb}"));
        } else if !scope.contains(kb) {
            dropped.push(format!("kb={kb} (not in scope)"));
        } else {
            dropped.push(format!("kb={kb} (excluded by exclude_kb)"));
        }
    }
    let mut seen_ex = Vec::new();
    for raw in &req.exclude_kbs {
        let kb = raw.trim();
        if kb.is_empty() || seen_ex.contains(&kb) {
            continue;
        }
        seen_ex.push(kb);
        if scope.contains(kb) {
            applied.push(format!("exclude_kb={kb}"));
        } else {
            dropped.push(format!("exclude_kb={kb} (not in scope)"));
        }
    }
}

fn collect_type_and_tag_filters(req: &QueryRequest, applied: &mut Vec<String>) {
    let mut pos_types = Vec::new();
    if let Some(t) = req
        .entry_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        pos_types.push(t);
    }
    for raw in &req.entry_types {
        let t = raw.trim();
        if !t.is_empty() && !pos_types.contains(&t) {
            pos_types.push(t);
        }
    }
    for t in pos_types {
        applied.push(format!("type={t}"));
    }

    let mut ex_types = Vec::new();
    for raw in &req.exclude_types {
        let t = raw.trim();
        if !t.is_empty() && !ex_types.contains(&t) {
            ex_types.push(t);
            applied.push(format!("exclude_type={t}"));
        }
    }

    let mut pos_tags = Vec::new();
    if let Some(t) = req.tag.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        pos_tags.push(t);
    }
    for raw in &req.tags {
        let t = raw.trim();
        if !t.is_empty() && !pos_tags.contains(&t) {
            pos_tags.push(t);
        }
    }
    for t in pos_tags {
        applied.push(format!("tag={t}"));
    }

    let mut ex_tags = Vec::new();
    for raw in &req.exclude_tags {
        let t = raw.trim();
        if !t.is_empty() && !ex_tags.contains(&t) {
            ex_tags.push(t);
            applied.push(format!("exclude_tag={t}"));
        }
    }
}

fn collect_structured_filters(req: &QueryRequest, applied: &mut Vec<String>) {
    for clause in &req.where_clauses {
        applied.push(format!(
            "where:{}{}{}",
            clause.target,
            clause.op.as_symbol(),
            clause.value
        ));
    }
    if let Some(ep) = req.epistemic_filter {
        applied.push(format!("epistemic={}", ep.as_str()));
    }
    if !req.meta_kinds.is_empty() {
        for raw in &req.meta_kinds {
            let k = raw.trim();
            if !k.is_empty() {
                applied.push(format!("has_meta={k}"));
            }
        }
    } else if req.has_meta {
        applied.push("has_meta=any".to_owned());
    }
    if let Some(s) = req
        .since
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        applied.push(format!("since={s}"));
    }
    if let Some(u) = req
        .until
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        applied.push(format!("until={u}"));
    }
    if let Some(g) = req
        .group_by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        applied.push(format!("group_by={g}"));
    }
    if let Some(s) = req.sort.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        applied.push(format!("sort={s}"));
    }
    if req.facets_only {
        applied.push("facets_only=true".to_owned());
    }
}

pub(crate) fn partition_scope_kbs(
    scope: &ReadScope,
    req_kbs: &[String],
    exclude_kbs: &[String],
) -> (Vec<String>, Vec<String>) {
    let scope_kbs = scope.kbs();
    let excluded: BTreeSet<&str> = exclude_kbs
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let searched: Vec<String> = if req_kbs.is_empty() {
        scope_kbs
            .iter()
            .filter(|kb| !excluded.contains(kb.as_str()))
            .cloned()
            .collect()
    } else {
        req_kbs
            .iter()
            .filter(|kb| scope.contains(kb) && !excluded.contains(kb.as_str()))
            .cloned()
            .collect()
    };
    let searched_set: BTreeSet<&str> = searched.iter().map(String::as_str).collect();
    let not_searched: Vec<String> = scope_kbs
        .iter()
        .filter(|kb| !searched_set.contains(kb.as_str()))
        .cloned()
        .collect();
    (searched, not_searched)
}

pub(crate) fn empty_query_outcome(
    library_name: &str,
    searched: Vec<String>,
    not_searched: Vec<String>,
    req: &QueryRequest,
    scope: &ReadScope,
    sort_spec: &SortSpec,
) -> QueryOutcome {
    let has_text = req.text.as_deref().is_some_and(|s| !s.trim().is_empty());
    let tr = compute_query_transparency(&TransparencyInputs {
        req,
        scope,
        searched: &searched,
        has_text,
        has_unembedded: false,
        has_any_embedded: false,
        reranked: false,
        effective_min_score: None,
        sort_spec,
        total: 0,
        returned_hits: 0,
        suppress_hits: req.facets_only,
    });
    QueryOutcome {
        library: library_name.to_owned(),
        match_verdict: MatchVerdict::None,
        match_basis: Vec::new(),
        searched,
        not_searched,
        total: 0,
        hits: Vec::new(),
        tag_matches: Vec::new(),
        identifier_matches: Vec::new(),
        facets: BTreeMap::new(),
        aggregations: BTreeMap::new(),
        unreadable_kbs: Vec::new(),
        skipped_files: Vec::new(),
        filters_applied: tr.filters_applied,
        filters_dropped: tr.filters_dropped,
        truncated_by: tr.truncated_by,
        graph_truncated: false,
        body_truncated_by_model: false,
    }
}
