//! Totals over the quantities of matched entries: count, sum, average, minimum and maximum for
//! each `(unit, kind)` pair, so amounts in different units are never added together.

use crate::query::facets::CandidateRow;
use crate::query::protocol::ProtocolWherePlan;
use crate::query::protocol_agg::{append_quantity_group_sql, kb_in_sql};
use crate::query::sql::SqlFilterPlan;
use crate::schema::sql::SqliteIndex;
use crate::sync::entry::sql_err;
use fes2_model::{EntryKey, EpistemicState, FesError, QuantityAggregation};
use rusqlite::{params_from_iter, types::Value as SqlValue};
use std::collections::{BTreeMap, BTreeSet};

struct AggAccum {
    unit: String,
    kind: String,
    count: usize,
    entries: BTreeSet<EntryKey>,
    sum_micros: i128,
    min_micros: i64,
    max_micros: i64,
}

/// Fast indexed check returning `true` if any KB in `searched` has at least one summable quantity row.
pub(crate) fn has_summable_quantities_in_kbs(
    index: &SqliteIndex,
    searched: &[String],
) -> Result<bool, FesError> {
    if searched.is_empty() {
        return Ok(false);
    }
    let in_sql = kb_in_sql(searched.len());
    let sql = format!("SELECT 1 FROM idx_quantity WHERE {in_sql} AND summable = 1 LIMIT 1");
    let args: Vec<SqlValue> = searched.iter().cloned().map(SqlValue::Text).collect();
    match index
        .connection()
        .query_row(&sql, params_from_iter(args), |_| Ok(true))
    {
        Ok(_) => Ok(true),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
        Err(err) => Err(sql_err(err)),
    }
}

/// Computes `(unit, kind)`-partitioned rollups over matched entries' `summable` rows in a single
/// bulk SQL query instead of per-entry N+1 lookups. See ADR-0007 §4.
pub(crate) fn compute_quantity_aggregations(
    index: &SqliteIndex,
    searched: &[String],
    filtered: &[(CandidateRow, Option<EpistemicState>)],
    plan: &ProtocolWherePlan,
) -> Result<BTreeMap<String, QuantityAggregation>, FesError> {
    if filtered.is_empty()
        || searched.is_empty()
        || !has_summable_quantities_in_kbs(index, searched)?
    {
        return Ok(BTreeMap::new());
    }
    let matched_keys: std::collections::HashSet<(&str, &str)> = filtered
        .iter()
        .map(|(c, _)| (c.kb.as_str(), c.id.as_str()))
        .collect();
    let groups = plan.quantity_groups();
    let mut conds = vec![kb_in_sql(searched.len()), "summable = 1".to_owned()];
    let mut args: Vec<SqlValue> = searched.iter().cloned().map(SqlValue::Text).collect();
    append_quantity_group_sql(&groups, &mut conds, &mut args);
    let sql = format!(
        "SELECT kb, id, value_micros, unit, kind FROM idx_quantity WHERE {}",
        conds.join(" AND ")
    );
    let mut stmt = index.connection().prepare(&sql).map_err(sql_err)?;
    let mut accums: BTreeMap<String, AggAccum> = BTreeMap::new();

    let rows = stmt
        .query_map(params_from_iter(args), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .map_err(sql_err)?;
    for row in rows {
        let (kb, id, micros, unit, kind) = row.map_err(sql_err)?;
        if !matched_keys.contains(&(kb.as_str(), id.as_str())) {
            continue;
        }
        let key = format!("{unit}:{kind}");
        let entry = accums.entry(key).or_insert_with(|| AggAccum {
            unit,
            kind,
            count: 0,
            entries: BTreeSet::new(),
            sum_micros: 0,
            min_micros: micros,
            max_micros: micros,
        });
        entry.count += 1;
        entry.entries.insert(EntryKey::new(kb, id));
        entry.sum_micros += i128::from(micros);
        entry.min_micros = entry.min_micros.min(micros);
        entry.max_micros = entry.max_micros.max(micros);
    }

    let mut out = BTreeMap::new();
    for (key, acc) in accums {
        out.insert(
            key,
            build_quantity_agg(
                acc.unit,
                acc.kind,
                acc.count,
                acc.entries.len(),
                acc.sum_micros,
                (acc.min_micros, acc.max_micros),
            ),
        );
    }
    Ok(out)
}

/// Computes `(unit, kind)`-partitioned rollups over all entries matching `sql_plan` directly in SQLite
/// so non-text SQL `LIMIT/OFFSET` fast paging stays active without materializing all candidates in Rust.
pub(crate) fn compute_sql_quantity_aggregations(
    index: &SqliteIndex,
    searched: &[String],
    total_matched: usize,
    sql_plan: &SqlFilterPlan,
    proto_plan: &ProtocolWherePlan,
) -> Result<BTreeMap<String, QuantityAggregation>, FesError> {
    if total_matched == 0
        || searched.is_empty()
        || !has_summable_quantities_in_kbs(index, searched)?
    {
        return Ok(BTreeMap::new());
    }
    let groups = proto_plan.quantity_groups();
    let mut q_conds = vec![kb_in_sql(searched.len()), "summable = 1".to_owned()];
    let mut q_args: Vec<SqlValue> = searched.iter().cloned().map(SqlValue::Text).collect();
    append_quantity_group_sql(&groups, &mut q_conds, &mut q_args);

    let cte = sql_plan.cte_prefix();
    let where_sql = sql_plan.where_sql();
    let sql = format!(
        "{cte}
         SELECT
             q.unit,
             q.kind,
             COUNT(*),
             COUNT(DISTINCT CAST(LENGTH(q.kb) AS TEXT) || ':' || q.kb || ':' || q.id),
             SUM(q.value_micros / 1000000000),
             SUM(q.value_micros % 1000000000),
             MIN(q.value_micros),
             MAX(q.value_micros)
         FROM idx_entry e
         JOIN (
             SELECT kb, id, value_micros, unit, kind
             FROM idx_quantity
             WHERE {}
         ) q ON q.kb = e.kb AND q.id = e.id
         WHERE {where_sql}
         GROUP BY q.unit, q.kind",
        q_conds.join(" AND ")
    );
    let mut args =
        Vec::with_capacity(sql_plan.cte_args().len() + q_args.len() + sql_plan.filter_args().len());
    args.extend(sql_plan.cte_args().iter().cloned());
    args.extend(q_args);
    args.extend(sql_plan.filter_args().iter().cloned());

    let mut stmt = index.connection().prepare(&sql).map_err(sql_err)?;
    let rows = stmt
        .query_map(params_from_iter(args), |r| {
            let unit: String = r.get(0)?;
            let kind: String = r.get(1)?;
            let count = usize::try_from(r.get::<_, i64>(2)?).unwrap_or(0);
            let entry_count = usize::try_from(r.get::<_, i64>(3)?).unwrap_or(0);
            let sum_hi: i64 = r.get(4)?;
            let sum_lo: i64 = r.get(5)?;
            let min_micros: i64 = r.get(6)?;
            let max_micros: i64 = r.get(7)?;
            let sum_i128 = i128::from(sum_hi) * 1_000_000_000_i128 + i128::from(sum_lo);
            Ok((
                format!("{unit}:{kind}"),
                build_quantity_agg(
                    unit,
                    kind,
                    count,
                    entry_count,
                    sum_i128,
                    (min_micros, max_micros),
                ),
            ))
        })
        .map_err(sql_err)?;

    let mut out = BTreeMap::new();
    for row in rows {
        let (key, agg) = row.map_err(sql_err)?;
        out.insert(key, agg);
    }
    Ok(out)
}

fn build_quantity_agg(
    unit: String,
    kind: String,
    count: usize,
    entry_count: usize,
    sum_i128: i128,
    (min_micros, max_micros): (i64, i64),
) -> QuantityAggregation {
    let sum_micros = sum_i128.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
    let sum = (sum_i128 as f64) / 1_000_000.0;
    let avg = ((sum_i128 as f64) / (count.max(1) as f64)) / 1_000_000.0;
    QuantityAggregation {
        unit,
        kind,
        count,
        entry_count,
        sum_micros,
        sum,
        avg,
        min_micros,
        min: (min_micros as f64) / 1_000_000.0,
        max_micros,
        max: (max_micros as f64) / 1_000_000.0,
    }
}
