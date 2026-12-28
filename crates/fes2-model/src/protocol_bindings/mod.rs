//! The protocol bindings a type declares in `kb.yaml` under `protocols:` (and `slots:`), parsed
//! into one struct per protocol that names the fields the protocol reads.

pub(crate) mod claimable;
pub(crate) mod parse;

use crate::error::{ErrorCode, FesError};
pub use crate::protocol_bindings::claimable::ClaimableBinding;
pub use crate::protocol_bindings::parse::known_slot_keys_for;
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardLaneBinding {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub states: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub include_active_leases: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardGatesBinding {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ready: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub review: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub done: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardBinding {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lanes: Vec<BoardLaneBinding>,
    #[serde(default)]
    pub gates: BoardGatesBinding,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExcludeScalarValue {
    Str(String),
    Bool(bool),
    Num(f64, String),
}

impl ExcludeScalarValue {
    pub fn display(&self) -> String {
        match self {
            Self::Str(s) => s.clone(),
            Self::Bool(b) => b.to_string(),
            Self::Num(_, raw) => raw.clone(),
        }
    }

    pub fn to_json_value(&self) -> serde_json::Value {
        match self {
            Self::Str(s) => serde_json::Value::String(s.clone()),
            Self::Bool(b) => serde_json::Value::Bool(*b),
            Self::Num(n, raw) => raw
                .parse::<i64>()
                .map(|i| serde_json::Value::Number(i.into()))
                .ok()
                .or_else(|| serde_json::Number::from_f64(*n).map(serde_json::Value::Number))
                .unwrap_or_else(|| serde_json::Value::String(raw.clone())),
        }
    }
}

impl Serialize for ExcludeScalarValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json_value().serialize(serializer)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimableParseError {
    pub suffix: String,
    pub did_you_mean: Vec<String>,
}

impl ClaimableParseError {
    pub fn to_fes_error(&self, type_name: &str) -> FesError {
        let mut err = FesError::new(
            ErrorCode::SchemaMismatch,
            format!("type '{type_name}' {}", self.suffix),
        );
        if !self.did_you_mean.is_empty() {
            err = err.with_did_you_mean(self.did_you_mean.clone());
        }
        err
    }
}

/// Strongly-typed `temporal` protocol binding.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TemporalBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    /// Optional list-of-objects field name for per-item projection (`each: claims`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub each: Option<String>,
    /// Optional item filter predicates evaluated when `each` is set (`when: { type: date }`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub when: BTreeMap<String, serde_json::Value>,
    /// True when declared via a YAML mapping or explicit `slots:`; false for bare `temporal: true`.
    #[serde(skip)]
    pub is_mapping: bool,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// Strongly-typed `locatable` protocol binding.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LocatableBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lat: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subregion: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fips: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(skip)]
    pub is_mapping: bool,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// Single slot binding inside `quantifiable` / `financial` (inline, list item, or `each:` item).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QuantitySlotBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind_literal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fiscal_year: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub denominator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub each: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub when: BTreeMap<String, serde_json::Value>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// Strongly-typed `quantifiable` / `financial` protocol binding.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QuantifiableBinding {
    pub inline: Option<QuantitySlotBinding>,
    pub entries: Vec<QuantitySlotBinding>,
    /// `entries` / `figures` / `slots` keys whose value is not a list of bindings, so they index
    /// nothing. `fes lint` reports each one.
    pub unsupported_lists: Vec<String>,
    /// True when declared as a bare YAML sequence (`quantifiable: [{ ... }]`) rather than
    /// `quantifiable: { entries: [{ ... }] }`, which would otherwise drop rows silently.
    pub bare_list: bool,
    pub is_mapping: bool,
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Serialize for QuantifiableBinding {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if !self.is_mapping
            && self.inline.is_none()
            && self.entries.is_empty()
            && self.extra.is_empty()
        {
            return serializer.serialize_bool(true);
        }
        let mut map = serializer.serialize_map(None)?;
        if let Some(inline) = &self.inline {
            let val = serde_json::to_value(inline).map_err(serde::ser::Error::custom)?;
            if let Some(m) = val.as_object() {
                for (ks, v) in m {
                    map.serialize_entry(ks, v)?;
                }
            }
        }
        if !self.entries.is_empty() {
            map.serialize_entry("entries", &self.entries)?;
        }
        for (k, v) in &self.extra {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}

/// Typed endpoint declaration inside `connective` (`from`/`to`/`src`/`dst`/`endpoints`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectiveEndpoint {
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

/// Strongly-typed `connective` protocol binding.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ConnectiveBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epistemic_role: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub symmetric: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<ConnectiveEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<ConnectiveEndpoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub endpoints: Vec<ConnectiveEndpoint>,
    #[serde(skip)]
    pub is_mapping: bool,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// Strongly-typed `identifiable` protocol binding (`scheme -> field_name`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IdentifiableBinding {
    pub schemes: BTreeMap<String, String>,
    pub is_mapping: bool,
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Serialize for IdentifiableBinding {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if !self.is_mapping && self.schemes.is_empty() {
            return serializer.serialize_bool(true);
        }
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry("schemes", &self.schemes)?;
        map.end()
    }
}

/// Strongly-typed `synthesizing` protocol binding.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SynthesizingBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spokes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sources: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<String>,
    #[serde(skip)]
    pub is_mapping: bool,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// Strongly-typed `verifiable` protocol binding.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VerifiableBinding {
    pub is_mapping: bool,
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Serialize for VerifiableBinding {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if !self.is_mapping && self.extra.is_empty() {
            return serializer.serialize_bool(true);
        }
        self.extra.serialize(serializer)
    }
}

/// Strongly-typed container of all protocol bindings attached to a `TypeSpec`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProtocolBindings {
    pub temporal: Option<TemporalBinding>,
    pub locatable: Option<LocatableBinding>,
    pub quantifiable: Option<QuantifiableBinding>,
    pub financial: Option<QuantifiableBinding>,
    pub connective: Option<ConnectiveBinding>,
    pub identifiable: Option<IdentifiableBinding>,
    pub synthesizing: Option<SynthesizingBinding>,
    pub verifiable: Option<VerifiableBinding>,
    pub claimable: Option<ClaimableBinding>,
    pub unknown: BTreeMap<String, serde_json::Value>,
}

impl ProtocolBindings {
    pub fn is_empty(&self) -> bool {
        self.temporal.is_none()
            && self.locatable.is_none()
            && self.quantifiable.is_none()
            && self.financial.is_none()
            && self.connective.is_none()
            && self.identifiable.is_none()
            && self.synthesizing.is_none()
            && self.verifiable.is_none()
            && self.claimable.is_none()
            && self.unknown.is_empty()
    }

    pub fn is_present(&self, key: &str) -> bool {
        match key {
            "temporal" => self.temporal.is_some(),
            "locatable" => self.locatable.is_some(),
            "quantifiable" => self.quantifiable.is_some(),
            "financial" => self.financial.is_some(),
            "connective" => self.connective.is_some(),
            "identifiable" => self.identifiable.is_some(),
            "synthesizing" => self.synthesizing.is_some(),
            "verifiable" => self.verifiable.is_some(),
            "claimable" => self.claimable.is_some(),
            other => self.unknown.get(other).is_some_and(|v| !v.is_null()),
        }
    }

    pub fn is_mapping(&self, key: &str) -> bool {
        match key {
            "temporal" => self.temporal.as_ref().is_some_and(|b| b.is_mapping),
            "locatable" => self.locatable.as_ref().is_some_and(|b| b.is_mapping),
            "quantifiable" => self.quantifiable.as_ref().is_some_and(|b| b.is_mapping),
            "financial" => self.financial.as_ref().is_some_and(|b| b.is_mapping),
            "connective" => self.connective.as_ref().is_some_and(|b| b.is_mapping),
            "identifiable" => self.identifiable.as_ref().is_some_and(|b| b.is_mapping),
            "synthesizing" => self.synthesizing.as_ref().is_some_and(|b| b.is_mapping),
            "verifiable" => self.verifiable.as_ref().is_some_and(|b| b.is_mapping),
            "claimable" => self.claimable.as_ref().is_some_and(|b| b.is_mapping),
            other => self
                .unknown
                .get(other)
                .and_then(serde_json::Value::as_object)
                .is_some(),
        }
    }
}

impl Serialize for ProtocolBindings {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        if let Some(t) = &self.temporal {
            if t.is_mapping {
                map.serialize_entry("temporal", t)?;
            } else {
                map.serialize_entry("temporal", &true)?;
            }
        }
        if let Some(l) = &self.locatable {
            if l.is_mapping {
                map.serialize_entry("locatable", l)?;
            } else {
                map.serialize_entry("locatable", &true)?;
            }
        }
        if let Some(q) = &self.quantifiable {
            map.serialize_entry("quantifiable", q)?;
        }
        if let Some(f) = &self.financial {
            map.serialize_entry("financial", f)?;
        }
        if let Some(c) = &self.connective {
            if c.is_mapping {
                map.serialize_entry("connective", c)?;
            } else {
                map.serialize_entry("connective", &true)?;
            }
        }
        if let Some(idb) = &self.identifiable {
            map.serialize_entry("identifiable", idb)?;
        }
        if let Some(s) = &self.synthesizing {
            if s.is_mapping {
                map.serialize_entry("synthesizing", s)?;
            } else {
                map.serialize_entry("synthesizing", &true)?;
            }
        }
        if let Some(v) = &self.verifiable {
            map.serialize_entry("verifiable", v)?;
        }
        if let Some(cl) = &self.claimable {
            if cl.is_mapping {
                map.serialize_entry("claimable", cl)?;
            } else {
                map.serialize_entry("claimable", &true)?;
            }
        }
        for (k, v) in &self.unknown {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}

fn is_false(v: &bool) -> bool {
    !*v
}
