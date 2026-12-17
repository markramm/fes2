use crate::query_facets::{cmp_opt_ord, cmp_tie_break, CandidateRow, CustomFacetMap, OrdF64};
use crate::query_protocol::{ProtoGroup, ProtocolWherePlan};
use crate::schema_sql::SqliteIndex;
use crate::sync_entry::sql_err;
use fes2_model::{EpistemicState, ErrorCode, FesError, QuantityAggregation};
use rusqlite::{params_from_iter, types::Value as SqlValue};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LocSortCol {
    Address,
    Country,
    Region,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProtocolSortTarget {
    QuantityValue { slot: Option<String> },
    TemporalStart { slot: Option<String> },
    TemporalEnd { slot: Option<String> },
    LocationDistance,
    LocationField(LocSortCol),
}

pub(crate) fn parse_protocol_sort(
    raw: &str,
) -> Option<Result<(ProtocolSortTarget, bool), FesError>> {
    let trimmed = raw.trim();
    let (field_raw, dir_override) = split_sort_direction(trimmed);
    let (head_raw, rest_raw) = field_raw.split_once('.')?;
    let head = head_raw.to_ascii_lowercase();
    if !matches!(
        head.as_str(),
        "quantifiable" | "financial" | "temporal" | "locatable"
    ) {
        return None;
    }
    let segs: Vec<&str> = rest_raw.split('.').collect();
    let (target, default_desc) = match (head.as_str(), segs.as_slice()) {
        ("quantifiable" | "financial", [col]) if col.eq_ignore_ascii_case("value") => {
            (ProtocolSortTarget::QuantityValue { slot: None }, true)
        }
        ("quantifiable" | "financial", [s, col])
            if !s.is_empty() && col.eq_ignore_ascii_case("value") =>
        {
            (
                ProtocolSortTarget::QuantityValue {
                    slot: Some((*s).to_owned()),
                },
                true,
            )
        }
        ("temporal", [col]) if col.eq_ignore_ascii_case("start") => {
            (ProtocolSortTarget::TemporalStart { slot: None }, true)
        }
        ("temporal", [s, col]) if !s.is_empty() && col.eq_ignore_ascii_case("start") => (
            ProtocolSortTarget::TemporalStart {
                slot: Some((*s).to_owned()),
            },
            true,
        ),
        ("temporal", [col]) if col.eq_ignore_ascii_case("end") => {
            (ProtocolSortTarget::TemporalEnd { slot: None }, true)
        }
        ("temporal", [s, col]) if !s.is_empty() && col.eq_ignore_ascii_case("end") => (
            ProtocolSortTarget::TemporalEnd {
                slot: Some((*s).to_owned()),
            },
            true,
        ),
        ("locatable", [col]) if col.eq_ignore_ascii_case("distance") => {
            (ProtocolSortTarget::LocationDistance, false)
        }
        ("locatable", [col]) if col.eq_ignore_ascii_case("address") => (
            ProtocolSortTarget::LocationField(LocSortCol::Address),
            false,
        ),
        ("locatable", [col]) if col.eq_ignore_ascii_case("country") => (
            ProtocolSortTarget::LocationField(LocSortCol::Country),
            false,
        ),
        ("locatable", [col]) if col.eq_ignore_ascii_case("region") => {
            (ProtocolSortTarget::LocationField(LocSortCol::Region), false)
        }
        _ => {
            return Some(Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("unsupported protocol sort target '{raw}'"),
            )));
        }
    };
    Some(Ok((target, dir_override.unwrap_or(default_desc))))
}

fn split_sort_direction(raw: &str) -> (&str, Option<bool>) {
    if let Some(rest) = raw.strip_prefix('-') {
        return (rest.trim(), Some(true));
    }
    if let Some(rest) = raw.strip_prefix("asc:") {
        return (rest.trim(), Some(false));
    }
    if let Some(rest) = raw.strip_prefix("desc:") {
        return (rest.trim(), Some(true));
    }
    if let Some(base) = raw.strip_suffix(":asc") {
        return (base.trim(), Some(false));
    }
    if let Some(base) = raw.strip_suffix(":desc") {
        return (base.trim(), Some(true));
    }
    (raw, None)
}

pub(crate) fn sort_by_protocol(
    index: &SqliteIndex,
    searched: &[String],
    plan: &ProtocolWherePlan,
    target: &ProtocolSortTarget,
    desc: bool,
    filtered: &mut [(CandidateRow, Option<EpistemicState>)],
) -> Result<(), FesError> {
    if searched.is_empty() || filtered.is_empty() {
        return Ok(());
    }
    match target {
        ProtocolSortTarget::LocationDistance => {
            let Some(dist_map) = plan.within_distances() else {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    "sorting by locatable.distance requires a locatable.within predicate",
                ));
            };
            filtered.sort_by(|(a, _), (b, _)| {
                let da = dist_map
                    .get(&(a.kb.clone(), a.id.clone()))
                    .copied()
                    .map(OrdF64);
                let db = dist_map
                    .get(&(b.kb.clone(), b.id.clone()))
                    .copied()
                    .map(OrdF64);
                cmp_opt_ord(da, db, desc).then_with(|| cmp_tie_break(a, b))
            });
            Ok(())
        }
        ProtocolSortTarget::QuantityValue { slot } => {
            let map = load_quantity_sort_map(index, searched, plan, slot.as_deref(), desc)?;
            filtered.sort_by(|(a, _), (b, _)| {
                let va = map.get(&(a.kb.clone(), a.id.clone())).copied();
                let vb = map.get(&(b.kb.clone(), b.id.clone())).copied();
                cmp_opt_ord(va, vb, desc).then_with(|| cmp_tie_break(a, b))
            });
            Ok(())
        }
        ProtocolSortTarget::TemporalStart { slot } | ProtocolSortTarget::TemporalEnd { slot } => {
            let is_end = matches!(target, ProtocolSortTarget::TemporalEnd { .. });
            let map = load_temporal_sort_map(index, searched, slot.as_deref(), is_end, desc)?;
            filtered.sort_by(|(a, _), (b, _)| {
                let va = map.get(&(a.kb.clone(), a.id.clone())).copied();
                let vb = map.get(&(b.kb.clone(), b.id.clone())).copied();
                cmp_opt_ord(va, vb, desc).then_with(|| cmp_tie_break(a, b))
            });
            Ok(())
        }
        ProtocolSortTarget::LocationField(col) => {
            let map = load_location_text_sort_map(index, searched, *col, desc)?;
            filtered.sort_by(|(a, _), (b, _)| {
                let va = map.get(&(a.kb.clone(), a.id.clone())).map(String::as_str);
                let vb = map.get(&(b.kb.clone(), b.id.clone())).map(String::as_str);
                cmp_opt_ord(va, vb, desc).then_with(|| cmp_tie_break(a, b))
            });
            Ok(())
        }
    }
}

fn load_quantity_sort_map(
    index: &SqliteIndex,
    searched: &[String],
    plan: &ProtocolWherePlan,
    slot: Option<&str>,
    desc: bool,
) -> Result<BTreeMap<(String, String), i64>, FesError> {
    let mut conds = vec![kb_in_sql(searched.len())];
    let mut args: Vec<SqlValue> = searched.iter().cloned().map(SqlValue::Text).collect();
    if let Some(s) = slot {
        conds.push("slot = ?".to_owned());
        args.push(SqlValue::Text(s.to_owned()));
    }
    let all_groups = plan.quantity_groups();
    let groups: Vec<&ProtoGroup> = match slot {
        Some(s) => all_groups
            .into_iter()
            .filter(|g| g.slot.is_none() || g.slot.as_deref() == Some(s))
            .collect(),
        None => all_groups,
    };
    append_quantity_group_sql(&groups, &mut conds, &mut args);

    let agg_fn = if desc {
        "MAX(value_micros)"
    } else {
        "MIN(value_micros)"
    };
    let sql = format!(
        "SELECT kb, id, {agg_fn} FROM idx_quantity WHERE {} GROUP BY kb, id",
        conds.join(" AND ")
    );
    let mut stmt = index.connection().prepare(&sql).map_err(sql_err)?;
    let mut out = BTreeMap::new();
    let rows = stmt
        .query_map(params_from_iter(args), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(sql_err)?;
    for row in rows {
        let (kb, id, v) = row.map_err(sql_err)?;
        out.insert((kb, id), v);
    }
    Ok(out)
}

fn load_temporal_sort_map(
    index: &SqliteIndex,
    searched: &[String],
    slot: Option<&str>,
    is_end: bool,
    desc: bool,
) -> Result<BTreeMap<(String, String), i64>, FesError> {
    let mut conds = vec![kb_in_sql(searched.len())];
    let mut args: Vec<SqlValue> = searched.iter().cloned().map(SqlValue::Text).collect();
    if let Some(s) = slot {
        conds.push("slot = ?".to_owned());
        args.push(SqlValue::Text(s.to_owned()));
    }
    let col = if is_end { "end_excl_s" } else { "start_s" };
    let agg_fn = if desc {
        format!("MAX({col})")
    } else {
        format!("MIN({col})")
    };
    let sql = format!(
        "SELECT kb, id, {agg_fn} FROM idx_temporal WHERE {} GROUP BY kb, id",
        conds.join(" AND ")
    );
    let mut stmt = index.connection().prepare(&sql).map_err(sql_err)?;
    let mut out = BTreeMap::new();
    let rows = stmt
        .query_map(params_from_iter(args), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(sql_err)?;
    for row in rows {
        let (kb, id, v) = row.map_err(sql_err)?;
        out.insert((kb, id), v);
    }
    Ok(out)
}

fn load_location_text_sort_map(
    index: &SqliteIndex,
    searched: &[String],
    col: LocSortCol,
    desc: bool,
) -> Result<BTreeMap<(String, String), String>, FesError> {
    let col_name = match col {
        LocSortCol::Address => "normalized_address",
        LocSortCol::Country => "country",
        LocSortCol::Region => "region",
    };
    let in_sql = kb_in_sql(searched.len());
    let args: Vec<SqlValue> = searched.iter().cloned().map(SqlValue::Text).collect();
    let agg_fn = if desc {
        format!("MAX({col_name})")
    } else {
        format!("MIN({col_name})")
    };
    let sql = format!(
        "SELECT kb, id, {agg_fn} FROM idx_location WHERE {in_sql} AND {col_name} IS NOT NULL AND {col_name} != '' GROUP BY kb, id"
    );
    let mut stmt = index.connection().prepare(&sql).map_err(sql_err)?;
    let mut out = BTreeMap::new();
    let rows = stmt
        .query_map(params_from_iter(args), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(sql_err)?;
    for row in rows {
        let (kb, id, v) = row.map_err(sql_err)?;
        out.insert((kb, id), v);
    }
    Ok(out)
}

pub(crate) fn load_protocol_facet_map(
    index: &SqliteIndex,
    searched: &[String],
    field: &str,
) -> Result<Option<CustomFacetMap>, FesError> {
    let trimmed = field.trim();
    let (table, col) = match trimmed.to_ascii_lowercase().as_str() {
        "locatable.address" => ("idx_location", "normalized_address"),
        "locatable.country" => ("idx_location", "country"),
        "locatable.region" => ("idx_location", "region"),
        "locatable.precision" => ("idx_location", "precision"),
        "quantifiable.unit" | "financial.unit" => ("idx_quantity", "unit"),
        "quantifiable.kind" | "financial.kind" => ("idx_quantity", "kind"),
        "temporal.precision" => ("idx_temporal", "precision"),
        "verifiable.state" | "verification.state" => ("idx_verification", "state"),
        "verifiable.source_tier" | "verification.source_tier" => {
            ("idx_verification", "source_tier")
        }
        _ => {
            if let Some((proto, _)) = trimmed.split_once('.') {
                if matches!(
                    proto.to_ascii_lowercase().as_str(),
                    "locatable"
                        | "quantifiable"
                        | "financial"
                        | "temporal"
                        | "identifiable"
                        | "alias"
                        | "aliases"
                        | "synthesizing"
                        | "verifiable"
                        | "verification"
                ) {
                    return Err(FesError::new(
                        ErrorCode::InvalidArgument,
                        format!("unsupported protocol group_by target '{field}'"),
                    ));
                }
            }
            return Ok(None);
        }
    };
    if searched.is_empty() {
        return Ok(Some(BTreeMap::new()));
    }
    let in_sql = kb_in_sql(searched.len());
    let args: Vec<SqlValue> = searched.iter().cloned().map(SqlValue::Text).collect();
    let sql = format!(
        "SELECT DISTINCT kb, id, {col} FROM {table} WHERE {in_sql} AND {col} IS NOT NULL AND {col} != ''"
    );
    let mut stmt = index.connection().prepare(&sql).map_err(sql_err)?;
    let mut map: CustomFacetMap = BTreeMap::new();
    let rows = stmt
        .query_map(params_from_iter(args), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(sql_err)?;
    for row in rows {
        let (kb, id, val) = row.map_err(sql_err)?;
        map.entry((kb, id)).or_default().push(val);
    }
    Ok(Some(map))
}

struct AggAccum {
    unit: String,
    kind: String,
    count: usize,
    entries: BTreeSet<(String, String)>,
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

/// Computes `(unit, kind)`-partitioned rollups over matched entries' `summable` rows (ADR-0007 §4)
/// in a single bulk SQL query instead of per-entry N+1 lookups.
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
        entry.entries.insert((kb, id));
        entry.sum_micros += i128::from(micros);
        entry.min_micros = entry.min_micros.min(micros);
        entry.max_micros = entry.max_micros.max(micros);
    }

    let mut out = BTreeMap::new();
    for (key, acc) in accums {
        let sum_micros = acc
            .sum_micros
            .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
        let sum = (acc.sum_micros as f64) / 1_000_000.0;
        let avg = ((acc.sum_micros as f64) / (acc.count as f64)) / 1_000_000.0;
        out.insert(
            key,
            QuantityAggregation {
                unit: acc.unit,
                kind: acc.kind,
                count: acc.count,
                entry_count: acc.entries.len(),
                sum_micros,
                sum,
                avg,
                min_micros: acc.min_micros,
                min: (acc.min_micros as f64) / 1_000_000.0,
                max_micros: acc.max_micros,
                max: (acc.max_micros as f64) / 1_000_000.0,
            },
        );
    }
    Ok(out)
}

fn append_quantity_group_sql(
    groups: &[&ProtoGroup],
    conds: &mut Vec<String>,
    args: &mut Vec<SqlValue>,
) {
    if groups.is_empty() {
        return;
    }
    let mut branches = Vec::new();
    for g in groups {
        if !g.sql_preds.is_empty() {
            branches.push(format!("({})", g.sql_preds.join(" AND ")));
            args.extend(g.args.iter().cloned());
        }
    }
    if !branches.is_empty() {
        conds.push(format!("({})", branches.join(" OR ")));
    }
}

fn kb_in_sql(count: usize) -> String {
    let placeholders = vec!["?"; count].join(", ");
    format!("kb IN ({placeholders})")
}
