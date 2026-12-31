//! Splits `--where` clauses into field filters, protocol-table predicates and graph predicates.

use crate::protocol::read::haversine_km;
use crate::query::facets::CandidateRow;
use crate::query::graph::{build_graph_where_plan, is_graph_target, GraphWherePlan};
use crate::query::protocol_sql::{
    parse_overlap_interval, parse_within_circle, push_bool_pred, push_num_pred, push_text_pred,
    push_text_pred_norm, unknown_proto_col, unsupported_op,
};
use crate::query::validate_protocol::{
    is_declared_nested_object_path, is_valid_graph_target, scoped_schema_kbs,
    should_route_proto_col_to_plain,
};
use crate::schema::sql::SqliteIndex;
use crate::sync::entry::sql_err;
use fes2_model::{EntryKey, ErrorCode, FesError, KbSchema, ReadScope, WhereClause, WhereOperator};
use fes2_patch::collapse_ascii_whitespace;
use fes2_protocols::{normalize_address, parse_temporal_bounds};
use rusqlite::{params_from_iter, types::Value as SqlValue};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ProtoTable {
    Quantity,
    Temporal,
    Location,
    Identifier,
    Alias,
    HubSpoke,
    Verification,
}

impl ProtoTable {
    pub(crate) fn sql_table(self) -> &'static str {
        match self {
            Self::Quantity => "idx_quantity",
            Self::Temporal => "idx_temporal",
            Self::Location => "idx_location",
            Self::Identifier => "idx_identifier",
            Self::Alias => "idx_alias",
            Self::HubSpoke => "idx_hub_spoke",
            Self::Verification => "idx_verification",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct WithinCircle {
    pub lat: f64,
    pub lon: f64,
    pub radius_km: f64,
}

#[derive(Debug, Clone)]
pub(crate) struct ProtoGroup {
    pub table: ProtoTable,
    pub slot: Option<String>,
    pub sql_preds: Vec<String>,
    pub args: Vec<SqlValue>,
    pub within: Vec<WithinCircle>,
}

#[derive(Debug, Default)]
pub(crate) struct ProtocolWherePlan {
    groups: BTreeMap<(ProtoTable, Option<String>), ProtoGroup>,
    within_distances: Option<BTreeMap<EntryKey, f64>>,
    pub(crate) graph: GraphWherePlan,
    used_financial_alias: bool,
}

impl ProtocolWherePlan {
    pub(crate) fn has_protocol_groups(&self) -> bool {
        !self.groups.is_empty() || self.within_distances.is_some()
    }

    pub(crate) fn has_graph_predicates(&self) -> bool {
        self.graph.has_predicates
    }

    pub(crate) fn within_distances(&self) -> Option<&BTreeMap<EntryKey, f64>> {
        self.within_distances.as_ref()
    }

    pub(crate) fn quantity_groups(&self) -> Vec<&ProtoGroup> {
        self.groups
            .values()
            .filter(|g| g.table == ProtoTable::Quantity)
            .collect()
    }

    pub(crate) fn sql_pushable_groups(&self) -> Vec<&ProtoGroup> {
        self.groups
            .values()
            .filter(|g| g.within.is_empty() && !g.sql_preds.is_empty())
            .collect()
    }

    pub(crate) fn has_rust_filters(&self) -> bool {
        self.within_distances.is_some()
            || self.graph.has_predicates
            || self.groups.values().any(|g| !g.within.is_empty())
    }

    pub(crate) fn used_tables(&self) -> Vec<(ProtoTable, &'static str)> {
        let mut tables: Vec<ProtoTable> = self.groups.values().map(|g| g.table).collect();
        if self.graph.uses_via_temporal {
            tables.push(ProtoTable::Temporal);
        }
        tables.sort();
        tables.dedup();
        tables
            .into_iter()
            .map(|t| {
                let label = match t {
                    ProtoTable::Quantity if self.used_financial_alias => "financial",
                    ProtoTable::Quantity => "quantifiable",
                    ProtoTable::Temporal => "temporal",
                    ProtoTable::Location => "locatable",
                    ProtoTable::Identifier => "identifiable",
                    ProtoTable::Alias => "alias",
                    ProtoTable::HubSpoke => "synthesizing",
                    ProtoTable::Verification => "verifiable",
                };
                (t, label)
            })
            .collect()
    }
}

pub(crate) fn partition_where_clauses(
    clauses: &[WhereClause],
    index: &SqliteIndex,
    scope: &ReadScope,
    schemas: Option<&BTreeMap<&str, &KbSchema>>,
) -> Result<(Vec<WhereClause>, ProtocolWherePlan), FesError> {
    let mut plain = Vec::new();
    let mut graph_clauses = Vec::new();
    let mut plan = ProtocolWherePlan::default();

    let searched_kbs = scoped_schema_kbs(scope, schemas);

    for clause in clauses {
        let declared_nested =
            is_declared_nested_object_path(&searched_kbs, schemas, &clause.target);
        if is_graph_target(&clause.target) {
            if declared_nested && !is_valid_graph_target(&clause.target) {
                plain.push(clause.clone());
                continue;
            }
            graph_clauses.push(clause);
            continue;
        }
        let parsed_proto = match parse_protocol_target(clause) {
            Ok(v) => v,
            Err(_) if declared_nested => {
                plain.push(clause.clone());
                continue;
            }
            Err(err) => return Err(err),
        };
        let Some((table, slot, col)) = parsed_proto else {
            plain.push(clause.clone());
            continue;
        };
        if declared_nested
            && should_route_proto_col_to_plain(&searched_kbs, schemas, table, &col, clause.op)
        {
            plain.push(clause.clone());
            continue;
        }
        if clause
            .target
            .trim()
            .split_once('.')
            .is_some_and(|(h, _)| h.eq_ignore_ascii_case("financial"))
        {
            plan.used_financial_alias = true;
        }
        let key_discrim =
            if table == ProtoTable::Identifier && !matches!(col.as_str(), "scheme" | "value") {
                Some(col.to_ascii_lowercase())
            } else {
                slot.clone()
            };
        let group = plan
            .groups
            .entry((table, key_discrim))
            .or_insert_with(|| ProtoGroup {
                table,
                slot: slot.clone(),
                sql_preds: Vec::new(),
                args: Vec::new(),
                within: Vec::new(),
            });
        if let Some(s) = slot {
            if !group.sql_preds.iter().any(|p| p == "slot = ?") {
                group.sql_preds.push("slot = ?".to_owned());
                group.args.push(SqlValue::Text(s));
            }
        }
        compile_group_predicate(
            group,
            &col,
            clause,
            index,
            scope,
            &mut plan.within_distances,
        )?;
    }
    plan.graph = build_graph_where_plan(&graph_clauses, index, scope, schemas)?;
    Ok((plain, plan))
}

fn parse_protocol_target(
    clause: &WhereClause,
) -> Result<Option<(ProtoTable, Option<String>, String)>, FesError> {
    let t = clause.target.trim();
    if let Some((head, rest)) = t.split_once('.') {
        let proto = head.to_ascii_lowercase();
        let table = match proto.as_str() {
            "quantifiable" | "financial" => ProtoTable::Quantity,
            "temporal" => ProtoTable::Temporal,
            "locatable" => ProtoTable::Location,
            "identifiable" => ProtoTable::Identifier,
            "alias" | "aliases" => ProtoTable::Alias,
            "synthesizing" => ProtoTable::HubSpoke,
            "verifiable" | "verification" => ProtoTable::Verification,
            _ => return Ok(None),
        };
        let segs: Vec<&str> = rest.split('.').collect();
        let (slot, col) = match segs.as_slice() {
            [s] if !s.is_empty()
                && table == ProtoTable::Temporal
                && clause.op == WhereOperator::Overlaps =>
            {
                (Some((*s).to_owned()), "overlaps".to_owned())
            }
            [s] if !s.is_empty()
                && table == ProtoTable::Location
                && clause.op == WhereOperator::Within =>
            {
                (Some((*s).to_owned()), "within".to_owned())
            }
            [c] if !c.is_empty() => (None, (*c).to_owned()),
            [s, c] if !s.is_empty() && !c.is_empty() => (Some((*s).to_owned()), (*c).to_owned()),
            _ => {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("malformed protocol where target '{t}'"),
                ))
            }
        };
        if slot.is_some()
            && !matches!(
                table,
                ProtoTable::Quantity | ProtoTable::Temporal | ProtoTable::Location
            )
        {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("slot prefix is not supported on target '{t}'"),
            ));
        }
        return Ok(Some((table, slot, col)));
    }
    match t.to_ascii_lowercase().as_str() {
        "temporal" if clause.op == WhereOperator::Overlaps => {
            Ok(Some((ProtoTable::Temporal, None, "overlaps".to_owned())))
        }
        "locatable" if clause.op == WhereOperator::Within => {
            Ok(Some((ProtoTable::Location, None, "within".to_owned())))
        }
        "alias" | "aliases" => Ok(Some((ProtoTable::Alias, None, "value".to_owned()))),
        _ => Ok(None),
    }
}

fn compile_group_predicate(
    group: &mut ProtoGroup,
    col: &str,
    clause: &WhereClause,
    index: &SqliteIndex,
    scope: &ReadScope,
    within_dist: &mut Option<BTreeMap<EntryKey, f64>>,
) -> Result<(), FesError> {
    match group.table {
        ProtoTable::Quantity => compile_quantity_pred(group, col, clause),
        ProtoTable::Temporal => compile_temporal_pred(group, col, clause),
        ProtoTable::Location => {
            compile_location_pred(group, col, clause, index, scope, within_dist)
        }
        ProtoTable::Identifier => compile_identifier_pred(group, col, clause),
        ProtoTable::Alias => compile_alias_pred(group, col, clause),
        ProtoTable::HubSpoke => compile_hub_pred(group, col, clause),
        ProtoTable::Verification => compile_verif_pred(group, col, clause),
    }
}

fn compile_quantity_pred(
    group: &mut ProtoGroup,
    col: &str,
    clause: &WhereClause,
) -> Result<(), FesError> {
    match col {
        "slot" | "as_of" | "period" | "denominator" => push_text_pred(group, col, clause, false),
        "unit" => push_text_pred_norm(group, "unit", clause, |s| s.to_ascii_uppercase()),
        "kind" => push_text_pred_norm(group, "LOWER(kind)", clause, |s| s.to_ascii_lowercase()),
        "summable" => push_bool_pred(group, "summable", clause),
        "value" | "value_micros" => {
            let rhs: f64 = clause
                .value
                .trim()
                .parse()
                .ok()
                .filter(|v: &f64| v.is_finite())
                .ok_or_else(|| {
                    FesError::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "numeric operand required for '{}', got '{}'",
                            clause.target, clause.value
                        ),
                    )
                })?;
            if col == "value" && rhs.abs() <= 9_000_000_000_000.0 {
                let micros = (rhs * 1_000_000.0).round() as i64;
                push_num_pred(
                    group,
                    "value_micros",
                    clause.op,
                    SqlValue::Integer(micros),
                    &clause.target,
                )
            } else if col == "value_micros" {
                let micros = clause.value.trim().parse::<i64>().map_err(|_| {
                    FesError::new(
                        ErrorCode::InvalidArgument,
                        format!("integer operand required for '{}'", clause.target),
                    )
                })?;
                push_num_pred(
                    group,
                    "value_micros",
                    clause.op,
                    SqlValue::Integer(micros),
                    &clause.target,
                )
            } else {
                push_num_pred(
                    group,
                    "value",
                    clause.op,
                    SqlValue::Real(rhs),
                    &clause.target,
                )
            }
        }
        _ => {
            let label = clause
                .target
                .trim()
                .split_once('.')
                .filter(|(h, _)| h.eq_ignore_ascii_case("financial"))
                .map_or("quantifiable", |_| "financial");
            Err(unknown_proto_col(label, col))
        }
    }
}

fn compile_temporal_pred(
    group: &mut ProtoGroup,
    col: &str,
    clause: &WhereClause,
) -> Result<(), FesError> {
    if clause.op == WhereOperator::Overlaps || col == "overlaps" {
        if clause.op != WhereOperator::Overlaps {
            return Err(unsupported_op(&clause.target, clause.op));
        }
        let (q_start, q_end) = parse_overlap_interval(&clause.value)?;
        group
            .sql_preds
            .push("start_s < ? AND end_excl_s > ?".to_owned());
        group.args.push(SqlValue::Integer(q_end));
        group.args.push(SqlValue::Integer(q_start));
        return Ok(());
    }
    match col {
        "slot" | "precision" => push_text_pred(group, col, clause, false),
        "end_open" => push_bool_pred(group, "end_open", clause),
        "start" | "end" => {
            let Some((s, e, _)) = parse_temporal_bounds(&clause.value) else {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "invalid temporal value '{}' for '{}'",
                        clause.value, clause.target
                    ),
                ));
            };
            let (sql_col, bound) = if col == "start" {
                ("start_s", s)
            } else {
                ("end_excl_s", e)
            };
            push_num_pred(
                group,
                sql_col,
                clause.op,
                SqlValue::Integer(bound),
                &clause.target,
            )
        }
        _ => Err(unknown_proto_col("temporal", col)),
    }
}

fn compile_location_pred(
    group: &mut ProtoGroup,
    col: &str,
    clause: &WhereClause,
    index: &SqliteIndex,
    scope: &ReadScope,
    within_dist: &mut Option<BTreeMap<EntryKey, f64>>,
) -> Result<(), FesError> {
    if clause.op == WhereOperator::Within || col == "within" {
        if clause.op != WhereOperator::Within {
            return Err(unsupported_op(&clause.target, clause.op));
        }
        let circle = parse_within_circle(&clause.value)?;
        let hits = index.query_locations_within(scope, circle.lat, circle.lon, circle.radius_km)?;
        let mut map = BTreeMap::new();
        for (kb, id, dist) in hits {
            map.insert(EntryKey::new(kb, id), dist);
        }
        *within_dist = Some(match within_dist.take() {
            None => map,
            Some(prev) => prev
                .into_iter()
                .filter_map(|(k, d1)| map.get(&k).map(|d2| (k, d1.min(*d2))))
                .collect(),
        });
        group.within.push(circle);
        return Ok(());
    }
    match col {
        "address" => push_text_pred_norm(group, "normalized_address", clause, normalize_address),
        "country" | "region" | "subregion" | "code" | "precision" | "slot" => {
            push_text_pred(group, col, clause, true)
        }
        _ => Err(unknown_proto_col("locatable", col)),
    }
}

fn compile_identifier_pred(
    group: &mut ProtoGroup,
    col: &str,
    clause: &WhereClause,
) -> Result<(), FesError> {
    match col {
        "scheme" => push_text_pred_norm(group, "scheme", clause, |s| s.to_ascii_lowercase()),
        "value" => push_text_pred_norm(group, "normalized", clause, |s| {
            collapse_ascii_whitespace(s).to_ascii_uppercase()
        }),
        other => {
            group.sql_preds.push("scheme = ?".to_owned());
            group.args.push(SqlValue::Text(other.to_ascii_lowercase()));
            push_text_pred_norm(group, "normalized", clause, |s| {
                collapse_ascii_whitespace(s).to_ascii_uppercase()
            })
        }
    }
}

fn compile_alias_pred(
    group: &mut ProtoGroup,
    col: &str,
    clause: &WhereClause,
) -> Result<(), FesError> {
    if !matches!(col, "alias" | "value") {
        return Err(unknown_proto_col("alias", col));
    }
    push_text_pred_norm(group, "normalized", clause, |s| {
        collapse_ascii_whitespace(s).to_ascii_lowercase()
    })
}

fn compile_hub_pred(
    group: &mut ProtoGroup,
    col: &str,
    clause: &WhereClause,
) -> Result<(), FesError> {
    match col {
        "spoke" => {
            let v = clause.value.trim();
            if let Some((skb, sid)) = v.split_once(':') {
                let op_eq = match clause.op {
                    WhereOperator::Eq => "(spoke_kb = ? AND spoke_id = ?)",
                    WhereOperator::Ne => "NOT (spoke_kb = ? AND spoke_id = ?)",
                    WhereOperator::Lt
                    | WhereOperator::Lte
                    | WhereOperator::Gt
                    | WhereOperator::Gte
                    | WhereOperator::In
                    | WhereOperator::Within
                    | WhereOperator::Overlaps => {
                        return Err(unsupported_op(&clause.target, clause.op))
                    }
                };
                group.sql_preds.push(op_eq.to_owned());
                group.args.push(SqlValue::Text(skb.trim().to_owned()));
                group.args.push(SqlValue::Text(sid.trim().to_owned()));
                Ok(())
            } else {
                push_text_pred(group, "spoke_id", clause, false)
            }
        }
        "spoke_kb" | "spoke_id" | "role" => push_text_pred(group, col, clause, false),
        _ => Err(unknown_proto_col("synthesizing", col)),
    }
}

fn compile_verif_pred(
    group: &mut ProtoGroup,
    col: &str,
    clause: &WhereClause,
) -> Result<(), FesError> {
    match col {
        "state" | "verdict" | "target" => {
            push_text_pred_norm(group, col, clause, |s| s.to_ascii_lowercase())
        }
        "source_tier" => push_text_pred_norm(group, "UPPER(source_tier)", clause, |s| {
            s.to_ascii_uppercase()
        }),
        "source_ref" | "as_of" => push_text_pred(group, col, clause, false),
        _ => Err(unknown_proto_col("verifiable", col)),
    }
}

pub(crate) fn entry_matches_protocol_plan(
    index: &SqliteIndex,
    cand: &CandidateRow,
    plan: &ProtocolWherePlan,
) -> Result<bool, FesError> {
    if !plan.graph.matches_entry(&cand.kb, &cand.id) {
        return Ok(false);
    }
    if let Some(dist_map) = &plan.within_distances {
        if !dist_map.contains_key(&EntryKey::new(cand.kb.clone(), cand.id.clone())) {
            return Ok(false);
        }
    }
    let conn = index.connection();
    for group in plan.groups.values() {
        if group.within.is_empty() {
            // Pure SQL protocol predicates were already pushed down into SqlFilterPlan.
            continue;
        }
        let needs_geo_check = !group.sql_preds.is_empty() || group.within.len() > 1;
        if !needs_geo_check {
            // Pure single-within query already verified via R*Tree + Haversine in `within_distances`
            continue;
        }
        let mut conds = vec![
            "kb = ?".to_owned(),
            "id = ?".to_owned(),
            "lat IS NOT NULL AND lon IS NOT NULL".to_owned(),
        ];
        let mut args = vec![
            SqlValue::Text(cand.kb.clone()),
            SqlValue::Text(cand.id.clone()),
        ];
        conds.extend(group.sql_preds.iter().cloned());
        args.extend(group.args.iter().cloned());

        let sql = format!(
            "SELECT lat, lon FROM {} WHERE {}",
            group.table.sql_table(),
            conds.join(" AND ")
        );
        let mut stmt = conn.prepare(&sql).map_err(sql_err)?;
        let mut rows = stmt.query(params_from_iter(args)).map_err(sql_err)?;
        let mut matched_row = false;
        while let Some(r) = rows.next().map_err(sql_err)? {
            let rlat: f64 = r.get(0).map_err(sql_err)?;
            let rlon: f64 = r.get(1).map_err(sql_err)?;
            if group
                .within
                .iter()
                .all(|c| haversine_km(c.lat, c.lon, rlat, rlon) <= c.radius_km)
            {
                matched_row = true;
                break;
            }
        }
        if !matched_row {
            return Ok(false);
        }
    }
    Ok(true)
}
