use crate::epistemic::compute_epistemic_summary;
use crate::query_facets::{
    extract_facet_values, finalize_facets, load_custom_facet_map, passes_structural_filters,
    rescue_tag_and_id_matches, CandidateRow,
};
use crate::schema_sql::SqliteIndex;
use fes2_model::{EntryHit, ErrorCode, FesError, MatchVerdict, QueryOutcome, QueryRequest};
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

/// Milestone 1 bundled SQLite `FTS5` BM25 lexical retrieval leg.
#[derive(Debug, Default, Clone, Copy)]
pub struct FtsSearchBackend;

impl SearchBackend for FtsSearchBackend {
    fn search_lexical(
        &self,
        index: &SqliteIndex,
        searched_kbs: &[String],
        query_text: &str,
    ) -> Result<LexicalSearchResult, FesError> {
        let searched_set: BTreeSet<&str> = searched_kbs.iter().map(String::as_str).collect();
        let Some(and_expr) = sanitize_fts5_query(query_text) else {
            return Ok(LexicalSearchResult::default());
        };
        let rows = run_fts_sql(index, &and_expr, searched_kbs, &searched_set, false)?;
        if !rows.is_empty() {
            return Ok(LexicalSearchResult {
                candidates: rows,
                relaxed_or: false,
            });
        }
        if let Some(or_expr) = sanitize_fts5_or_query(query_text) {
            let relaxed_rows = run_fts_sql(index, &or_expr, searched_kbs, &searched_set, true)?;
            return Ok(LexicalSearchResult {
                candidates: relaxed_rows,
                relaxed_or: true,
            });
        }
        Ok(LexicalSearchResult::default())
    }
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
        all_library_kbs: &[String],
        req: &QueryRequest,
    ) -> Result<QueryOutcome, FesError> {
        let searched: Vec<String> = if req.kbs.is_empty() {
            all_library_kbs.to_vec()
        } else {
            req.kbs.clone()
        };
        let searched_set: BTreeSet<&str> = searched.iter().map(String::as_str).collect();
        let not_searched: Vec<String> = all_library_kbs
            .iter()
            .filter(|kb| !searched_set.contains(kb.as_str()))
            .cloned()
            .collect();

        let (candidates, used_relaxed_or) =
            fetch_candidates(&self.backend, index, &searched, req.text.as_deref())?;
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
                Some(load_custom_facet_map(index, &searched, field)?)
            }
            _ => None,
        };

        let mut filtered: Vec<(CandidateRow, Option<fes2_model::EpistemicState>)> = Vec::new();
        let mut facet_counts: BTreeMap<String, usize> = BTreeMap::new();

        for cand in candidates {
            if !passes_structural_filters(index, &cand, req)? {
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
                let state_for_facet = ep_opt.unwrap_or(fes2_model::EpistemicState::Unverified);
                for bucket_val in
                    extract_facet_values(&cand, state_for_facet, group_field, facet_lookup.as_ref())
                {
                    *facet_counts.entry(bucket_val).or_insert(0) += 1;
                }
            }
            filtered.push((cand, ep_opt));
        }

        let total = filtered.len();
        let (tag_matches, identifier_matches) = if let Some(qtext) = req.text.as_deref() {
            rescue_tag_and_id_matches(index, &searched, qtext)?
        } else {
            (Vec::new(), Vec::new())
        };

        let match_verdict = classify_match_verdict(req.text.as_deref(), total, used_relaxed_or);
        let match_basis = build_match_basis(req);
        let paged_hits = materialize_paged_hits(index, filtered, req.offset, req.limit)?;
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
        })
    }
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
            "SELECT kb, id, title, entry_type, rel_path, content_hash, summary
             FROM idx_entry WHERE entry_rowid = ?1",
        )
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
    let mut out = Vec::with_capacity(candidates.len());
    for lc in candidates {
        let Ok((kb, id, title, entry_type, rel_path, content_hash, summary)) =
            stmt.query_row(params![lc.entry_rowid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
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
            score: Some(lc.score),
            fts_expr: Some(lc.fts_expr),
        });
    }
    Ok(out)
}

fn build_match_basis(req: &QueryRequest) -> Vec<String> {
    let mut match_basis = Vec::new();
    if req.text.is_some() {
        match_basis.push("fts5_bm25".to_owned());
    }
    if req.entry_type.is_some()
        || req.tag.is_some()
        || !req.where_clauses.is_empty()
        || req.epistemic_filter.is_some()
    {
        match_basis.push("structured_facets".to_owned());
    }
    match_basis
}

fn materialize_paged_hits(
    index: &SqliteIndex,
    filtered: Vec<(CandidateRow, Option<fes2_model::EpistemicState>)>,
    offset: usize,
    limit: usize,
) -> Result<Vec<EntryHit>, FesError> {
    let mut paged_hits = Vec::new();
    for (cand, ep_opt) in filtered.into_iter().skip(offset).take(limit.max(1)) {
        let ep_state = match ep_opt {
            Some(s) => s,
            None => compute_epistemic_summary(index, &cand.kb, &cand.id)?.state,
        };
        let (fields, snippet) =
            load_paged_fields_and_snippet(index, cand.entry_rowid, cand.fts_expr.as_deref())?;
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
) -> Result<(BTreeMap<String, serde_json::Value>, Option<String>), FesError> {
    let conn = index.connection();
    let fields_json: String = conn
        .query_row(
            "SELECT fields_json FROM idx_entry WHERE entry_rowid = ?1",
            params![entry_rowid],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| "{}".to_owned());
    let fields = serde_json::from_str(&fields_json).unwrap_or_default();
    let snippet = if let Some(expr) = fts_expr {
        conn.query_row(
            "SELECT snippet(idx_fts, 5, '[', ']', ' ... ', 18) FROM idx_fts WHERE idx_fts MATCH ?1 AND rowid = ?2",
            params![expr, entry_rowid],
            |r| r.get::<_, String>(0),
        )
        .ok()
    } else {
        None
    };
    Ok((fields, snippet))
}

fn sanitize_fts5_query(raw: &str) -> Option<String> {
    let tokens: Vec<String> = raw
        .split_whitespace()
        .map(|tok| tok.replace('"', ""))
        .filter(|tok| !tok.is_empty())
        .map(|tok| format!("\"{tok}\""))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" "))
    }
}

fn sanitize_fts5_or_query(raw: &str) -> Option<String> {
    let tokens: Vec<String> = raw
        .split_whitespace()
        .map(|tok| tok.replace('"', ""))
        .filter(|tok| !tok.is_empty())
        .map(|tok| format!("\"{tok}\""))
        .collect();
    if tokens.len() <= 1 {
        None
    } else {
        Some(tokens.join(" OR "))
    }
}

fn run_fts_sql(
    index: &SqliteIndex,
    fts_expr: &str,
    searched_kbs: &[String],
    searched_set: &BTreeSet<&str>,
    is_relaxed_or: bool,
) -> Result<Vec<LexicalCandidate>, FesError> {
    let conn = index.connection();
    let single_kb = (searched_kbs.len() == 1).then(|| searched_kbs[0].as_str());
    let sql = if single_kb.is_some() {
        "SELECT e.entry_rowid, e.kb, (-bm25(idx_fts, 5.0, 4.0, 2.0, 3.0, 1.0)) AS rank_score
         FROM idx_fts
         JOIN idx_entry e ON e.entry_rowid = idx_fts.rowid
         WHERE idx_fts MATCH ?1 AND e.kb = ?2
         ORDER BY rank_score DESC, e.kb ASC, e.id ASC"
    } else {
        "SELECT e.entry_rowid, e.kb, (-bm25(idx_fts, 5.0, 4.0, 2.0, 3.0, 1.0)) AS rank_score
         FROM idx_fts
         JOIN idx_entry e ON e.entry_rowid = idx_fts.rowid
         WHERE idx_fts MATCH ?1
         ORDER BY rank_score DESC, e.kb ASC, e.id ASC"
    };
    let mut stmt = conn
        .prepare(sql)
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;

    let row_mapper = |r: &rusqlite::Row<'_>| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, f64>(2)?,
        ))
    };

    let raw_rows: Vec<_> = if let Some(kb_only) = single_kb {
        stmt.query_map(params![fts_expr, kb_only], row_mapper)
            .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?
    } else {
        stmt.query_map(params![fts_expr], row_mapper)
            .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?
    };

    let mut out = Vec::with_capacity(raw_rows.len());
    for (entry_rowid, kb, raw_score) in raw_rows {
        if single_kb.is_none() && !searched_set.contains(kb.as_str()) {
            continue;
        }
        let score = if is_relaxed_or {
            raw_score * 0.35
        } else {
            raw_score
        };
        out.push(LexicalCandidate {
            entry_rowid,
            score,
            fts_expr: fts_expr.to_owned(),
        });
    }
    Ok(out)
}

fn run_all_entries_sql(
    index: &SqliteIndex,
    searched_kbs: &[String],
    searched_set: &BTreeSet<&str>,
) -> Result<Vec<CandidateRow>, FesError> {
    let conn = index.connection();
    let single_kb = (searched_kbs.len() == 1).then(|| searched_kbs[0].as_str());
    let sql = if single_kb.is_some() {
        "SELECT entry_rowid, kb, id, title, entry_type, rel_path, content_hash, summary
         FROM idx_entry WHERE kb = ?1 ORDER BY kb ASC, id ASC"
    } else {
        "SELECT entry_rowid, kb, id, title, entry_type, rel_path, content_hash, summary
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
    for (entry_rowid, kb, id, title, etype, rel_path, content_hash, summary) in raw_rows {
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
        let and_out = planner
            .execute_query(
                &idx,
                "tiny-lib",
                &["tiny".into()],
                &QueryRequest {
                    kbs: vec!["tiny".into()],
                    text: Some("cobalt catalyst".into()),
                    entry_type: None,
                    tag: None,
                    where_clauses: Vec::new(),
                    epistemic_filter: None,
                    group_by: None,
                    limit: 10,
                    offset: 0,
                },
            )
            .unwrap();
        assert_eq!(and_out.match_verdict, MatchVerdict::Strong);
        assert_eq!(and_out.total, 1);

        let or_out = planner
            .execute_query(
                &idx,
                "tiny-lib",
                &["tiny".into()],
                &QueryRequest {
                    kbs: vec!["tiny".into()],
                    text: Some("cobalt unicorn".into()),
                    entry_type: None,
                    tag: None,
                    where_clauses: Vec::new(),
                    epistemic_filter: None,
                    group_by: None,
                    limit: 10,
                    offset: 0,
                },
            )
            .unwrap();
        assert_eq!(or_out.match_verdict, MatchVerdict::Weak);
        assert_eq!(or_out.total, 1);
    }
}
