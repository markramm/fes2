use crate::epistemic::compute_epistemic_summary;
use crate::schema_sql::SqliteIndex;
use fes2_model::{
    EntryHit, ErrorCode, FacetBucket, FesError, MatchVerdict, QueryOutcome, QueryRequest,
};
use rusqlite::params;
use std::collections::{BTreeMap, BTreeSet};

/// Pluggable retrieval seam (ADR-0004).
pub trait SearchBackend {
    fn execute_query(
        &self,
        index: &SqliteIndex,
        library_name: &str,
        all_library_kbs: &[String],
        req: &QueryRequest,
    ) -> Result<QueryOutcome, FesError>;
}

/// Milestone 1 bundled SQLite `FTS5` + dynamic facet + epistemic filter backend.
#[derive(Debug, Default, Clone, Copy)]
pub struct FtsSearchBackend;

impl SearchBackend for FtsSearchBackend {
    fn execute_query(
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

        let candidates = fetch_lexical_or_all_candidates(index, &searched, req.text.as_deref())?;
        let mut matched_hits = Vec::new();
        let mut facet_counts: BTreeMap<String, usize> = BTreeMap::new();

        for cand in candidates {
            if !passes_structural_filters(index, &cand, req)? {
                continue;
            }
            let epistemic = compute_epistemic_summary(index, &cand.kb, &cand.id)?;
            if let Some(expected_ep) = req.epistemic_filter {
                if epistemic.state != expected_ep {
                    continue;
                }
            }
            if let Some(group_field) = &req.group_by {
                for bucket_val in extract_facet_values(&cand, epistemic.state, group_field) {
                    *facet_counts.entry(bucket_val).or_insert(0) += 1;
                }
            }
            let entry_ref = format!("{}:{}", cand.kb, cand.id);
            matched_hits.push(EntryHit {
                entry_ref,
                kb: cand.kb,
                id: cand.id,
                title: cand.title,
                entry_type: cand.entry_type,
                path: cand.rel_path,
                content_hash: cand.content_hash,
                summary: cand.summary,
                epistemic_state: epistemic.state,
                score: cand.score,
                snippet: cand.snippet,
                fields: cand.fields,
            });
        }

        let total = matched_hits.len();
        let (tag_matches, identifier_matches) = if let Some(qtext) = req.text.as_deref() {
            rescue_tag_and_id_matches(index, &searched, qtext)?
        } else {
            (Vec::new(), Vec::new())
        };

        let match_verdict = classify_match_verdict(req.text.as_deref(), &matched_hits);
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

        let paged_hits = matched_hits
            .into_iter()
            .skip(req.offset)
            .take(req.limit.max(1))
            .collect();

        let mut facets = BTreeMap::new();
        if let Some(group_field) = &req.group_by {
            let mut buckets: Vec<FacetBucket> = facet_counts
                .into_iter()
                .map(|(value, count)| FacetBucket { value, count })
                .collect();
            buckets.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
            facets.insert(group_field.clone(), buckets);
        }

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

struct CandidateRow {
    kb: String,
    id: String,
    title: String,
    entry_type: String,
    rel_path: String,
    content_hash: String,
    summary: Option<String>,
    fields: BTreeMap<String, serde_json::Value>,
    score: Option<f64>,
    snippet: Option<String>,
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

fn fetch_lexical_or_all_candidates(
    index: &SqliteIndex,
    searched_kbs: &[String],
    query_text: Option<&str>,
) -> Result<Vec<CandidateRow>, FesError> {
    let searched_set: BTreeSet<&str> = searched_kbs.iter().map(String::as_str).collect();
    if let Some(qraw) = query_text.filter(|s| !s.trim().is_empty()) {
        let Some(and_expr) = sanitize_fts5_query(qraw) else {
            return Ok(Vec::new());
        };
        let mut rows = run_fts_sql(index, &and_expr, &searched_set, false)?;
        if rows.is_empty() {
            if let Some(or_expr) = sanitize_fts5_or_query(qraw) {
                rows = run_fts_sql(index, &or_expr, &searched_set, true)?;
            }
        }
        Ok(rows)
    } else {
        run_all_entries_sql(index, &searched_set)
    }
}

fn run_fts_sql(
    index: &SqliteIndex,
    fts_expr: &str,
    searched_set: &BTreeSet<&str>,
    is_relaxed_or: bool,
) -> Result<Vec<CandidateRow>, FesError> {
    let conn = index.connection();
    let mut stmt = conn
        .prepare(
            "SELECT e.kb, e.id, e.title, e.entry_type, e.rel_path, e.content_hash, e.summary, e.fields_json,
                    (-bm25(idx_fts, 5.0, 4.0, 2.0, 3.0, 1.0)) AS rank_score,
                    snippet(idx_fts, 5, '[', ']', ' ... ', 18) AS snip
             FROM idx_fts
             JOIN idx_entry e ON e.kb = idx_fts.kb AND e.id = idx_fts.id
             WHERE idx_fts MATCH ?1
             ORDER BY rank_score DESC, e.kb ASC, e.id ASC",
        )
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;

    let iter = stmt
        .query_map(params![fts_expr], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, f64>(8)?,
                r.get::<_, String>(9)?,
            ))
        })
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;

    let mut out = Vec::new();
    for item in iter {
        let (kb, id, title, etype, rel_path, content_hash, summary, fields_json, raw_score, snip) =
            item.map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
        if !searched_set.contains(kb.as_str()) {
            continue;
        }
        let fields: BTreeMap<String, serde_json::Value> =
            serde_json::from_str(&fields_json).unwrap_or_default();
        let score = if is_relaxed_or {
            raw_score * 0.35
        } else {
            raw_score
        };
        out.push(CandidateRow {
            kb,
            id,
            title,
            entry_type: etype,
            rel_path,
            content_hash,
            summary,
            fields,
            score: Some(score),
            snippet: Some(snip),
        });
    }
    Ok(out)
}

fn run_all_entries_sql(
    index: &SqliteIndex,
    searched_set: &BTreeSet<&str>,
) -> Result<Vec<CandidateRow>, FesError> {
    let conn = index.connection();
    let mut stmt = conn
        .prepare(
            "SELECT kb, id, title, entry_type, rel_path, content_hash, summary, fields_json
             FROM idx_entry ORDER BY kb ASC, id ASC",
        )
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
    let iter = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
            ))
        })
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
    let mut out = Vec::new();
    for item in iter {
        let (kb, id, title, etype, rel_path, content_hash, summary, fields_json) =
            item.map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
        if !searched_set.contains(kb.as_str()) {
            continue;
        }
        let fields = serde_json::from_str(&fields_json).unwrap_or_default();
        out.push(CandidateRow {
            kb,
            id,
            title,
            entry_type: etype,
            rel_path,
            content_hash,
            summary,
            fields,
            score: None,
            snippet: None,
        });
    }
    Ok(out)
}

fn passes_structural_filters(
    index: &SqliteIndex,
    cand: &CandidateRow,
    req: &QueryRequest,
) -> Result<bool, FesError> {
    if let Some(t) = &req.entry_type {
        if &cand.entry_type != t {
            return Ok(false);
        }
    }
    if let Some(tag) = &req.tag {
        if !entry_field_matches(index, &cand.kb, &cand.id, "tags", tag)? {
            return Ok(false);
        }
    }
    for (field, expected) in &req.where_clauses {
        if !entry_field_matches(index, &cand.kb, &cand.id, field, expected)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn entry_field_matches(
    index: &SqliteIndex,
    kb: &str,
    id: &str,
    field: &str,
    expected: &str,
) -> Result<bool, FesError> {
    let conn = index.connection();
    let scalar_hit = conn
        .query_row(
            "SELECT 1 FROM idx_field_scalar WHERE kb = ?1 AND id = ?2 AND field = ?3 AND val_text = ?4",
            params![kb, id, field, expected],
            |_| Ok(true),
        )
        .unwrap_or(false);
    if scalar_hit {
        return Ok(true);
    }
    let list_hit = conn
        .query_row(
            "SELECT 1 FROM idx_field_list WHERE kb = ?1 AND id = ?2 AND field = ?3 AND item_text = ?4",
            params![kb, id, field, expected],
            |_| Ok(true),
        )
        .unwrap_or(false);
    Ok(list_hit)
}

fn extract_facet_values(
    cand: &CandidateRow,
    ep_state: fes2_model::EpistemicState,
    group_field: &str,
) -> Vec<String> {
    if group_field == "epistemic" || group_field == "epistemic_state" {
        let label = serde_json::to_value(ep_state)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "unknown".to_owned());
        return vec![label];
    }
    if group_field == "kb" {
        return vec![cand.kb.clone()];
    }
    match cand.fields.get(group_field) {
        Some(serde_json::Value::String(s)) => vec![s.clone()],
        Some(serde_json::Value::Number(n)) => vec![n.to_string()],
        Some(serde_json::Value::Bool(b)) => vec![b.to_string()],
        Some(serde_json::Value::Array(arr)) => arr
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => vec!["(unset)".to_owned()],
    }
}

fn rescue_tag_and_id_matches(
    index: &SqliteIndex,
    searched_kbs: &[String],
    qtext: &str,
) -> Result<(Vec<String>, Vec<String>), FesError> {
    let searched_set: BTreeSet<&str> = searched_kbs.iter().map(String::as_str).collect();
    let needle = qtext.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let like_pat = format!("%{needle}%");
    let conn = index.connection();

    let mut tag_set = BTreeSet::new();
    let mut s_tags = conn
        .prepare("SELECT DISTINCT kb, item_text FROM idx_field_list WHERE field = 'tags' AND LOWER(item_text) LIKE ?1")
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    for row in s_tags
        .query_map(params![like_pat], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
    {
        let (kb, tag) = row.map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        if searched_set.contains(kb.as_str()) {
            tag_set.insert(tag);
        }
    }

    let mut id_vec = Vec::new();
    let mut s_ids = conn
        .prepare("SELECT kb, id FROM idx_entry WHERE LOWER(id) LIKE ?1 ORDER BY kb, id LIMIT 8")
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    for row in s_ids
        .query_map(params![like_pat], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
    {
        let (kb, id) = row.map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        if searched_set.contains(kb.as_str()) {
            id_vec.push(format!("{kb}:{id}"));
        }
    }

    Ok((tag_set.into_iter().take(8).collect(), id_vec))
}

fn classify_match_verdict(qtext: Option<&str>, hits: &[EntryHit]) -> MatchVerdict {
    if hits.is_empty() {
        return MatchVerdict::None;
    }
    if qtext.filter(|s| !s.trim().is_empty()).is_none() {
        return MatchVerdict::Filtered;
    }
    let top_score = hits.first().and_then(|h| h.score).unwrap_or(0.0);
    if top_score >= 1.0 {
        MatchVerdict::Strong
    } else {
        MatchVerdict::Weak
    }
}
