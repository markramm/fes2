use crate::epistemic::compute_epistemic_summary;
use crate::fts_backend::fix_snippet_brackets;
use crate::query_protocol::ProtocolWherePlan;
use crate::query_semantic::load_semantic_snippet;
use crate::query_sort::CandidateRow;
use crate::schema_sql::SqliteIndex;
use crate::vec_chunker::DEFAULT_CHUNK_MAX_CHARS;
use crate::vec_store::SemanticEntryHit;
use fes2_model::{EntryHit, EpistemicState, FesError, QueryRequest, ReadScope, SearchMode};
use rusqlite::params;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub(crate) struct HydrateOpts<'a> {
    pub sem_hits: &'a HashMap<i64, SemanticEntryHit>,
    pub check_model_truncation: bool,
}

pub(crate) fn build_match_basis(
    req: &QueryRequest,
    plain_clauses: &[fes2_model::WhereClause],
    protocol_plan: &ProtocolWherePlan,
    reranked: bool,
) -> Vec<String> {
    let mut match_basis = Vec::new();
    if req.text.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        match req.mode {
            SearchMode::Lexical => match_basis.push("fts5_bm25".to_owned()),
            SearchMode::Semantic => match_basis.push("semantic_cosine".to_owned()),
            SearchMode::Hybrid => {
                match_basis.push("fts5_bm25".to_owned());
                match_basis.push("semantic_cosine".to_owned());
                match_basis.push("rrf_fusion".to_owned());
            }
        }
        if reranked {
            match_basis.push("cross_encoder_rerank".to_owned());
        }
    }
    if req.entry_type.is_some()
        || !req.entry_types.is_empty()
        || !req.exclude_types.is_empty()
        || req.tag.is_some()
        || !req.tags.is_empty()
        || !req.exclude_tags.is_empty()
        || req.since.is_some()
        || req.until.is_some()
        || !plain_clauses.is_empty()
        || req.epistemic_filter.is_some()
        || req.has_meta
        || !req.meta_kinds.is_empty()
    {
        match_basis.push("structured_facets".to_owned());
    }
    if protocol_plan.has_protocol_groups() {
        match_basis.push("protocol_projections".to_owned());
    }
    if protocol_plan.has_graph_predicates() {
        match_basis.push("graph_traversal".to_owned());
    }
    match_basis
}

pub(crate) fn materialize_paged_hits(
    index: &SqliteIndex,
    scope: &ReadScope,
    filtered: Vec<(CandidateRow, Option<EpistemicState>)>,
    req: &QueryRequest,
    opts: &HydrateOpts<'_>,
) -> Result<Vec<EntryHit>, FesError> {
    if req.facets_only {
        return Ok(Vec::new());
    }
    let page: Vec<_> = filtered
        .into_iter()
        .skip(req.offset)
        .take(req.limit.max(1))
        .collect();
    materialize_hits_slice(index, scope, page, req, opts)
}

pub(crate) fn materialize_hits_slice(
    index: &SqliteIndex,
    scope: &ReadScope,
    page: Vec<(CandidateRow, Option<EpistemicState>)>,
    req: &QueryRequest,
    opts: &HydrateOpts<'_>,
) -> Result<Vec<EntryHit>, FesError> {
    let want_fields = req.include_fields || !req.fields.is_empty();
    let requested_keys: BTreeSet<&str> = req.fields.iter().map(|s| s.trim()).collect();
    let mut paged_hits = Vec::with_capacity(page.len());
    for (cand, ep_opt) in page {
        let ep_state = match ep_opt {
            Some(s) => s,
            None => compute_epistemic_summary(index, &cand.kb, &cand.id, scope)?.state,
        };
        let sem_hit = opts.sem_hits.get(&cand.entry_rowid);
        let (fields, snippet) =
            load_paged_fields_and_snippet(index, &cand, want_fields, &requested_keys, sem_hit)?;
        let body_truncated_by_model = if opts.check_model_truncation {
            is_hit_body_truncated_by_model(index, &cand, sem_hit)
        } else {
            false
        };
        let entry_ref = format!("{}:{}", cand.kb, cand.id);
        paged_hits.push(EntryHit {
            entry_ref,
            kb: cand.kb,
            id: cand.id,
            title: cand.title,
            entry_type: cand.entry_type,
            path: cand.rel_path,
            content_hash: cand.content_hash,
            summary: cand.summary,
            epistemic_state: ep_state,
            score: cand.score,
            snippet,
            fields,
            meta_fields: None,
            body_truncated_by_model,
        });
    }
    Ok(paged_hits)
}

fn is_hit_body_truncated_by_model(
    index: &SqliteIndex,
    cand: &CandidateRow,
    sem_hit: Option<&SemanticEntryHit>,
) -> bool {
    if sem_hit.is_some_and(|h| h.chunk_count > 1) {
        return true;
    }
    let body_text: String = index
        .connection()
        .query_row(
            "SELECT body_text FROM idx_fts WHERE rowid = ?1",
            params![cand.entry_rowid],
            |r| r.get(0),
        )
        .unwrap_or_default();
    let header_chars = match cand.summary.as_deref() {
        Some(s) if !s.trim().is_empty() => {
            format!("[{}/{}] {} — {}\n", cand.kb, cand.entry_type, cand.title, s)
                .chars()
                .count()
        }
        _ => format!("[{}/{}] {}\n", cand.kb, cand.entry_type, cand.title)
            .chars()
            .count(),
    };
    let body_budget = DEFAULT_CHUNK_MAX_CHARS
        .saturating_sub(header_chars)
        .max(200);
    body_text.trim().chars().count() > body_budget
}

fn load_paged_fields_and_snippet(
    index: &SqliteIndex,
    cand: &CandidateRow,
    want_fields: bool,
    requested_keys: &BTreeSet<&str>,
    sem_hit: Option<&SemanticEntryHit>,
) -> Result<(BTreeMap<String, serde_json::Value>, Option<String>), FesError> {
    let conn = index.connection();
    let entry_rowid = cand.entry_rowid;
    let fields = if want_fields {
        let fields_json: String = conn
            .query_row(
                "SELECT fields_json FROM idx_entry WHERE entry_rowid = ?1",
                params![entry_rowid],
                |r| r.get(0),
            )
            .unwrap_or_else(|_| "{}".to_owned());
        let mut parsed: BTreeMap<String, serde_json::Value> =
            serde_json::from_str(&fields_json).unwrap_or_default();
        if !requested_keys.is_empty() {
            parsed.retain(|k, _| requested_keys.contains(k.as_str()));
        }
        parsed
    } else {
        BTreeMap::new()
    };

    let fts_snippet = cand.fts_expr.as_deref().filter(|e| !e.is_empty()).and_then(|expr| {
        conn.query_row(
            "SELECT snippet(idx_fts, 5, '[', ']', ' ... ', 18) FROM idx_fts WHERE idx_fts MATCH ?1 AND rowid = ?2",
            params![expr, entry_rowid],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .map(|s| fix_snippet_brackets(&s))
    });
    let snippet = fts_snippet
        .or_else(|| load_semantic_snippet(index, entry_rowid, sem_hit))
        .or_else(|| {
            if sem_hit.is_some() {
                cand.summary.clone()
            } else {
                None
            }
        });
    Ok((fields, snippet))
}
