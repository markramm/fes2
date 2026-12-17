use crate::epistemic::compute_epistemic_summary;
use crate::fts_backend::fix_snippet_brackets;
use crate::query::LexicalCandidate;
use crate::query_protocol::ProtocolWherePlan;
use crate::query_semantic::load_semantic_snippet;
use crate::query_sort::CandidateRow;
use crate::schema_sql::SqliteIndex;
use crate::vec_store::SemanticEntryHit;
use fes2_model::{
    EntryHit, EpistemicState, ErrorCode, FesError, QueryRequest, ReadScope, SearchMode,
};
use rusqlite::params;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub(crate) fn hydrate_lexical_candidates(
    index: &SqliteIndex,
    candidates: Vec<LexicalCandidate>,
    searched_set: &BTreeSet<&str>,
) -> Result<Vec<CandidateRow>, FesError> {
    let conn = index.connection();
    let mut stmt = conn
        .prepare_cached(
            "SELECT kb, id, title, entry_type, rel_path, content_hash, summary, mtime_ns
             FROM idx_entry WHERE entry_rowid = ?1",
        )
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
    let mut out = Vec::with_capacity(candidates.len());
    for lc in candidates {
        let Ok((kb, id, title, entry_type, rel_path, content_hash, summary, mtime_ns)) = stmt
            .query_row(params![lc.entry_rowid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, i64>(7)?,
                ))
            })
        else {
            continue;
        };
        if !searched_set.contains(kb.as_str()) {
            continue;
        }
        out.push(CandidateRow {
            entry_rowid: lc.entry_rowid,
            kb,
            id,
            title,
            entry_type,
            rel_path,
            content_hash,
            summary,
            mtime_ns,
            score: Some(lc.score),
            fts_expr: Some(lc.fts_expr),
        });
    }
    Ok(out)
}

pub(crate) fn run_all_entries_sql(
    index: &SqliteIndex,
    searched_kbs: &[String],
    searched_set: &BTreeSet<&str>,
) -> Result<Vec<CandidateRow>, FesError> {
    let conn = index.connection();
    let single_kb = (searched_kbs.len() == 1).then(|| searched_kbs[0].as_str());
    let sql = if single_kb.is_some() {
        "SELECT entry_rowid, kb, id, title, entry_type, rel_path, content_hash, summary, mtime_ns
         FROM idx_entry WHERE kb = ?1 ORDER BY kb ASC, id ASC"
    } else {
        "SELECT entry_rowid, kb, id, title, entry_type, rel_path, content_hash, summary, mtime_ns
         FROM idx_entry ORDER BY kb ASC, id ASC"
    };
    let mut stmt = conn
        .prepare(sql)
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
    let row_mapper = |r: &rusqlite::Row<'_>| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, Option<String>>(7)?,
            r.get::<_, i64>(8)?,
        ))
    };
    let raw_rows: Vec<_> = if let Some(kb_only) = single_kb {
        stmt.query_map(params![kb_only], row_mapper)
            .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?
    } else {
        stmt.query_map([], row_mapper)
            .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?
    };

    let mut out = Vec::with_capacity(raw_rows.len());
    for (entry_rowid, kb, id, title, etype, rel_path, content_hash, summary, mtime_ns) in raw_rows {
        if single_kb.is_none() && !searched_set.contains(kb.as_str()) {
            continue;
        }
        out.push(CandidateRow {
            entry_rowid,
            kb,
            id,
            title,
            entry_type: etype,
            rel_path,
            content_hash,
            summary,
            mtime_ns,
            score: None,
            fts_expr: None,
        });
    }
    Ok(out)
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
        || req.tag.is_some()
        || !req.tags.is_empty()
        || req.since.is_some()
        || req.until.is_some()
        || !plain_clauses.is_empty()
        || req.epistemic_filter.is_some()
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
    sem_hits: &HashMap<i64, SemanticEntryHit>,
) -> Result<Vec<EntryHit>, FesError> {
    let want_fields = req.include_fields || !req.fields.is_empty();
    let requested_keys: BTreeSet<&str> = req.fields.iter().map(|s| s.trim()).collect();
    let mut paged_hits = Vec::new();
    for (cand, ep_opt) in filtered.into_iter().skip(req.offset).take(req.limit.max(1)) {
        let ep_state = match ep_opt {
            Some(s) => s,
            None => compute_epistemic_summary(index, &cand.kb, &cand.id, scope)?.state,
        };
        let (fields, snippet) = load_paged_fields_and_snippet(
            index,
            &cand,
            want_fields,
            &requested_keys,
            sem_hits.get(&cand.entry_rowid),
        )?;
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
        });
    }
    Ok(paged_hits)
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
