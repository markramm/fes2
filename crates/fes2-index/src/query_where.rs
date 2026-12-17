use fes2_model::{ErrorCode, FesError, WhereClause, WhereOperator};
use rusqlite::types::Value as SqlValue;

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

pub(crate) fn builtin_entry_col(field: &str) -> Option<&'static str> {
    match field {
        "kb" => Some("e.kb"),
        "id" => Some("e.id"),
        "title" => Some("e.title"),
        "entry_type" => Some("e.entry_type"),
        _ => None,
    }
}

pub(crate) fn build_scalar_op_sql(op: &WhereOp) -> (String, Vec<SqlValue>) {
    match op {
        WhereOp::Eq(rhs) => scalar_eq_or_ne(rhs, true),
        WhereOp::Ne(rhs) => scalar_eq_or_ne(rhs, false),
        WhereOp::Gt(rhs) => scalar_ord(rhs, ">"),
        WhereOp::Gte(rhs) => scalar_ord(rhs, ">="),
        WhereOp::Lt(rhs) => scalar_ord(rhs, "<"),
        WhereOp::Lte(rhs) => scalar_ord(rhs, "<="),
        WhereOp::In(items) => {
            if items.iter().all(|v| v.num.is_none()) {
                let ph = vec!["?"; items.len()].join(", ");
                let args = items
                    .iter()
                    .map(|v| SqlValue::Text(v.text.clone()))
                    .collect();
                (format!("s.val_text IN ({ph})"), args)
            } else {
                let mut parts = Vec::with_capacity(items.len());
                let mut args = Vec::new();
                for item in items {
                    let (p, mut a) = scalar_eq_or_ne(item, true);
                    parts.push(p);
                    args.append(&mut a);
                }
                (format!("({})", parts.join(" OR ")), args)
            }
        }
    }
}

fn scalar_eq_or_ne(rhs: &WhereVal, is_eq: bool) -> (String, Vec<SqlValue>) {
    let cmp = if is_eq { "=" } else { "!=" };
    if let Some(num) = rhs.num {
        (
            format!("((s.val_num IS NOT NULL AND s.val_num {cmp} ?) OR (s.val_num IS NULL AND s.val_text {cmp} ?))"),
            vec![SqlValue::Real(num), SqlValue::Text(rhs.text.clone())],
        )
    } else {
        (
            format!("s.val_text {cmp} ?"),
            vec![SqlValue::Text(rhs.text.clone())],
        )
    }
}

fn scalar_ord(rhs: &WhereVal, cmp: &str) -> (String, Vec<SqlValue>) {
    if let Some(num) = rhs.num {
        (
            format!("(s.val_num IS NOT NULL AND s.val_num {cmp} ?)"),
            vec![SqlValue::Real(num)],
        )
    } else {
        (
            format!("s.val_text {cmp} ?"),
            vec![SqlValue::Text(rhs.text.clone())],
        )
    }
}

pub(crate) fn build_list_op_sql(field: &str, op: &WhereOp) -> Option<(String, Vec<SqlValue>)> {
    match op {
        WhereOp::Eq(rhs) => Some((
            "EXISTS (SELECT 1 FROM idx_field_list l WHERE l.kb = e.kb AND l.id = e.id AND l.field = ? AND l.item_text = ?)".to_owned(),
            vec![SqlValue::Text(field.to_owned()), SqlValue::Text(rhs.text.clone())],
        )),
        WhereOp::Ne(rhs) => Some((
            "(EXISTS (SELECT 1 FROM idx_field_list l WHERE l.kb = e.kb AND l.id = e.id AND l.field = ?) \
              AND NOT EXISTS (SELECT 1 FROM idx_field_list l WHERE l.kb = e.kb AND l.id = e.id AND l.field = ? AND l.item_text = ?))".to_owned(),
            vec![
                SqlValue::Text(field.to_owned()),
                SqlValue::Text(field.to_owned()),
                SqlValue::Text(rhs.text.clone()),
            ],
        )),
        WhereOp::In(items) => {
            let ph = vec!["?"; items.len()].join(", ");
            let mut args = vec![SqlValue::Text(field.to_owned())];
            for item in items {
                args.push(SqlValue::Text(item.text.clone()));
            }
            Some((
                format!(
                    "EXISTS (SELECT 1 FROM idx_field_list l WHERE l.kb = e.kb AND l.id = e.id AND l.field = ? AND l.item_text IN ({ph}))"
                ),
                args,
            ))
        }
        WhereOp::Gt(_) | WhereOp::Gte(_) | WhereOp::Lt(_) | WhereOp::Lte(_) => None,
    }
}

pub(crate) fn build_builtin_op_sql(col: &str, op: &WhereOp) -> Option<(String, Vec<SqlValue>)> {
    match op {
        WhereOp::Eq(rhs) => Some((format!("{col} = ?"), vec![SqlValue::Text(rhs.text.clone())])),
        WhereOp::Ne(rhs) => Some((
            format!("{col} != ?"),
            vec![SqlValue::Text(rhs.text.clone())],
        )),
        WhereOp::Gt(rhs) => builtin_ord(col, rhs, ">"),
        WhereOp::Gte(rhs) => builtin_ord(col, rhs, ">="),
        WhereOp::Lt(rhs) => builtin_ord(col, rhs, "<"),
        WhereOp::Lte(rhs) => builtin_ord(col, rhs, "<="),
        WhereOp::In(items) => {
            let ph = vec!["?"; items.len()].join(", ");
            let args = items
                .iter()
                .map(|v| SqlValue::Text(v.text.clone()))
                .collect();
            Some((format!("{col} IN ({ph})"), args))
        }
    }
}

fn builtin_ord(col: &str, rhs: &WhereVal, cmp: &str) -> Option<(String, Vec<SqlValue>)> {
    if rhs.num.is_some() {
        return None;
    }
    Some((
        format!("{col} {cmp} ?"),
        vec![SqlValue::Text(rhs.text.clone())],
    ))
}
