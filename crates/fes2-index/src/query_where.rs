use fes2_model::{ErrorCode, FesError, WhereClause, WhereOperator};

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
