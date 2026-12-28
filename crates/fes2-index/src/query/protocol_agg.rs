//! Sorting and grouping by protocol values: `--sort` on a quantity, a start or end time, or a
//! location, and `--group-by` on a protocol column.

pub(crate) use super::quantity_agg::{
    compute_quantity_aggregations, compute_sql_quantity_aggregations,
};

use crate::query::facets::{cmp_opt_ord, cmp_tie_break, CandidateRow, CustomFacetMap, OrdF64};
use crate::query::protocol::{ProtoGroup, ProtocolWherePlan};
use crate::query::validate_protocol::{
    unsupported_protocol_group_by_error, unsupported_protocol_sort_error,
};
use crate::schema::sql::SqliteIndex;
use crate::sync::entry::sql_err;
use fes2_model::{EntryKey, EpistemicState, ErrorCode, FesError};
use rusqlite::{params_from_iter, types::Value as SqlValue};
use std::collections::BTreeMap;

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
            return Some(Err(unsupported_protocol_sort_error(raw, field_raw)));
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
                    .get(&EntryKey::new(a.kb.clone(), a.id.clone()))
                    .copied()
                    .map(OrdF64);
                let db = dist_map
                    .get(&EntryKey::new(b.kb.clone(), b.id.clone()))
                    .copied()
                    .map(OrdF64);
                cmp_opt_ord(da, db, desc).then_with(|| cmp_tie_break(a, b))
            });
            Ok(())
        }
        ProtocolSortTarget::QuantityValue { slot } => {
            let map = load_quantity_sort_map(index, searched, plan, slot.as_deref(), desc)?;
            filtered.sort_by(|(a, _), (b, _)| {
                let va = map.get(&EntryKey::new(a.kb.clone(), a.id.clone())).copied();
                let vb = map.get(&EntryKey::new(b.kb.clone(), b.id.clone())).copied();
                cmp_opt_ord(va, vb, desc).then_with(|| cmp_tie_break(a, b))
            });
            Ok(())
        }
        ProtocolSortTarget::TemporalStart { slot } | ProtocolSortTarget::TemporalEnd { slot } => {
            let is_end = matches!(target, ProtocolSortTarget::TemporalEnd { .. });
            let map = load_temporal_sort_map(index, searched, slot.as_deref(), is_end, desc)?;
            filtered.sort_by(|(a, _), (b, _)| {
                let va = map.get(&EntryKey::new(a.kb.clone(), a.id.clone())).copied();
                let vb = map.get(&EntryKey::new(b.kb.clone(), b.id.clone())).copied();
                cmp_opt_ord(va, vb, desc).then_with(|| cmp_tie_break(a, b))
            });
            Ok(())
        }
        ProtocolSortTarget::LocationField(col) => {
            let map = load_location_text_sort_map(index, searched, *col, desc)?;
            filtered.sort_by(|(a, _), (b, _)| {
                let va = map
                    .get(&EntryKey::new(a.kb.clone(), a.id.clone()))
                    .map(String::as_str);
                let vb = map
                    .get(&EntryKey::new(b.kb.clone(), b.id.clone()))
                    .map(String::as_str);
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
) -> Result<BTreeMap<EntryKey, i64>, FesError> {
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
        out.insert(EntryKey::new(kb, id), v);
    }
    Ok(out)
}

fn load_temporal_sort_map(
    index: &SqliteIndex,
    searched: &[String],
    slot: Option<&str>,
    is_end: bool,
    desc: bool,
) -> Result<BTreeMap<EntryKey, i64>, FesError> {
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
        out.insert(EntryKey::new(kb, id), v);
    }
    Ok(out)
}

fn load_location_text_sort_map(
    index: &SqliteIndex,
    searched: &[String],
    col: LocSortCol,
    desc: bool,
) -> Result<BTreeMap<EntryKey, String>, FesError> {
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
        out.insert(EntryKey::new(kb, id), v);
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
        "synthesizing.spoke" => ("idx_hub_spoke", "spoke_id"),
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
                    return Err(unsupported_protocol_group_by_error(field));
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
        map.entry(EntryKey::new(kb, id)).or_default().push(val);
    }
    Ok(Some(map))
}

pub(crate) fn append_quantity_group_sql(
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

pub(crate) fn kb_in_sql(count: usize) -> String {
    let placeholders = vec!["?"; count].join(", ");
    format!("kb IN ({placeholders})")
}
