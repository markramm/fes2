//! SQL fragments for predicates on protocol columns (text, number and boolean), the parsers for
//! time intervals and `lat,lon,radius` circles, and the errors for unknown columns and unsupported
//! operators.

use crate::query::protocol::{ProtoGroup, WithinCircle};
use crate::query::where_clause::parse_in_list;
use fes2_model::{ErrorCode, FesError, WhereClause, WhereOperator};
use fes2_protocols::parse_temporal_bounds;
use rusqlite::types::Value as SqlValue;

pub(crate) fn push_text_pred(
    group: &mut ProtoGroup,
    col: &str,
    clause: &WhereClause,
    case_insensitive: bool,
) -> Result<(), FesError> {
    if case_insensitive {
        let sql_col = format!("LOWER({col})");
        push_text_pred_norm(group, &sql_col, clause, |s| s.to_ascii_lowercase())
    } else {
        push_text_pred_norm(group, col, clause, |s| s.to_owned())
    }
}

pub(crate) fn push_text_pred_norm<F>(
    group: &mut ProtoGroup,
    sql_col: &str,
    clause: &WhereClause,
    norm: F,
) -> Result<(), FesError>
where
    F: Fn(&str) -> String,
{
    let val = norm(clause.value.trim());
    match clause.op {
        WhereOperator::Eq => {
            group.sql_preds.push(format!("{sql_col} = ?"));
            group.args.push(SqlValue::Text(val));
        }
        WhereOperator::Ne => {
            group.sql_preds.push(format!("{sql_col} != ?"));
            group.args.push(SqlValue::Text(val));
        }
        WhereOperator::Gt => {
            group.sql_preds.push(format!("{sql_col} > ?"));
            group.args.push(SqlValue::Text(val));
        }
        WhereOperator::Gte => {
            group.sql_preds.push(format!("{sql_col} >= ?"));
            group.args.push(SqlValue::Text(val));
        }
        WhereOperator::Lt => {
            group.sql_preds.push(format!("{sql_col} < ?"));
            group.args.push(SqlValue::Text(val));
        }
        WhereOperator::Lte => {
            group.sql_preds.push(format!("{sql_col} <= ?"));
            group.args.push(SqlValue::Text(val));
        }
        WhereOperator::In => {
            let items = parse_in_list(&clause.target, &clause.value)?;
            let placeholders = vec!["?"; items.len()].join(", ");
            group
                .sql_preds
                .push(format!("{sql_col} IN ({placeholders})"));
            for item in items {
                group.args.push(SqlValue::Text(norm(&item.text)));
            }
        }
        WhereOperator::Within | WhereOperator::Overlaps => {
            return Err(unsupported_op(&clause.target, clause.op));
        }
    }
    Ok(())
}

pub(crate) fn push_num_pred(
    group: &mut ProtoGroup,
    sql_col: &str,
    op: WhereOperator,
    val: SqlValue,
    target: &str,
) -> Result<(), FesError> {
    let sym = match op {
        WhereOperator::Eq => "=",
        WhereOperator::Ne => "!=",
        WhereOperator::Gt => ">",
        WhereOperator::Gte => ">=",
        WhereOperator::Lt => "<",
        WhereOperator::Lte => "<=",
        WhereOperator::In | WhereOperator::Within | WhereOperator::Overlaps => {
            return Err(unsupported_op(target, op));
        }
    };
    group.sql_preds.push(format!("{sql_col} {sym} ?"));
    group.args.push(val);
    Ok(())
}

pub(crate) fn push_bool_pred(
    group: &mut ProtoGroup,
    col: &str,
    clause: &WhereClause,
) -> Result<(), FesError> {
    let b = match clause.value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => 1i64,
        "false" | "0" | "no" => 0i64,
        _ => {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "boolean operand expected for '{}', got '{}'",
                    clause.target, clause.value
                ),
            ))
        }
    };
    let sym = match clause.op {
        WhereOperator::Eq => "=",
        WhereOperator::Ne => "!=",
        WhereOperator::Lt
        | WhereOperator::Lte
        | WhereOperator::Gt
        | WhereOperator::Gte
        | WhereOperator::In
        | WhereOperator::Within
        | WhereOperator::Overlaps => return Err(unsupported_op(&clause.target, clause.op)),
    };
    group.sql_preds.push(format!("{col} {sym} ?"));
    group.args.push(SqlValue::Integer(b));
    Ok(())
}

pub(crate) fn parse_overlap_interval(raw: &str) -> Result<(i64, i64), FesError> {
    let trimmed = raw.trim();
    if let Some((a, b)) = trimmed.split_once("..") {
        let a_t = a.trim();
        let b_t = b.trim();
        let s = if a_t.is_empty() {
            i64::MIN
        } else {
            parse_temporal_bounds(a_t)
                .map(|t| t.0)
                .ok_or_else(|| bad_temporal(raw))?
        };
        let e = if b_t.is_empty() {
            i64::MAX
        } else {
            parse_temporal_bounds(b_t)
                .map(|t| t.1)
                .ok_or_else(|| bad_temporal(raw))?
        };
        if s >= e {
            return Err(bad_temporal(raw));
        }
        return Ok((s, e));
    }
    let (s, e, _) = parse_temporal_bounds(trimmed).ok_or_else(|| bad_temporal(raw))?;
    Ok((s, e))
}

pub(crate) fn parse_within_circle(raw: &str) -> Result<WithinCircle, FesError> {
    let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
    if parts.len() != 3 {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid locatable.within '{raw}'; expected lat,lon,radius[km|m|mi]"),
        ));
    }
    let lat: f64 = parts[0].parse().map_err(|_| bad_within(raw))?;
    let lon: f64 = parts[1].parse().map_err(|_| bad_within(raw))?;
    let r_raw = parts[2].to_ascii_lowercase();
    let radius_km: f64 = if let Some(num) = r_raw.strip_suffix("km") {
        num.trim().parse().map_err(|_| bad_within(raw))?
    } else if let Some(num) = r_raw.strip_suffix("mi") {
        num.trim().parse::<f64>().map_err(|_| bad_within(raw))? * 1.609_344
    } else if let Some(num) = r_raw.strip_suffix('m') {
        num.trim().parse::<f64>().map_err(|_| bad_within(raw))? / 1000.0
    } else {
        r_raw.parse().map_err(|_| bad_within(raw))?
    };
    if !lat.is_finite()
        || !lon.is_finite()
        || !radius_km.is_finite()
        || !(-90.0..=90.0).contains(&lat)
        || !(-180.0..=180.0).contains(&lon)
        || radius_km < 0.0
    {
        return Err(bad_within(raw));
    }
    Ok(WithinCircle {
        lat,
        lon,
        radius_km,
    })
}

pub(crate) fn unknown_proto_col(proto: &str, col: &str) -> FesError {
    let allowed: &[&str] = match proto {
        "temporal" => &["overlaps", "start", "end", "slot", "precision", "end_open"],
        "locatable" => &[
            "within",
            "address",
            "country",
            "region",
            "subregion",
            "code",
            "precision",
            "slot",
        ],
        "quantifiable" | "financial" => &[
            "value",
            "value_micros",
            "unit",
            "kind",
            "summable",
            "slot",
            "as_of",
            "period",
            "denominator",
        ],
        "alias" => &["alias", "value"],
        "synthesizing" => &["spoke", "spoke_kb", "spoke_id", "role"],
        "verifiable" => &[
            "state",
            "verdict",
            "target",
            "source_tier",
            "source_ref",
            "as_of",
        ],
        _ => &[],
    };
    let (best, ranked) = if proto == "synthesizing" && col.eq_ignore_ascii_case("source") {
        let mut list = vec![
            "spoke".to_owned(),
            "spoke_kb".to_owned(),
            "spoke_id".to_owned(),
        ];
        list.retain(|c| c != col);
        (Some("spoke".to_owned()), list)
    } else {
        crate::query::validate::rank_close_suggestions(col, allowed)
    };
    let msg = match best {
        Some(ref closest) => {
            format!("unknown {proto} protocol column '{col}'; did you mean '{closest}'?")
        }
        None => format!("unknown {proto} protocol column '{col}'"),
    };
    FesError::new(ErrorCode::InvalidArgument, msg).with_did_you_mean(ranked)
}

pub(crate) fn unsupported_op(target: &str, op: WhereOperator) -> FesError {
    FesError::new(
        ErrorCode::InvalidArgument,
        format!("operator {op:?} is not supported for target '{target}'"),
    )
}

fn bad_temporal(raw: &str) -> FesError {
    FesError::new(
        ErrorCode::InvalidArgument,
        format!("invalid temporal.overlaps range '{raw}'; expected YYYY[-MM[-DD]] or START..END"),
    )
}

fn bad_within(raw: &str) -> FesError {
    FesError::new(
        ErrorCode::InvalidArgument,
        format!("invalid locatable.within '{raw}'; expected valid lat,lon,radius[km|m|mi]"),
    )
}
