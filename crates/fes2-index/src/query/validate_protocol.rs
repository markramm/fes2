//! Checks on protocol names in `--where`, `--sort` and `--group-by`: whether the column exists,
//! whether any searched KB binds the protocol, and the error to return when not.

use crate::query::protocol::ProtoTable;
use crate::query::protocol_agg::ProtocolSortTarget;
use crate::query::sort::SortSpec;
use crate::query::validate::{
    format_scope_label, rank_close_suggestions, resolve_declared_field_spec,
};
use fes2_model::{ErrorCode, FesError, KbSchema, WhereOperator};
use std::collections::{BTreeMap, BTreeSet};

/// Returns `true` if `target` (a dotted path like `financial.budget`) is declared as a nested
/// `object.properties` field in any searched KB schema.
pub(crate) fn is_declared_nested_object_path(
    searched: &[String],
    schemas: Option<&BTreeMap<&str, &KbSchema>>,
    target: &str,
) -> bool {
    let trimmed = target.trim();
    if !trimmed.contains('.') {
        return false;
    }
    let Some(schemas) = schemas else {
        return false;
    };
    searched.iter().any(|kb| {
        schemas.get(kb.as_str()).is_some_and(|schema| {
            schema
                .types
                .values()
                .any(|ts| resolve_declared_field_spec(&ts.fields, trimmed).is_some())
        })
    })
}

/// Returns `true` if any searched KB binds protocol `table`.
pub(crate) fn any_searched_kb_binds_protocol(
    searched: &[String],
    schemas: Option<&BTreeMap<&str, &KbSchema>>,
    table: ProtoTable,
) -> bool {
    let Some(schemas) = schemas else {
        return true;
    };
    searched.iter().any(|kb| {
        schemas
            .get(kb.as_str())
            .is_some_and(|s| schema_binds_protocol(s, table))
    })
}

pub(crate) fn is_valid_graph_target(target: &str) -> bool {
    let Some((_, rest)) = target.trim().split_once('.') else {
        return false;
    };
    rest.eq_ignore_ascii_case("max_depth")
        || rest.eq_ignore_ascii_case("via.temporal.overlaps")
        || rest.eq_ignore_ascii_case("via.verifiable.state")
        || rest.contains('(')
}

pub(crate) fn scoped_schema_kbs(
    scope: &fes2_model::ReadScope,
    schemas: Option<&BTreeMap<&str, &KbSchema>>,
) -> Vec<String> {
    schemas
        .map(|s| {
            s.keys()
                .filter(|kb| scope.contains(kb))
                .map(|kb| (*kb).to_owned())
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn should_route_proto_col_to_plain(
    searched: &[String],
    schemas: Option<&BTreeMap<&str, &KbSchema>>,
    table: ProtoTable,
    col: &str,
    op: WhereOperator,
) -> bool {
    !is_valid_protocol_where_col(table, col, op)
        || (!matches!(table, ProtoTable::Alias | ProtoTable::Verification)
            && !any_searched_kb_binds_protocol(searched, schemas, table))
}

pub(crate) fn is_valid_protocol_where_col(table: ProtoTable, col: &str, op: WhereOperator) -> bool {
    match table {
        ProtoTable::Quantity => matches!(
            col,
            "slot"
                | "as_of"
                | "period"
                | "denominator"
                | "unit"
                | "kind"
                | "summable"
                | "value"
                | "value_micros"
        ),
        ProtoTable::Temporal => {
            op == WhereOperator::Overlaps
                || matches!(
                    col,
                    "overlaps" | "slot" | "precision" | "end_open" | "start" | "end"
                )
        }
        ProtoTable::Location => {
            op == WhereOperator::Within
                || matches!(
                    col,
                    "within"
                        | "address"
                        | "country"
                        | "region"
                        | "subregion"
                        | "code"
                        | "precision"
                        | "slot"
                )
        }
        ProtoTable::Identifier => true,
        ProtoTable::Alias => matches!(col, "alias" | "value"),
        ProtoTable::HubSpoke => matches!(col, "spoke" | "spoke_kb" | "spoke_id" | "role"),
        ProtoTable::Verification => matches!(
            col,
            "state" | "verdict" | "target" | "source_tier" | "source_ref" | "as_of"
        ),
    }
}

const VALID_PROTOCOL_SORTS: &[&str] = &[
    "quantifiable.value",
    "financial.value",
    "temporal.start",
    "temporal.end",
    "locatable.distance",
    "locatable.address",
    "locatable.country",
    "locatable.region",
];

const VALID_PROTOCOL_GROUPS: &[&str] = &[
    "locatable.address",
    "locatable.country",
    "locatable.region",
    "locatable.precision",
    "quantifiable.unit",
    "quantifiable.kind",
    "financial.unit",
    "financial.kind",
    "temporal.precision",
    "synthesizing.spoke",
    "verifiable.state",
    "verifiable.source_tier",
];

pub(crate) fn unsupported_protocol_sort_error(raw: &str, base: &str) -> FesError {
    let (best, ranked) = rank_close_suggestions(base, VALID_PROTOCOL_SORTS);
    let msg = match best {
        Some(ref closest) => {
            format!("unsupported protocol sort target '{raw}'; did you mean '{closest}'?")
        }
        None => format!("unsupported protocol sort target '{raw}'"),
    };
    FesError::new(ErrorCode::InvalidArgument, msg).with_did_you_mean(ranked)
}

pub(crate) fn unsupported_protocol_group_by_error(field: &str) -> FesError {
    let (best, ranked) = if field.trim().eq_ignore_ascii_case("synthesizing.source") {
        (
            Some("synthesizing.spoke".to_owned()),
            vec!["synthesizing.spoke".to_owned()],
        )
    } else {
        rank_close_suggestions(field, VALID_PROTOCOL_GROUPS)
    };
    let hint = best.map_or_else(String::new, |closest| format!(" did you mean '{closest}'?"));
    let msg = format!(
        "unsupported protocol group_by target '{field}';{hint} supported: {}",
        VALID_PROTOCOL_GROUPS.join(", ")
    );
    FesError::new(ErrorCode::InvalidArgument, msg).with_did_you_mean(ranked)
}

pub(crate) fn parse_protocol_group_by_table_with_schemas(
    field: &str,
    searched: &[String],
    schemas: Option<&BTreeMap<&str, &KbSchema>>,
) -> Result<Option<(ProtoTable, &'static str)>, FesError> {
    let declared_nested = is_declared_nested_object_path(searched, schemas, field);
    match parse_protocol_group_by_table(field) {
        Ok(Some((table, label))) => {
            if declared_nested
                && !matches!(table, ProtoTable::Alias | ProtoTable::Verification)
                && !any_searched_kb_binds_protocol(searched, schemas, table)
            {
                return Ok(None);
            }
            Ok(Some((table, label)))
        }
        Ok(None) => Ok(None),
        Err(err) => {
            if declared_nested {
                Ok(None)
            } else {
                Err(err)
            }
        }
    }
}

pub(crate) fn protocol_sort_target_table(target: &ProtocolSortTarget) -> ProtoTable {
    match target {
        ProtocolSortTarget::QuantityValue { .. } => ProtoTable::Quantity,
        ProtocolSortTarget::TemporalStart { .. } | ProtocolSortTarget::TemporalEnd { .. } => {
            ProtoTable::Temporal
        }
        ProtocolSortTarget::LocationDistance | ProtocolSortTarget::LocationField(_) => {
            ProtoTable::Location
        }
    }
}

pub(crate) fn parse_protocol_group_by_table(
    field: &str,
) -> Result<Option<(ProtoTable, &'static str)>, FesError> {
    let trimmed = field.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "locatable.address" | "locatable.country" | "locatable.region" | "locatable.precision" => {
            Ok(Some((ProtoTable::Location, "locatable")))
        }
        "quantifiable.unit" | "quantifiable.kind" => {
            Ok(Some((ProtoTable::Quantity, "quantifiable")))
        }
        "financial.unit" | "financial.kind" => Ok(Some((ProtoTable::Quantity, "financial"))),
        "temporal.precision" => Ok(Some((ProtoTable::Temporal, "temporal"))),
        "synthesizing.spoke" => Ok(Some((ProtoTable::HubSpoke, "synthesizing"))),
        "verifiable.state"
        | "verification.state"
        | "verifiable.source_tier"
        | "verification.source_tier" => Ok(Some((ProtoTable::Verification, "verifiable"))),
        _ => {
            let is_proto = trimmed.split_once('.').is_some_and(|(proto, _)| {
                matches!(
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
                )
            });
            if is_proto {
                return Err(unsupported_protocol_group_by_error(field));
            }
            Ok(None)
        }
    }
}

pub(crate) fn sort_spec_protocol_table(
    spec: &SortSpec,
    raw_sort: Option<&str>,
) -> Option<(ProtoTable, &'static str)> {
    let SortSpec::Protocol { target, .. } = spec else {
        return None;
    };
    Some(match target {
        ProtocolSortTarget::QuantityValue { .. } => {
            let is_fin = raw_sort.is_some_and(|raw| {
                let s = raw
                    .trim()
                    .trim_start_matches('-')
                    .trim_start_matches("asc:")
                    .trim_start_matches("desc:")
                    .trim();
                s.split_once('.')
                    .is_some_and(|(h, _)| h.eq_ignore_ascii_case("financial"))
            });
            (
                ProtoTable::Quantity,
                if is_fin { "financial" } else { "quantifiable" },
            )
        }
        ProtocolSortTarget::TemporalStart { .. } | ProtocolSortTarget::TemporalEnd { .. } => {
            (ProtoTable::Temporal, "temporal")
        }
        ProtocolSortTarget::LocationDistance | ProtocolSortTarget::LocationField(_) => {
            (ProtoTable::Location, "locatable")
        }
    })
}

pub(crate) fn add_protocol_prefix_candidates(
    searched: &[String],
    schemas: &BTreeMap<&str, &KbSchema>,
    rest: &str,
    pool: &mut BTreeSet<String>,
) {
    let candidate_tables = [
        (ProtoTable::Temporal, "temporal"),
        (ProtoTable::Location, "locatable"),
        (ProtoTable::Quantity, "quantifiable"),
        (ProtoTable::Quantity, "financial"),
        (ProtoTable::Identifier, "identifiable"),
        (ProtoTable::HubSpoke, "synthesizing"),
        (ProtoTable::Verification, "verifiable"),
        (ProtoTable::Alias, "alias"),
    ];
    for (table, prefix) in candidate_tables {
        let available = matches!(table, ProtoTable::Verification | ProtoTable::Alias)
            || searched.iter().any(|kb| {
                schemas
                    .get(kb.as_str())
                    .is_some_and(|s| schema_binds_protocol(s, table))
            });
        if available && !rest.is_empty() {
            pool.insert(format!("{prefix}.{rest}"));
        }
    }
}

pub(crate) fn validate_protocol_bound(
    searched: &[String],
    schemas: &BTreeMap<&str, &KbSchema>,
    table: ProtoTable,
    label: &str,
    partial_notes: &mut Vec<String>,
) -> Result<(), FesError> {
    if matches!(table, ProtoTable::Alias | ProtoTable::Verification) {
        return Ok(());
    }
    let mut bound_kbs = Vec::new();
    let mut unbound_kbs = Vec::new();
    for kb in searched {
        let is_bound = schemas
            .get(kb.as_str())
            .is_some_and(|schema| schema_binds_protocol(schema, table));
        if is_bound {
            bound_kbs.push(kb.as_str());
        } else {
            unbound_kbs.push(kb.as_str());
        }
    }
    if bound_kbs.is_empty() {
        let scope_label = format_scope_label(searched);
        let suggestion = match table {
            ProtoTable::Temporal => "Bind `protocols: { temporal: { point: date } }` (or `{ start: ..., end: ... }`) in kb.yaml, or filter with `since`/`until` or `date>=...`.".to_owned(),
            ProtoTable::Quantity => "Declare `protocols: { quantifiable: ... }` (or `financial`) on a type in kb.yaml, or inspect bound protocols in the KB schema.".to_owned(),
            ProtoTable::Location | ProtoTable::Identifier | ProtoTable::HubSpoke => format!(
                "Declare `protocols: {{ {label}: ... }}` on a type in kb.yaml, or inspect bound protocols in the KB schema."
            ),
            ProtoTable::Alias | ProtoTable::Verification => String::new(),
        };
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("no type in {scope_label} binds the '{label}' protocol"),
        )
        .with_suggestion(suggestion));
    }
    if !unbound_kbs.is_empty() {
        let note = format!(
            "protocol:{label} (not bound in KB(s): {})",
            unbound_kbs.join(", ")
        );
        if !partial_notes.contains(&note) {
            partial_notes.push(note);
        }
    }
    Ok(())
}

pub(crate) fn schema_binds_protocol(schema: &KbSchema, table: ProtoTable) -> bool {
    match table {
        ProtoTable::Temporal => schema
            .types
            .values()
            .any(|ts| ts.binds_protocol_present("temporal")),
        ProtoTable::Location => schema
            .types
            .values()
            .any(|ts| ts.binds_protocol_present("locatable")),
        ProtoTable::Quantity => schema.types.values().any(|ts| {
            ts.binds_protocol_present("quantifiable") || ts.binds_protocol_present("financial")
        }),
        ProtoTable::Identifier => schema
            .types
            .values()
            .any(|ts| ts.binds_protocol_present("identifiable")),
        ProtoTable::HubSpoke => schema
            .types
            .values()
            .any(|ts| ts.binds_protocol_present("synthesizing")),
        ProtoTable::Alias | ProtoTable::Verification => true,
    }
}
