//! Turns one page of filtered candidates into `EntryHit`s: loads each hit's snippet, requested
//! fields and epistemic state. Also names the `match_basis` reported for the query.

use crate::epistemic::batch::batch_resolve_epistemic_states;
use crate::fts_backend::fix_snippet_brackets;
use crate::query::protocol::ProtocolWherePlan;
use crate::query::semantic::load_semantic_snippet;
use crate::query::sort::CandidateRow;
use crate::schema::sql::SqliteIndex;
use crate::sync::entry::sql_err;
use crate::vector::chunker::DEFAULT_CHUNK_MAX_CHARS;
use crate::vector::store::SemanticEntryHit;
use fes2_model::{
    EntryHit, EntryKey, EpistemicState, FesError, QueryRequest, ReadScope, SearchMode,
};
use rusqlite::{params, params_from_iter, types::Value as SqlValue};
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
    if page.is_empty() {
        return Ok(Vec::new());
    }
    let want_fields = req.include_fields || !req.fields.is_empty();
    let requested_keys: BTreeSet<&str> = req.fields.iter().map(|s| s.trim()).collect();
    let missing_ep_keys: Vec<EntryKey> = page
        .iter()
        .filter(|(_, ep_opt)| ep_opt.is_none())
        .map(|(cand, _)| EntryKey::new(cand.kb.clone(), cand.id.clone()))
        .collect();
    let batched_ep = batch_resolve_epistemic_states(index, &missing_ep_keys, scope)?;
    let batched_fields = if want_fields {
        batch_load_fields_json(index, &page)?
    } else {
        HashMap::new()
    };

    let mut paged_hits = Vec::with_capacity(page.len());
    for (cand, ep_opt) in page {
        let ep_state = ep_opt.unwrap_or_else(|| {
            batched_ep
                .get(&EntryKey::new(cand.kb.clone(), cand.id.clone()))
                .copied()
                .unwrap_or(EpistemicState::Unverified)
        });
        let sem_hit = opts.sem_hits.get(&cand.entry_rowid);
        let fields = if want_fields {
            parse_filtered_fields(
                batched_fields.get(&cand.entry_rowid).map(String::as_str),
                &requested_keys,
            )
        } else {
            BTreeMap::new()
        };
        let snippet = load_paged_snippet(index, &cand, sem_hit);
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

fn batch_load_fields_json(
    index: &SqliteIndex,
    page: &[(CandidateRow, Option<EpistemicState>)],
) -> Result<HashMap<i64, String>, FesError> {
    let conn = index.connection();
    let mut out = HashMap::with_capacity(page.len());
    for chunk in page.chunks(400) {
        let ph = vec!["?"; chunk.len()].join(", ");
        let sql =
            format!("SELECT entry_rowid, fields_json FROM idx_entry WHERE entry_rowid IN ({ph})");
        let args: Vec<SqlValue> = chunk
            .iter()
            .map(|(c, _)| SqlValue::Integer(c.entry_rowid))
            .collect();
        let mut stmt = conn.prepare(&sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params_from_iter(args), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(sql_err)?;
        for item in rows {
            let (rowid, raw) = item.map_err(sql_err)?;
            out.insert(rowid, raw);
        }
    }
    Ok(out)
}

fn parse_filtered_fields(
    fields_json: Option<&str>,
    requested_keys: &BTreeSet<&str>,
) -> BTreeMap<String, serde_json::Value> {
    let mut parsed: BTreeMap<String, serde_json::Value> = fields_json
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();
    if !requested_keys.is_empty() {
        parsed.retain(|k, _| requested_keys.contains(k.as_str()));
    }
    parsed
}

fn load_paged_snippet(
    index: &SqliteIndex,
    cand: &CandidateRow,
    sem_hit: Option<&SemanticEntryHit>,
) -> Option<String> {
    let conn = index.connection();
    let entry_rowid = cand.entry_rowid;
    let fts_snippet = cand.fts_expr.as_deref().filter(|e| !e.is_empty()).and_then(|expr| {
        conn.query_row(
            "SELECT snippet(idx_fts, 5, '[', ']', ' ... ', 18) FROM idx_fts WHERE idx_fts MATCH ?1 AND rowid = ?2",
            params![expr, entry_rowid],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .map(|s| fix_snippet_brackets(&s))
    });
    fts_snippet
        .or_else(|| load_semantic_snippet(index, entry_rowid, sem_hit))
        .or_else(|| {
            if sem_hit.is_some() {
                cand.summary.clone()
            } else {
                None
            }
        })
}
