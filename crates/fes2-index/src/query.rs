use crate::epistemic::compute_epistemic_summary;
use crate::fts_backend::fix_snippet_brackets;
pub use crate::fts_backend::FtsSearchBackend;
use crate::query_facets::{
    extract_facet_values, finalize_facets, load_custom_facet_map, parse_sort_spec,
    passes_structural_filters, rescue_tag_and_id_matches, sort_filtered_candidates, CandidateRow,
};
use crate::query_protocol::{
    entry_matches_protocol_plan, partition_where_clauses, ProtocolWherePlan,
};
use crate::query_protocol_agg::compute_quantity_aggregations;
use crate::query_where::{compile_where_clauses, CompiledWhere};
use crate::schema_sql::SqliteIndex;
use fes2_model::{
    EntryHit, EpistemicState, ErrorCode, FesError, MatchVerdict, QueryOutcome, QueryRequest,
    ReadScope,
};
use rusqlite::params;
use std::collections::{BTreeMap, BTreeSet};

/// Ranked lexical candidate emitted by a `SearchBackend` leg (ADR-0004 §1).
#[derive(Debug, Clone)]
pub struct LexicalCandidate {
    pub entry_rowid: i64,
    pub score: f64,
    pub fts_expr: String,
}

#[derive(Debug, Clone, Default)]
pub struct LexicalSearchResult {
    pub candidates: Vec<LexicalCandidate>,
    pub relaxed_or: bool,
}

/// Pluggable ranked retrieval leg (ADR-0004 §1); structural filtering, facets, and epistemic checks
/// stay unified inside `QueryPlanner`.
pub trait SearchBackend {
    fn search_lexical(
        &self,
        index: &SqliteIndex,
        searched_kbs: &[String],
        query_text: &str,
    ) -> Result<LexicalSearchResult, FesError>;
}

/// Unified relational + epistemic + facet query planner over any `SearchBackend` leg (ADR-0004).
#[derive(Debug, Clone, Copy)]
pub struct QueryPlanner<B: SearchBackend = FtsSearchBackend> {
    backend: B,
}

impl Default for QueryPlanner<FtsSearchBackend> {
    fn default() -> Self {
        Self::new(FtsSearchBackend)
    }
}

impl<B: SearchBackend> QueryPlanner<B> {
    pub fn new(backend: B) -> Self {
        Self { backend }
    }

    pub fn execute_query(
        &self,
        index: &SqliteIndex,
        library_name: &str,
        scope: &ReadScope,
        req: &QueryRequest,
    ) -> Result<QueryOutcome, FesError> {
        let sort_spec = parse_sort_spec(req.sort.as_deref())?;
        let (searched, not_searched) = partition_scope_kbs(scope, &req.kbs);
        if searched.is_empty() {
            return Ok(empty_query_outcome(library_name, searched, not_searched));
        }

        let searched_scope = ReadScope::from_kbs(searched.iter().cloned());
        let (plain_clauses, protocol_plan) =
            partition_where_clauses(&req.where_clauses, index, &searched_scope)?;
        let compiled_where = compile_where_clauses(&plain_clauses)?;

        let (candidates, used_relaxed_or) =
            fetch_candidates(&self.backend, index, &searched, req.text.as_deref())?;
        let (mut filtered, facet_counts) = filter_and_tally_facets(
            index,
            &searched,
            req,
            &compiled_where,
            &protocol_plan,
            candidates,
        )?;

        let total = filtered.len();
        sort_filtered_candidates(index, &searched, &protocol_plan, sort_spec, &mut filtered)?;
        let aggregations = compute_quantity_aggregations(index, &filtered, &protocol_plan)?;
        let (tag_matches, identifier_matches) = if let Some(qtext) = req.text.as_deref() {
            rescue_tag_and_id_matches(index, &searched, qtext)?
        } else {
            (Vec::new(), Vec::new())
        };

        let match_verdict = classify_match_verdict(req.text.as_deref(), total, used_relaxed_or);
        let match_basis = build_match_basis(req, &plain_clauses, &protocol_plan);
        let paged_hits = materialize_paged_hits(index, filtered, req)?;
        let facets = finalize_facets(req.group_by.as_deref(), facet_counts);

        Ok(QueryOutcome {
            library: library_name.to_owned(),
            match_verdict,
            match_basis,
            searched,
            not_searched,
            total,
            hits: paged_hits,
            tag_matches,
            identifier_matches,
            facets,
            aggregations,
            unreadable_kbs: Vec::new(),
        })
    }
}

fn partition_scope_kbs(scope: &ReadScope, req_kbs: &[String]) -> (Vec<String>, Vec<String>) {
    let scope_kbs = scope.kbs();
    let searched: Vec<String> = if req_kbs.is_empty() {
        scope_kbs.clone()
    } else {
        req_kbs
            .iter()
            .filter(|kb| scope.contains(kb))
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

fn empty_query_outcome(
    library_name: &str,
    searched: Vec<String>,
    not_searched: Vec<String>,
) -> QueryOutcome {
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
    }
}

type FilteredAndFacets = (
    Vec<(CandidateRow, Option<EpistemicState>)>,
    BTreeMap<String, usize>,
);

fn filter_and_tally_facets(
    index: &SqliteIndex,
    searched: &[String],
    req: &QueryRequest,
    compiled_where: &[CompiledWhere],
    protocol_plan: &ProtocolWherePlan,
    candidates: Vec<CandidateRow>,
) -> Result<FilteredAndFacets, FesError> {
    let needs_all_epistemic = req.epistemic_filter.is_some()
        || matches!(
            req.group_by.as_deref(),
            Some("epistemic" | "epistemic_state")
        );
    let facet_lookup = match req.group_by.as_deref() {
        Some(field)
            if !matches!(
                field,
                "kb" | "type" | "entry_type" | "epistemic" | "epistemic_state"
            ) =>
        {
            Some(load_custom_facet_map(index, searched, field)?)
        }
        _ => None,
    };

    let mut filtered = Vec::new();
    let mut facet_counts = BTreeMap::new();
    for cand in candidates {
        if !passes_structural_filters(index, &cand, req, compiled_where)? {
            continue;
        }
        if !protocol_plan.is_empty() && !entry_matches_protocol_plan(index, &cand, protocol_plan)? {
            continue;
        }
        let ep_opt = if needs_all_epistemic {
            let ep = compute_epistemic_summary(index, &cand.kb, &cand.id)?.state;
            if let Some(expected_ep) = req.epistemic_filter {
                if ep != expected_ep {
                    continue;
                }
            }
            Some(ep)
        } else {
            None
        };
        if let Some(group_field) = &req.group_by {
            let state_for_facet = ep_opt.unwrap_or(EpistemicState::Unverified);
            for bucket_val in
                extract_facet_values(&cand, state_for_facet, group_field, facet_lookup.as_ref())
            {
                *facet_counts.entry(bucket_val).or_insert(0) += 1;
            }
        }
        filtered.push((cand, ep_opt));
    }
    Ok((filtered, facet_counts))
}

fn fetch_candidates<B: SearchBackend>(
    backend: &B,
    index: &SqliteIndex,
    searched_kbs: &[String],
    query_text: Option<&str>,
) -> Result<(Vec<CandidateRow>, bool), FesError> {
    let searched_set: BTreeSet<&str> = searched_kbs.iter().map(String::as_str).collect();
    if let Some(qraw) = query_text.filter(|s| !s.trim().is_empty()) {
        let lex = backend.search_lexical(index, searched_kbs, qraw)?;
        let rows = hydrate_lexical_candidates(index, lex.candidates, &searched_set)?;
        Ok((rows, lex.relaxed_or))
    } else {
        Ok((
            run_all_entries_sql(index, searched_kbs, &searched_set)?,
            false,
        ))
    }
}

fn hydrate_lexical_candidates(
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

fn build_match_basis(
    req: &QueryRequest,
    plain_clauses: &[fes2_model::WhereClause],
    protocol_plan: &ProtocolWherePlan,
) -> Vec<String> {
    let mut match_basis = Vec::new();
    if req.text.is_some() {
        match_basis.push("fts5_bm25".to_owned());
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

fn materialize_paged_hits(
    index: &SqliteIndex,
    filtered: Vec<(CandidateRow, Option<EpistemicState>)>,
    req: &QueryRequest,
) -> Result<Vec<EntryHit>, FesError> {
    let want_fields = req.include_fields || !req.fields.is_empty();
    let requested_keys: BTreeSet<&str> = req.fields.iter().map(|s| s.trim()).collect();
    let mut paged_hits = Vec::new();
    for (cand, ep_opt) in filtered.into_iter().skip(req.offset).take(req.limit.max(1)) {
        let ep_state = match ep_opt {
            Some(s) => s,
            None => compute_epistemic_summary(index, &cand.kb, &cand.id)?.state,
        };
        let (fields, snippet) = load_paged_fields_and_snippet(
            index,
            cand.entry_rowid,
            cand.fts_expr.as_deref(),
            want_fields,
            &requested_keys,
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
    entry_rowid: i64,
    fts_expr: Option<&str>,
    want_fields: bool,
    requested_keys: &BTreeSet<&str>,
) -> Result<(BTreeMap<String, serde_json::Value>, Option<String>), FesError> {
    let conn = index.connection();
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

    let snippet = if let Some(expr) = fts_expr {
        conn.query_row(
            "SELECT snippet(idx_fts, 5, '[', ']', ' ... ', 18) FROM idx_fts WHERE idx_fts MATCH ?1 AND rowid = ?2",
            params![expr, entry_rowid],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .map(|s| fix_snippet_brackets(&s))
    } else {
        None
    };
    Ok((fields, snippet))
}

fn run_all_entries_sql(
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

fn classify_match_verdict(
    qtext: Option<&str>,
    total: usize,
    used_relaxed_or: bool,
) -> MatchVerdict {
    if total == 0 {
        return MatchVerdict::None;
    }
    if qtext.filter(|s| !s.trim().is_empty()).is_none() {
        return MatchVerdict::Filtered;
    }
    if used_relaxed_or {
        MatchVerdict::Weak
    } else {
        MatchVerdict::Strong
    }
}

#[cfg(test)]
mod tests {
    use super::QueryPlanner;
    use crate::schema_sql::SqliteIndex;
    use crate::sync::KbDiskSource;
    use fes2_model::{render_init_kb_yaml, InitTemplate, KbSchema, MatchVerdict, QueryRequest};
    use fes2_patch::{create_entry_markdown, NewEntrySpec};
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    #[test]
    fn small_kb_exact_and_match_returns_strong_and_relaxed_or_returns_weak() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        let kb_yaml = render_init_kb_yaml("tiny", InitTemplate::Notes);
        std::fs::write(root.join("kb.yaml"), &kb_yaml).unwrap();
        let schema = KbSchema::parse_yaml(&kb_yaml).unwrap();
        let empty = BTreeMap::new();
        std::fs::write(
            root.join("alpha.md"),
            create_entry_markdown(&NewEntrySpec {
                id: "alpha",
                title: "Alpha note",
                entry_type: "note",
                summary: None,
                tags: &[],
                fields: &empty,
                body: "Contains cobalt catalyst observation.",
            }),
        )
        .unwrap();
        std::fs::write(
            root.join("beta.md"),
            create_entry_markdown(&NewEntrySpec {
                id: "beta",
                title: "Beta note",
                entry_type: "note",
                summary: None,
                tags: &[],
                fields: &empty,
                body: "Contains nickel solvent control.",
            }),
        )
        .unwrap();

        let mut idx = SqliteIndex::open_in_memory().unwrap();
        idx.sync_kb(&KbDiskSource {
            kb_name: "tiny",
            root_dir: root,
            schema: &schema,
            schema_raw: &kb_yaml,
        })
        .unwrap();

        let planner = QueryPlanner::default();
        let scope = fes2_model::ReadScope::from_kbs(["tiny"]);
        let and_out = planner
            .execute_query(
                &idx,
                "tiny-lib",
                &scope,
                &QueryRequest {
                    kbs: vec!["tiny".into()],
                    text: Some("cobalt catalyst".into()),
                    limit: 10,
                    ..QueryRequest::default()
                },
            )
            .unwrap();
        assert_eq!(and_out.match_verdict, MatchVerdict::Strong);
        assert_eq!(and_out.total, 1);

        let or_out = planner
            .execute_query(
                &idx,
                "tiny-lib",
                &scope,
                &QueryRequest {
                    kbs: vec!["tiny".into()],
                    text: Some("cobalt unicorn".into()),
                    limit: 10,
                    ..QueryRequest::default()
                },
            )
            .unwrap();
        assert_eq!(or_out.match_verdict, MatchVerdict::Weak);
        assert_eq!(or_out.total, 1);
    }
}
