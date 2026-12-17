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
        let parsed = parse_query_tokens(query_text);
        let Some(plan) = build_primary_fts_plan(&parsed) else {
            return Ok(LexicalSearchResult::default());
        };
        let rows = run_fts_sql(index, &plan.expr, searched_kbs, &searched_set, false)?;
        if !rows.is_empty() || !plan.can_relax_to_or {
            return Ok(LexicalSearchResult {
                candidates: rows,
                relaxed_or: false,
            });
        }
        if let Some(or_expr) = build_relaxed_or_expr(&parsed) {
            let relaxed_rows = run_fts_sql(index, &or_expr, searched_kbs, &searched_set, true)?;
            return Ok(LexicalSearchResult {
                candidates: relaxed_rows,
                relaxed_or: true,
            });
        }
        Ok(LexicalSearchResult::default())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoolOp {
    And,
    Or,
    Not,
}

impl BoolOp {
    fn as_fts(self) -> &'static str {
        match self {
            Self::And => "AND",
            Self::Or => "OR",
            Self::Not => "NOT",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum QueryTok {
    LParen,
    RParen,
    Op(BoolOp),
    Term { text: String, is_prefix: bool },
}

struct PrimaryFtsPlan {
    expr: String,
    can_relax_to_or: bool,
}

fn format_fts_term(text: &str, is_prefix: bool) -> String {
    let escaped = text.replace('\0', " ").replace('"', "\"\"");
    if is_prefix {
        format!("\"{escaped}\"*")
    } else {
        format!("\"{escaped}\"")
    }
}

fn consume_quoted_phrase(after_open: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = after_open.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if ch == '\\' {
            if let Some(&(_, '"')) = chars.peek() {
                let _ = chars.next();
                out.push('"');
                continue;
            }
        }
        if ch == '"' {
            let next_start = idx + ch.len_utf8();
            return Some((out, &after_open[next_start..]));
        }
        out.push(ch);
    }
    None
}

fn parse_query_tokens(raw: &str) -> Vec<QueryTok> {
    let sanitized;
    let mut rest = if raw.contains('\0') {
        sanitized = raw.replace('\0', " ");
        sanitized.as_str()
    } else {
        raw
    };
    let mut toks = Vec::new();
    while !rest.is_empty() {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        if rest.starts_with('(') {
            let after_parens = rest.trim_start_matches('(');
            if after_parens.starts_with('"') {
                for _ in 0..(rest.len() - after_parens.len()) {
                    toks.push(QueryTok::LParen);
                }
                rest = after_parens;
                continue;
            }
        }
        if let Some(after_open) = rest.strip_prefix('"') {
            if let Some((phrase, after_close)) = consume_quoted_phrase(after_open) {
                let mut tail = after_close;
                let mut is_prefix = false;
                if let Some(after_star) = tail.strip_prefix('*') {
                    is_prefix = true;
                    tail = after_star.trim_start_matches('*');
                }
                let trimmed = phrase.trim();
                if trimmed.chars().any(char::is_alphanumeric) {
                    toks.push(QueryTok::Term {
                        text: trimmed.to_owned(),
                        is_prefix,
                    });
                }
                while let Some(after_rp) = tail.strip_prefix(')') {
                    toks.push(QueryTok::RParen);
                    tail = after_rp;
                }
                rest = tail;
                continue;
            }
            rest = after_open;
            continue;
        }
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '"')
            .unwrap_or(rest.len());
        let word = &rest[..end];
        rest = &rest[end..];
        push_term_with_outer_parens(word, &mut toks);
    }
    normalize_unbalanced_parens(toks)
}

fn push_term_with_outer_parens(raw_word: &str, toks: &mut Vec<QueryTok>) {
    let mut s = raw_word;
    let mut leading = 0usize;
    while let Some(rest) = s.strip_prefix('(') {
        leading += 1;
        s = rest;
    }
    let mut trailing = 0usize;
    while s.ends_with(')') && unmatched_closing_parens(s) > 0 {
        let Some(rest) = s.strip_suffix(')') else {
            break;
        };
        trailing += 1;
        s = rest;
    }
    for _ in 0..leading {
        toks.push(QueryTok::LParen);
    }
    match s {
        "AND" => toks.push(QueryTok::Op(BoolOp::And)),
        "OR" => toks.push(QueryTok::Op(BoolOp::Or)),
        "NOT" => toks.push(QueryTok::Op(BoolOp::Not)),
        "" => {}
        _ => {
            let (base, is_prefix) = if s.ends_with('*') {
                (s.trim_end_matches('*'), true)
            } else {
                (s, false)
            };
            if base.chars().any(char::is_alphanumeric) {
                toks.push(QueryTok::Term {
                    text: base.to_owned(),
                    is_prefix,
                });
            }
        }
    }
    for _ in 0..trailing {
        toks.push(QueryTok::RParen);
    }
}

fn unmatched_closing_parens(s: &str) -> isize {
    let mut depth = 0isize;
    for ch in s.chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
    }
    -depth
}

fn normalize_unbalanced_parens(toks: Vec<QueryTok>) -> Vec<QueryTok> {
    let mut depth = 0isize;
    let mut valid = true;
    for tok in &toks {
        match tok {
            QueryTok::LParen => depth += 1,
            QueryTok::RParen => {
                depth -= 1;
                if depth < 0 {
                    valid = false;
                    break;
                }
            }
            QueryTok::Op(_) | QueryTok::Term { .. } => {}
        }
    }
    if valid && depth == 0 {
        return toks;
    }
    toks.into_iter()
        .filter(|t| !matches!(t, QueryTok::LParen | QueryTok::RParen))
        .collect()
}

fn build_primary_fts_plan(toks: &[QueryTok]) -> Option<PrimaryFtsPlan> {
    let mut cleaned: Vec<QueryTok> = Vec::with_capacity(toks.len());
    for tok in toks {
        match tok {
            QueryTok::Op(op) => {
                let can_precede = matches!(
                    cleaned.last(),
                    Some(QueryTok::Term { .. } | QueryTok::RParen)
                );
                if can_precede {
                    cleaned.push(QueryTok::Op(*op));
                } else if matches!(cleaned.last(), Some(QueryTok::Op(_))) {
                    cleaned.pop();
                    if matches!(
                        cleaned.last(),
                        Some(QueryTok::Term { .. } | QueryTok::RParen)
                    ) {
                        cleaned.push(QueryTok::Op(*op));
                    }
                }
            }
            QueryTok::RParen => {
                while matches!(cleaned.last(), Some(QueryTok::Op(_))) {
                    cleaned.pop();
                }
                if matches!(cleaned.last(), Some(QueryTok::LParen)) {
                    cleaned.pop();
                } else {
                    cleaned.push(QueryTok::RParen);
                }
            }
            QueryTok::LParen | QueryTok::Term { .. } => cleaned.push(tok.clone()),
        }
    }
    while matches!(cleaned.last(), Some(QueryTok::Op(_))) {
        cleaned.pop();
    }
    if !cleaned.iter().any(|t| matches!(t, QueryTok::Term { .. })) {
        return None;
    }

    let mut out = String::new();
    let mut has_conjunction = false;
    for (idx, tok) in cleaned.iter().enumerate() {
        let prev = idx.checked_sub(1).and_then(|i| cleaned.get(i));
        let implicit_and = matches!(
            (prev, tok),
            (
                Some(QueryTok::Term { .. } | QueryTok::RParen),
                QueryTok::LParen
            ) | (Some(QueryTok::RParen), QueryTok::Term { .. })
        );
        if implicit_and {
            out.push_str(" AND ");
            has_conjunction = true;
        } else if matches!(
            (prev, tok),
            (
                Some(QueryTok::Term { .. } | QueryTok::RParen | QueryTok::Op(_)),
                QueryTok::Term { .. } | QueryTok::LParen | QueryTok::Op(_)
            )
        ) {
            out.push(' ');
        }
        match tok {
            QueryTok::LParen => out.push('('),
            QueryTok::RParen => out.push(')'),
            QueryTok::Op(op) => {
                if matches!(op, BoolOp::And) {
                    has_conjunction = true;
                }
                out.push_str(op.as_fts());
            }
            QueryTok::Term { text, is_prefix } => {
                if matches!(prev, Some(QueryTok::Term { .. })) {
                    has_conjunction = true;
                }
                out.push_str(&format_fts_term(text, *is_prefix));
            }
        }
    }
    Some(PrimaryFtsPlan {
        expr: out,
        can_relax_to_or: has_conjunction,
    })
}

fn build_relaxed_or_expr(toks: &[QueryTok]) -> Option<String> {
    let mut positive: Vec<String> = Vec::new();
    let mut negated: Vec<String> = Vec::new();
    let mut after_not = false;
    let mut negated_paren_depth = 0usize;
    for tok in toks {
        match tok {
            QueryTok::Op(BoolOp::Not) => {
                if negated_paren_depth == 0 {
                    after_not = true;
                }
            }
            QueryTok::Op(BoolOp::And | BoolOp::Or) => {
                if negated_paren_depth == 0 {
                    after_not = false;
                }
            }
            QueryTok::LParen => {
                if negated_paren_depth > 0 {
                    negated_paren_depth += 1;
                } else if after_not {
                    negated_paren_depth = 1;
                    after_not = false;
                }
            }
            QueryTok::RParen => {
                negated_paren_depth = negated_paren_depth.saturating_sub(1);
            }
            QueryTok::Term { text, is_prefix } => {
                let formatted = format_fts_term(text, *is_prefix);
                if negated_paren_depth > 0 {
                    negated.push(formatted);
                } else if after_not {
                    negated.push(formatted);
                    after_not = false;
                } else {
                    positive.push(formatted);
                }
            }
        }
    }
    if positive.len() <= 1 {
        return None;
    }
    let pos_expr = positive.join(" OR ");
    if negated.is_empty() {
        Some(pos_expr)
    } else {
        Some(format!("({pos_expr}) NOT {}", negated.join(" NOT ")))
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
        "SELECT e.entry_rowid, e.kb, (-bm25(idx_fts, 0.0, 5.0, 4.0, 2.0, 3.0, 1.0, 4.0, 5.0)) AS rank_score
         FROM idx_fts
         JOIN idx_entry e ON e.entry_rowid = idx_fts.rowid
         WHERE idx_fts MATCH ?1 AND e.kb = ?2
         ORDER BY rank_score DESC, e.kb ASC, e.id ASC"
    } else {
        "SELECT e.entry_rowid, e.kb, (-bm25(idx_fts, 0.0, 5.0, 4.0, 2.0, 3.0, 1.0, 4.0, 5.0)) AS rank_score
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

pub(crate) fn fix_snippet_brackets(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            if let Some(rel_end) = raw[i + 1..].find(']') {
                let inner = &raw[i + 1..i + 1 + rel_end];
                let unclosed = count_unclosed_parens(inner);
                let mut end_idx = i + 1 + rel_end + 1;
                let mut pulled = 0usize;
                while pulled < unclosed && end_idx < bytes.len() && bytes[end_idx] == b')' {
                    pulled += 1;
                    end_idx += 1;
                }
                out.push('[');
                out.push_str(inner);
                for _ in 0..pulled {
                    out.push(')');
                }
                out.push(']');
                i = end_idx;
                continue;
            }
        }
        if let Some(ch) = raw[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn count_unclosed_parens(s: &str) -> usize {
    let mut depth = 0usize;
    for b in s.bytes() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depth
}
