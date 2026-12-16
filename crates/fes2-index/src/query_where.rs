use crate::query_facets::CandidateRow;
use crate::schema_sql::SqliteIndex;
use fes2_model::{ErrorCode, FesError, WhereClause, WhereOperator};
use rusqlite::params;
use std::cmp::Ordering;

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
    clauses: &[WhereClause],
) -> Result<Vec<CompiledWhere>, FesError> {
    clauses.iter().map(compile_plain_clause).collect()
}

fn compile_plain_clause(clause: &WhereClause) -> Result<CompiledWhere, FesError> {
    let field = clause.target.trim();
    let val = clause.value.trim();
    if !is_valid_field_name(field) || val.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "invalid where clause '{}': empty field or value",
                clause.target
            ),
        ));
    }
    let op = match clause.op {
        WhereOperator::Eq => WhereOp::Eq(WhereVal::parse(val)),
        WhereOperator::Ne => WhereOp::Ne(WhereVal::parse(val)),
        WhereOperator::Gt => WhereOp::Gt(WhereVal::parse(val)),
        WhereOperator::Gte => WhereOp::Gte(WhereVal::parse(val)),
        WhereOperator::Lt => WhereOp::Lt(WhereVal::parse(val)),
        WhereOperator::Lte => WhereOp::Lte(WhereVal::parse(val)),
        WhereOperator::In => WhereOp::In(parse_in_list(&clause.target, val)?),
        WhereOperator::Within | WhereOperator::Overlaps => {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "operator {:?} is only supported on locatable/temporal protocol targets, not '{}'",
                    clause.op, clause.target
                ),
            ));
        }
    };
    Ok(CompiledWhere {
        field: field.to_owned(),
        op,
    })
}

pub(crate) fn parse_in_list(target: &str, raw_list: &str) -> Result<Vec<WhereVal>, FesError> {
    let mut s = raw_list.trim();
    if ((s.starts_with('(') && s.ends_with(')')) || (s.starts_with('[') && s.ends_with(']')))
        && s.len() >= 2
    {
        s = s[1..s.len() - 1].trim();
    }
    if s.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("empty IN list for where target '{target}'"),
        ));
    }
    let mut out = Vec::new();
    for part in s.split(',') {
        let item = part.trim();
        if item.is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("empty item in IN list for where target '{target}'"),
            ));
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
        WhereOp::In(vals) => items.iter().any(|x| vals.iter().any(|rhs| x == &rhs.text)),
        WhereOp::Gt(_) | WhereOp::Gte(_) | WhereOp::Lt(_) | WhereOp::Lte(_) => false,
    }
}
