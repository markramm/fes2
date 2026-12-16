use crate::query_facets::CandidateRow;
use crate::schema_sql::SqliteIndex;
use fes2_model::{ErrorCode, FesError};
use rusqlite::params;
use std::cmp::Ordering;

const WHERE_SYNTAX_HINT: &str =
    "supported operators: =, !=, >, >=, <, <=, IN (e.g., field=val, field>=val, field!=val, field IN a,b)";

#[derive(Debug, Clone)]
pub(crate) struct WhereVal {
    pub text: String,
    pub num: Option<f64>,
}

impl WhereVal {
    fn parse(raw: &str) -> Self {
        let num = raw.parse::<f64>().ok().filter(|n| n.is_finite());
        Self {
            text: raw.to_owned(),
            num,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum WhereOp {
    Eq(WhereVal),
    Ne(WhereVal),
    Gt(WhereVal),
    Gte(WhereVal),
    Lt(WhereVal),
    Lte(WhereVal),
    In(Vec<WhereVal>),
}

#[derive(Debug, Clone)]
pub(crate) struct CompiledWhere {
    pub field: String,
    pub op: WhereOp,
}

pub(crate) fn compile_where_clauses(
    clauses: &[(String, String)],
) -> Result<Vec<CompiledWhere>, FesError> {
    clauses
        .iter()
        .map(|(k, v)| parse_where_clause(k, v))
        .collect()
}

fn parse_where_clause(raw_k: &str, raw_v: &str) -> Result<CompiledWhere, FesError> {
    let k = raw_k.trim();
    let v = raw_v.trim();
    if k.is_empty() || v.is_empty() {
        return Err(invalid_where(raw_k, raw_v, "empty field or value"));
    }
    if let Some(last) = k.chars().last().filter(|c| matches!(c, '>' | '<' | '!')) {
        let field = k[..k.len() - 1].trim();
        if !is_valid_field_name(field) {
            return Err(invalid_where(raw_k, raw_v, "invalid field name"));
        }
        if v.starts_with(['=', '>', '<', '!', '~']) {
            return Err(invalid_where(raw_k, raw_v, "conflicting operator"));
        }
        let val = WhereVal::parse(v);
        let op = match last {
            '>' => WhereOp::Gte(val),
            '<' => WhereOp::Lte(val),
            '!' => WhereOp::Ne(val),
            _ => unreachable!(),
        };
        return Ok(CompiledWhere {
            field: field.to_owned(),
            op,
        });
    }

    if !is_valid_field_name(k) {
        return Err(invalid_where(raw_k, raw_v, "unsupported operator or field"));
    }
    let op = parse_value_op(raw_k, v)?;
    Ok(CompiledWhere {
        field: k.to_owned(),
        op,
    })
}

fn parse_value_op(raw_k: &str, v: &str) -> Result<WhereOp, FesError> {
    if v.starts_with("==") || v.starts_with('~') || v.starts_with("=~") || v.starts_with("!~") {
        return Err(invalid_where(raw_k, v, "unsupported operator"));
    }
    if let Some(rest) = v.strip_prefix(">=") {
        return make_scalar_op(raw_k, v, rest, WhereOp::Gte);
    }
    if let Some(rest) = v.strip_prefix("<=") {
        return make_scalar_op(raw_k, v, rest, WhereOp::Lte);
    }
    if let Some(rest) = v.strip_prefix("!=") {
        return make_scalar_op(raw_k, v, rest, WhereOp::Ne);
    }
    if let Some(rest) = v.strip_prefix('>') {
        return make_scalar_op(raw_k, v, rest, WhereOp::Gt);
    }
    if let Some(rest) = v.strip_prefix('<') {
        return make_scalar_op(raw_k, v, rest, WhereOp::Lt);
    }
    if let Some(rest) = v.strip_prefix('=') {
        return make_scalar_op(raw_k, v, rest, WhereOp::Eq);
    }
    if v.len() >= 3 && (v[..3].eq_ignore_ascii_case("in:") || v[..3].eq_ignore_ascii_case("in ")) {
        let items = parse_in_list(raw_k, v, &v[3..])?;
        return Ok(WhereOp::In(items));
    }
    Ok(WhereOp::Eq(WhereVal::parse(v)))
}

fn make_scalar_op(
    raw_k: &str,
    raw_v: &str,
    rest: &str,
    ctor: fn(WhereVal) -> WhereOp,
) -> Result<WhereOp, FesError> {
    let trimmed = rest.trim();
    if trimmed.is_empty() || trimmed.starts_with(['=', '>', '<', '!', '~']) {
        return Err(invalid_where(raw_k, raw_v, "missing or malformed operand"));
    }
    Ok(ctor(WhereVal::parse(trimmed)))
}

fn parse_in_list(raw_k: &str, raw_v: &str, raw_list: &str) -> Result<Vec<WhereVal>, FesError> {
    let mut s = raw_list.trim();
    if s.starts_with('(') && s.ends_with(')') && s.len() >= 2 {
        s = s[1..s.len() - 1].trim();
    }
    if s.is_empty() {
        return Err(invalid_where(raw_k, raw_v, "empty IN list"));
    }
    let mut out = Vec::new();
    for part in s.split(',') {
        let item = part.trim();
        if item.is_empty() {
            return Err(invalid_where(raw_k, raw_v, "empty item in IN list"));
        }
        out.push(WhereVal::parse(item));
    }
    Ok(out)
}

fn is_valid_field_name(field: &str) -> bool {
    !field.is_empty()
        && field
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn invalid_where(raw_k: &str, raw_v: &str, reason: &str) -> FesError {
    FesError::new(
        ErrorCode::InvalidArgument,
        format!("invalid where clause ({reason}): '{raw_k}' / '{raw_v}'; {WHERE_SYNTAX_HINT}"),
    )
}

pub(crate) fn entry_where_matches(
    index: &SqliteIndex,
    cand: &CandidateRow,
    clause: &CompiledWhere,
) -> Result<bool, FesError> {
    let conn = index.connection();
    let scalar_row: Option<(String, Option<f64>)> = conn
        .query_row(
            "SELECT val_text, val_num FROM idx_field_scalar WHERE kb = ?1 AND id = ?2 AND field = ?3",
            params![cand.kb, cand.id, clause.field],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<f64>>(1)?)),
        )
        .ok();
    if let Some((val_text, val_num)) = scalar_row {
        return Ok(eval_scalar_op(&clause.op, &val_text, val_num));
    }

    let mut stmt = conn
        .prepare_cached(
            "SELECT item_text FROM idx_field_list WHERE kb = ?1 AND id = ?2 AND field = ?3",
        )
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    let list_items: Vec<String> = stmt
        .query_map(params![cand.kb, cand.id, clause.field], |r| r.get(0))
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
    if !list_items.is_empty() {
        return Ok(eval_list_op(&clause.op, &list_items));
    }

    let builtin = match clause.field.as_str() {
        "kb" => Some(cand.kb.as_str()),
        "id" => Some(cand.id.as_str()),
        "title" => Some(cand.title.as_str()),
        "entry_type" => Some(cand.entry_type.as_str()),
        _ => None,
    };
    if let Some(val_text) = builtin {
        return Ok(eval_scalar_op(&clause.op, val_text, None));
    }
    Ok(false)
}

fn eval_scalar_op(op: &WhereOp, val_text: &str, val_num: Option<f64>) -> bool {
    match op {
        WhereOp::Eq(rhs) => match (val_num, rhs.num) {
            (Some(l), Some(r)) => l == r,
            _ => val_text == rhs.text,
        },
        WhereOp::Ne(rhs) => match (val_num, rhs.num) {
            (Some(l), Some(r)) => l != r,
            _ => val_text != rhs.text,
        },
        WhereOp::Gt(rhs) => compare_ordered(val_text, val_num, rhs) == Some(Ordering::Greater),
        WhereOp::Gte(rhs) => {
            matches!(
                compare_ordered(val_text, val_num, rhs),
                Some(Ordering::Greater | Ordering::Equal)
            )
        }
        WhereOp::Lt(rhs) => compare_ordered(val_text, val_num, rhs) == Some(Ordering::Less),
        WhereOp::Lte(rhs) => {
            matches!(
                compare_ordered(val_text, val_num, rhs),
                Some(Ordering::Less | Ordering::Equal)
            )
        }
        WhereOp::In(items) => items.iter().any(|rhs| match (val_num, rhs.num) {
            (Some(l), Some(r)) => l == r,
            _ => val_text == rhs.text,
        }),
    }
}

fn compare_ordered(val_text: &str, val_num: Option<f64>, rhs: &WhereVal) -> Option<Ordering> {
    if let Some(r) = rhs.num {
        val_num.map(|l| l.total_cmp(&r))
    } else {
        Some(val_text.cmp(&rhs.text))
    }
}

fn eval_list_op(op: &WhereOp, items: &[String]) -> bool {
    match op {
        WhereOp::Eq(rhs) => items.iter().any(|x| x == &rhs.text),
        WhereOp::Ne(rhs) => items.iter().all(|x| x != &rhs.text),
        WhereOp::In(vals) => items
            .iter()
            .any(|x| vals.iter().any(|rhs| x == &rhs.text)),
        WhereOp::Gt(_) | WhereOp::Gte(_) | WhereOp::Lt(_) | WhereOp::Lte(_) => false,
    }
}
