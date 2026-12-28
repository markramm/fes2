//! A type's protocol bindings as `fes schema` and `fes orient` report them, and the map from
//! each field name to the protocols that use it.

use crate::protocol_bindings::ProtocolBindings;
use crate::schema::{FieldSpec, TypeSpec};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

fn default_true() -> bool {
    true
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Resolved `protocols.claimable` configuration surfaced by `fes schema` and `fes orient`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ClaimableProtocolSummary {
    pub state: String,
    pub assignee: String,
    pub priority: String,
    pub rank: String,
    pub blocked_by: String,
    pub parked_awaiting: String,
    pub retest_after: String,
    pub ask: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dispatchable_states: Vec<String>,
    pub effective_in_progress_state: String,
    pub review_state: String,
    pub approved_state: String,
    #[serde(default)]
    pub write_through: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "crate::json_schema::nullable_u64_schema")]
    pub default_ttl_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub claimable_states: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_reclaim_in_progress: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_for: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub park_until: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ask_fields: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_id_prefixes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_types: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_assignees: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_if_present: Vec<String>,
    #[serde(default = "default_true")]
    pub exclude_blocked: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exclude_fields: BTreeMap<String, Vec<serde_json::Value>>,
}

/// Structured protocol bindings surfaced on `KbTypeSummary` in `fes schema` and `fes orient`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TypeProtocolsSummary {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bound: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimable: Option<ClaimableProtocolSummary>,
}

impl TypeSpec {
    /// Returns `true` when `protocols.<key>` is declared as a YAML mapping (or via `slots:`) on this type.
    pub fn binds_protocol_mapping(&self, key: &str) -> bool {
        self.protocols.is_mapping(key)
    }

    /// Returns `true` when `protocols.<key>` is declared with any active value on this type.
    pub fn binds_protocol_present(&self, key: &str) -> bool {
        self.protocols.is_present(key)
    }

    /// Returns the projected `connective` relation name if this type binds `protocols.connective` as a mapping.
    pub fn connective_relation_name(&self, type_name: &str) -> Option<String> {
        let conn = self.protocols.connective.as_ref()?;
        if !conn.is_mapping {
            return None;
        }
        let rel = conn
            .relation
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(type_name);
        Some(rel.to_owned())
    }
}

impl ProtocolBindings {
    /// Collects `field_name -> [protocol_names]` for schema inspection rendering (`fes schema`).
    pub fn bound_field_names(
        &self,
        declared_fields: &BTreeMap<String, FieldSpec>,
    ) -> BTreeMap<String, Vec<String>> {
        let mut by_field: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        collect_temporal_locatable_fields(self, declared_fields, &mut by_field);
        collect_qty_ident_conn_fields(self, declared_fields, &mut by_field);
        collect_claimable_fields(self, declared_fields, &mut by_field);
        by_field
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect()
    }
}

fn add_declared(
    declared: &BTreeMap<String, FieldSpec>,
    out: &mut BTreeMap<String, BTreeSet<String>>,
    proto: &str,
    fname: &str,
) {
    if declared.contains_key(fname) {
        out.entry(fname.to_owned())
            .or_default()
            .insert(proto.to_owned());
    }
}

fn collect_temporal_locatable_fields(
    b: &ProtocolBindings,
    declared: &BTreeMap<String, FieldSpec>,
    out: &mut BTreeMap<String, BTreeSet<String>>,
) {
    if let Some(t) = &b.temporal {
        if t.is_mapping {
            for f in [&t.point, &t.start, &t.end, &t.each].into_iter().flatten() {
                add_declared(declared, out, "temporal", f);
            }
        } else {
            for f in ["date", "start_date", "end_date"] {
                add_declared(declared, out, "temporal", f);
            }
        }
    }
    if let Some(l) = &b.locatable {
        if l.is_mapping {
            for f in [
                &l.lat,
                &l.lon,
                &l.place,
                &l.country,
                &l.region,
                &l.subregion,
                &l.code,
                &l.state,
                &l.fips,
                &l.address,
            ]
            .into_iter()
            .flatten()
            {
                add_declared(declared, out, "locatable", f);
            }
        } else {
            for f in ["lat", "lon", "location", "address"] {
                add_declared(declared, out, "locatable", f);
            }
        }
    }
}

fn collect_qty_ident_conn_fields(
    b: &ProtocolBindings,
    declared: &BTreeMap<String, FieldSpec>,
    out: &mut BTreeMap<String, BTreeSet<String>>,
) {
    for (proto, qb_opt) in [
        ("quantifiable", &b.quantifiable),
        ("financial", &b.financial),
    ] {
        if let Some(q) = qb_opt {
            if q.is_mapping {
                for s in q.inline.iter().chain(q.entries.iter()) {
                    for f in [
                        &s.value,
                        &s.amount,
                        &s.unit,
                        &s.currency,
                        &s.kind,
                        &s.as_of,
                        &s.period,
                        &s.fiscal_year,
                        &s.denominator,
                        &s.each,
                    ]
                    .into_iter()
                    .flatten()
                    {
                        add_declared(declared, out, proto, f);
                    }
                }
            } else {
                for f in ["value", "amount", "unit", "currency"] {
                    add_declared(declared, out, proto, f);
                }
            }
        }
    }
    if let Some(idb) = &b.identifiable {
        if idb.is_mapping {
            for f in idb.schemes.values() {
                add_declared(declared, out, "identifiable", f);
            }
        } else {
            for f in ["canonical_id", "external_id"] {
                add_declared(declared, out, "identifiable", f);
            }
        }
    }
    if let Some(c) = &b.connective {
        if c.is_mapping {
            for ep in c.from.iter().chain(c.to.iter()).chain(c.endpoints.iter()) {
                add_declared(declared, out, "connective", &ep.field);
            }
            if let Some(w) = &c.weight {
                add_declared(declared, out, "connective", w);
            }
        }
    }
    if let Some(s) = &b.synthesizing {
        if s.is_mapping {
            for f in [&s.spokes, &s.sources, &s.inputs].into_iter().flatten() {
                add_declared(declared, out, "synthesizing", f);
            }
        }
    }
}

fn collect_claimable_fields(
    b: &ProtocolBindings,
    declared: &BTreeMap<String, FieldSpec>,
    out: &mut BTreeMap<String, BTreeSet<String>>,
) {
    let Some(cl) = &b.claimable else {
        return;
    };
    if cl.is_mapping {
        for f in [
            &cl.state,
            &cl.assignee,
            &cl.priority,
            &cl.rank,
            &cl.blocked_by,
            &cl.parked_awaiting,
            &cl.retest_after,
            &cl.ask,
            &cl.ask_for,
            &cl.ask_kind,
            &cl.park_until,
        ]
        .into_iter()
        .flatten()
        {
            add_declared(declared, out, "claimable", f);
        }
        for f in cl.ask_fields.values() {
            add_declared(declared, out, "claimable", f);
        }
    } else {
        for f in [
            "status",
            "priority",
            "rank",
            "assignee",
            "blocked_by",
            "parked_awaiting",
            "retest_after",
            "ask",
        ] {
            add_declared(declared, out, "claimable", f);
        }
    }
}
