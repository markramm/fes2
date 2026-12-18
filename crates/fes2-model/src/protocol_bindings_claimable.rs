//! Strongly-typed `claimable` protocol binding structs and YAML parser.

use crate::protocol_bindings::{
    BoardBinding, BoardGatesBinding, BoardLaneBinding, ClaimableParseError, ExcludeScalarValue,
};
use serde::Serialize;
use serde_yaml::{Mapping, Value as YamlValue};
use std::collections::BTreeMap;

pub(crate) const ALLOWED_CLAIMABLE_KEYS: &[&str] = &[
    "state",
    "assignee",
    "priority",
    "rank",
    "blocked_by",
    "parked_awaiting",
    "retest_after",
    "dispatchable_states",
    "effective_in_progress_state",
    "review_state",
    "approved_state",
    "board",
    "write_through",
    "claimed_state",
    "release_state",
    "default_ttl_secs",
    "claimable_states",
    "allow_reclaim_in_progress",
    "exclude_id_prefixes",
    "exclude_types",
    "exclude_assignees",
    "exclude_if_present",
    "exclude_blocked",
    "exclude_fields",
    "ask",
    "ask_for",
    "ask_kind",
    "park_until",
    "ask_fields",
];
pub(crate) const ALLOWED_BOARD_GATE_KEYS: &[&str] = &["ready", "review", "done"];
pub(crate) const ALLOWED_ASK_FIELD_KEYS: &[&str] = &["for", "kind", "park_until", "expires"];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClaimableBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parked_awaiting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retest_after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_for: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub park_until: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ask_fields: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dispatchable_states: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_in_progress_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<BoardBinding>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub write_through: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_ttl_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub claimable_states: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_reclaim_in_progress: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_id_prefixes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_types: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_assignees: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_if_present: Vec<String>,
    #[serde(skip_serializing_if = "is_true")]
    pub exclude_blocked: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exclude_fields: BTreeMap<String, Vec<ExcludeScalarValue>>,
    #[serde(skip)]
    pub is_mapping: bool,
    #[serde(skip)]
    pub parse_errors: Vec<ClaimableParseError>,
}

impl Default for ClaimableBinding {
    fn default() -> Self {
        Self {
            state: None,
            assignee: None,
            priority: None,
            rank: None,
            blocked_by: None,
            parked_awaiting: None,
            retest_after: None,
            ask: None,
            ask_for: None,
            ask_kind: None,
            park_until: None,
            ask_fields: BTreeMap::new(),
            dispatchable_states: Vec::new(),
            effective_in_progress_state: None,
            review_state: None,
            approved_state: None,
            board: None,
            write_through: false,
            claimed_state: None,
            release_state: None,
            default_ttl_secs: None,
            claimable_states: Vec::new(),
            allow_reclaim_in_progress: false,
            exclude_id_prefixes: Vec::new(),
            exclude_types: Vec::new(),
            exclude_assignees: Vec::new(),
            exclude_if_present: Vec::new(),
            exclude_blocked: true,
            exclude_fields: BTreeMap::new(),
            is_mapping: false,
            parse_errors: Vec::new(),
        }
    }
}

pub(crate) fn parse_claimable(val: &YamlValue) -> ClaimableBinding {
    let Some(map) = val.as_mapping() else {
        return ClaimableBinding {
            is_mapping: false,
            ..ClaimableBinding::default()
        };
    };
    let mut errs = Vec::new();
    check_known_claimable_keys(map, &mut errs);

    let default_ttl_secs = map
        .get(YamlValue::String("default_ttl_secs".to_owned()))
        .and_then(|v| {
            v.as_u64().or_else(|| {
                errs.push(err_only(
                    "protocols.claimable.default_ttl_secs must be a positive integer",
                ));
                None
            })
        });
    let dispatchable_states = map
        .get(YamlValue::String("dispatchable_states".to_owned()))
        .and_then(YamlValue::as_sequence)
        .map(|seq| {
            seq.iter()
                .filter_map(YamlValue::as_str)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    ClaimableBinding {
        state: opt_trimmed(map, "state"),
        assignee: opt_trimmed(map, "assignee"),
        priority: opt_trimmed(map, "priority"),
        rank: opt_trimmed(map, "rank"),
        blocked_by: opt_trimmed(map, "blocked_by"),
        parked_awaiting: parse_non_empty_str(map, "parked_awaiting", &mut errs),
        retest_after: parse_non_empty_str(map, "retest_after", &mut errs),
        ask: parse_non_empty_str(map, "ask", &mut errs),
        ask_for: parse_non_empty_str(map, "ask_for", &mut errs),
        ask_kind: parse_non_empty_str(map, "ask_kind", &mut errs),
        park_until: parse_non_empty_str(map, "park_until", &mut errs),
        ask_fields: parse_ask_fields(map, &mut errs),
        dispatchable_states,
        effective_in_progress_state: opt_trimmed(map, "effective_in_progress_state"),
        review_state: opt_trimmed(map, "review_state"),
        approved_state: opt_trimmed(map, "approved_state"),
        board: parse_board(map, &mut errs),
        write_through: parse_bool(map, "write_through", false, &mut errs),
        claimed_state: parse_non_empty_str(map, "claimed_state", &mut errs),
        release_state: parse_non_empty_str(map, "release_state", &mut errs),
        default_ttl_secs,
        claimable_states: parse_str_list(map, "claimable_states", &mut errs),
        allow_reclaim_in_progress: parse_bool(map, "allow_reclaim_in_progress", false, &mut errs),
        exclude_id_prefixes: parse_str_list(map, "exclude_id_prefixes", &mut errs),
        exclude_types: parse_str_list(map, "exclude_types", &mut errs),
        exclude_assignees: parse_str_list(map, "exclude_assignees", &mut errs),
        exclude_if_present: parse_str_list(map, "exclude_if_present", &mut errs),
        exclude_blocked: parse_bool(map, "exclude_blocked", true, &mut errs),
        exclude_fields: parse_exclude_fields(map, &mut errs),
        is_mapping: true,
        parse_errors: errs,
    }
}

fn check_known_claimable_keys(map: &Mapping, errs: &mut Vec<ClaimableParseError>) {
    for (k, _) in map {
        match k.as_str() {
            None => errs.push(err_only("protocols.claimable keys must be strings")),
            Some(ks) if !ALLOWED_CLAIMABLE_KEYS.contains(&ks) => errs.push(ClaimableParseError {
                suffix: format!(
                    "protocols.claimable contains unknown key '{ks}'; allowed keys: {}",
                    ALLOWED_CLAIMABLE_KEYS.join(", ")
                ),
                did_you_mean: ALLOWED_CLAIMABLE_KEYS
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect(),
            }),
            Some(_) => {}
        }
    }
}

fn err_only(msg: impl Into<String>) -> ClaimableParseError {
    ClaimableParseError {
        suffix: msg.into(),
        did_you_mean: Vec::new(),
    }
}

fn opt_trimmed(map: &Mapping, key: &str) -> Option<String> {
    map.get(YamlValue::String(key.to_owned()))
        .and_then(YamlValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn parse_bool(
    map: &Mapping,
    key: &str,
    default: bool,
    errs: &mut Vec<ClaimableParseError>,
) -> bool {
    let Some(val) = map.get(YamlValue::String(key.to_owned())) else {
        return default;
    };
    val.as_bool().unwrap_or_else(|| {
        errs.push(err_only(format!(
            "protocols.claimable.{key} must be a boolean"
        )));
        default
    })
}

fn parse_non_empty_str(
    map: &Mapping,
    key: &str,
    errs: &mut Vec<ClaimableParseError>,
) -> Option<String> {
    let val = map.get(YamlValue::String(key.to_owned()))?;
    match val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => Some(s.to_owned()),
        None => {
            errs.push(err_only(format!(
                "protocols.claimable.{key} must be a non-empty string"
            )));
            None
        }
    }
}

fn parse_str_list(map: &Mapping, key: &str, errs: &mut Vec<ClaimableParseError>) -> Vec<String> {
    let Some(val) = map.get(YamlValue::String(key.to_owned())) else {
        return Vec::new();
    };
    let Some(seq) = val.as_sequence() else {
        errs.push(err_only(format!(
            "protocols.claimable.{key} must be a list of strings"
        )));
        return Vec::new();
    };
    let mut out = Vec::with_capacity(seq.len());
    for item in seq {
        match item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => out.push(s.to_owned()),
            None => errs.push(err_only(format!(
                "protocols.claimable.{key} entries must be non-empty strings"
            ))),
        }
    }
    out
}

fn yaml_to_exclude_scalar(v: &YamlValue) -> Option<ExcludeScalarValue> {
    match v {
        YamlValue::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| ExcludeScalarValue::Str(t.to_owned()))
        }
        YamlValue::Bool(b) => Some(ExcludeScalarValue::Bool(*b)),
        YamlValue::Number(n) => n
            .as_f64()
            .map(|f| ExcludeScalarValue::Num(f, n.to_string())),
        YamlValue::Null | YamlValue::Sequence(_) | YamlValue::Mapping(_) | YamlValue::Tagged(_) => {
            None
        }
    }
}

fn parse_exclude_fields(
    map: &Mapping,
    errs: &mut Vec<ClaimableParseError>,
) -> BTreeMap<String, Vec<ExcludeScalarValue>> {
    let mut out = BTreeMap::new();
    let Some(ef_val) = map.get(YamlValue::String("exclude_fields".to_owned())) else {
        return out;
    };
    let Some(ef_map) = ef_val.as_mapping() else {
        errs.push(err_only(
            "protocols.claimable.exclude_fields must be a mapping of field name to scalar or list of scalars",
        ));
        return out;
    };
    for (k, v) in ef_map {
        let Some(field) = k.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            errs.push(err_only(
                "protocols.claimable.exclude_fields keys must be non-empty strings",
            ));
            continue;
        };
        match v {
            YamlValue::Sequence(seq) => {
                let parsed: Vec<ExcludeScalarValue> =
                    seq.iter().filter_map(yaml_to_exclude_scalar).collect();
                if seq.is_empty() || parsed.len() != seq.len() {
                    errs.push(err_only(format!(
                        "protocols.claimable.exclude_fields.{field} must be a non-empty list of scalars (string, bool, or number)"
                    )));
                } else {
                    out.insert(field.to_owned(), parsed);
                }
            }
            YamlValue::String(_) | YamlValue::Bool(_) | YamlValue::Number(_) => {
                match yaml_to_exclude_scalar(v) {
                    Some(sc) => {
                        out.insert(field.to_owned(), vec![sc]);
                    }
                    None => errs.push(err_only(format!(
                        "protocols.claimable.exclude_fields.{field} must be a non-empty scalar (string, bool, or number)"
                    ))),
                }
            }
            YamlValue::Null | YamlValue::Mapping(_) | YamlValue::Tagged(_) => {
                errs.push(err_only(format!(
                    "protocols.claimable.exclude_fields.{field} must be a scalar or list of scalars"
                )));
            }
        }
    }
    out
}

fn parse_ask_fields(
    map: &Mapping,
    errs: &mut Vec<ClaimableParseError>,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(af_val) = map.get(YamlValue::String("ask_fields".to_owned())) else {
        return out;
    };
    let Some(af_map) = af_val.as_mapping() else {
        errs.push(err_only(format!(
            "protocols.claimable.ask_fields must be a mapping (allowed keys: {})",
            ALLOWED_ASK_FIELD_KEYS.join(", ")
        )));
        return out;
    };
    for (k, v) in af_map {
        let Some(ks) = k.as_str() else {
            errs.push(err_only(format!(
                "protocols.claimable.ask_fields keys must be strings (allowed keys: {})",
                ALLOWED_ASK_FIELD_KEYS.join(", ")
            )));
            continue;
        };
        if !ALLOWED_ASK_FIELD_KEYS.contains(&ks) {
            errs.push(ClaimableParseError {
                suffix: format!(
                    "protocols.claimable.ask_fields contains unknown key '{ks}'; allowed keys: {}",
                    ALLOWED_ASK_FIELD_KEYS.join(", ")
                ),
                did_you_mean: ALLOWED_ASK_FIELD_KEYS
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect(),
            });
            continue;
        }
        match v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            Some(vs) => {
                out.insert(ks.to_owned(), vs.to_owned());
            }
            None => errs.push(err_only(format!(
                "protocols.claimable.ask_fields.{ks} must be a non-empty string"
            ))),
        }
    }
    out
}

fn parse_board(map: &Mapping, errs: &mut Vec<ClaimableParseError>) -> Option<BoardBinding> {
    let board = map
        .get(YamlValue::String("board".to_owned()))
        .and_then(YamlValue::as_mapping)?;
    let lanes = parse_board_lanes(board);
    let gates = parse_board_gates(board, errs);
    Some(BoardBinding { lanes, gates })
}

fn parse_board_lanes(board: &Mapping) -> Vec<BoardLaneBinding> {
    let Some(lanes_seq) = board
        .get(YamlValue::String("lanes".to_owned()))
        .and_then(YamlValue::as_sequence)
    else {
        return Vec::new();
    };
    let mut lanes = Vec::new();
    for item in lanes_seq {
        let Some(lmap) = item.as_mapping() else {
            continue;
        };
        let Some(name) = lmap
            .get(YamlValue::String("name".to_owned()))
            .and_then(YamlValue::as_str)
            .map(str::to_owned)
        else {
            continue;
        };
        let states = lmap
            .get(YamlValue::String("states".to_owned()))
            .and_then(YamlValue::as_sequence)
            .map(|seq| {
                seq.iter()
                    .filter_map(YamlValue::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let include_active_leases = lmap
            .get(YamlValue::String("include_active_leases".to_owned()))
            .and_then(YamlValue::as_bool)
            .unwrap_or(false);
        lanes.push(BoardLaneBinding {
            name,
            states,
            include_active_leases,
        });
    }
    lanes
}

fn parse_board_gates(board: &Mapping, errs: &mut Vec<ClaimableParseError>) -> BoardGatesBinding {
    let mut gates = BoardGatesBinding::default();
    let Some(gates_val) = board.get(YamlValue::String("gates".to_owned())) else {
        return gates;
    };
    let Some(gates_map) = gates_val.as_mapping() else {
        errs.push(err_only(format!(
            "protocols.claimable.board.gates must be a mapping (allowed keys: {})",
            ALLOWED_BOARD_GATE_KEYS.join(", ")
        )));
        return gates;
    };
    for (k, v) in gates_map {
        let Some(ks) = k.as_str() else {
            errs.push(err_only(format!(
                "protocols.claimable.board.gates keys must be strings (allowed keys: {})",
                ALLOWED_BOARD_GATE_KEYS.join(", ")
            )));
            continue;
        };
        if !ALLOWED_BOARD_GATE_KEYS.contains(&ks) {
            errs.push(ClaimableParseError {
                suffix: format!(
                    "protocols.claimable.board.gates contains unknown key '{ks}'; allowed keys: {}",
                    ALLOWED_BOARD_GATE_KEYS.join(", ")
                ),
                did_you_mean: ALLOWED_BOARD_GATE_KEYS
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect(),
            });
            continue;
        }
        let Some(seq) = v.as_sequence() else {
            errs.push(err_only(format!(
                "protocols.claimable.board.gates.{ks} must be a list of gate predicates"
            )));
            continue;
        };
        let mut list = Vec::with_capacity(seq.len());
        for item in seq {
            match item.as_str() {
                Some(s) if !s.trim().is_empty() => list.push(s.to_owned()),
                _ => errs.push(err_only(format!(
                    "protocols.claimable.board.gates.{ks} entries must be non-empty strings"
                ))),
            }
        }
        match ks {
            "ready" => gates.ready = list,
            "review" => gates.review = list,
            "done" => gates.done = list,
            _ => {}
        }
    }
    gates
}

fn is_true(v: &bool) -> bool {
    *v
}

fn is_false(v: &bool) -> bool {
    !*v
}
