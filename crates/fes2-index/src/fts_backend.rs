use crate::query::{LexicalCandidate, LexicalSearchResult, SearchBackend};
use crate::schema_sql::SqliteIndex;
use fes2_model::{ErrorCode, FesError};
use rusqlite::params;
use std::collections::BTreeSet;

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

fn sanitize_fts5_tokens(raw: &str) -> Vec<String> {
    raw.split_whitespace()
        .map(|tok| tok.replace('"', ""))
        .filter(|tok| !tok.is_empty())
        .map(|tok| format!("\"{tok}\""))
        .collect()
}

fn sanitize_fts5_query(raw: &str) -> Option<String> {
    let tokens = sanitize_fts5_tokens(raw);
    (!tokens.is_empty()).then(|| tokens.join(" "))
}

fn sanitize_fts5_or_query(raw: &str) -> Option<String> {
    let tokens = sanitize_fts5_tokens(raw);
    (tokens.len() > 1).then(|| tokens.join(" OR "))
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
