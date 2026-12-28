//! The row types a projection produces, one per protocol table in the index, and the context
//! used to evaluate verification records.

pub use crate::project::connective::EdgeRow;
use fes2_model::{EpistemicPolicySpec, SupersededLayerIndex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemporalRow {
    pub kb: String,
    pub id: String,
    pub slot: String,
    pub start_s: i64,
    pub end_excl_s: i64,
    pub end_open: bool,
    pub precision: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LocationRow {
    pub kb: String,
    pub id: String,
    pub slot: String,
    pub precision: String,
    pub country: Option<String>,
    pub region: Option<String>,
    pub subregion: Option<String>,
    pub code: Option<String>,
    pub normalized_address: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub min_lat: Option<f64>,
    pub max_lat: Option<f64>,
    pub min_lon: Option<f64>,
    pub max_lon: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QuantityRow {
    pub kb: String,
    pub id: String,
    pub slot: String,
    pub value: f64,
    pub value_micros: i64,
    pub unit: String,
    pub kind: String,
    pub summable: bool,
    pub as_of: Option<String>,
    pub period: Option<String>,
    pub denominator: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentifierRow {
    pub kb: String,
    pub id: String,
    pub scheme: String,
    pub value: String,
    pub normalized: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasRow {
    pub kb: String,
    pub id: String,
    pub alias: String,
    pub normalized: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubSpokeRow {
    pub kb: String,
    pub id: String,
    pub spoke_kb: String,
    pub spoke_id: String,
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationRow {
    pub kb: String,
    pub id: String,
    pub record_id: String,
    pub target: String,
    pub verdict: Option<String>,
    pub source_tier: Option<String>,
    pub source_ref: Option<String>,
    pub source_hash: Option<String>,
    pub layer_hash: Option<String>,
    pub as_of: Option<String>,
    pub state: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProtocolProjections {
    pub temporal: Vec<TemporalRow>,
    pub locations: Vec<LocationRow>,
    pub quantities: Vec<QuantityRow>,
    pub identifiers: Vec<IdentifierRow>,
    pub aliases: Vec<AliasRow>,
    pub hub_spokes: Vec<HubSpokeRow>,
    pub verifications: Vec<VerificationRow>,
    pub edges: Vec<EdgeRow>,
}

/// Policy and optional library KB name list used when evaluating verification records.
#[derive(Debug, Clone, Copy)]
pub struct VerificationEvalContext<'a> {
    pub policy: &'a EpistemicPolicySpec,
    pub known_kbs: Option<&'a [String]>,
    pub superseded_layers: Option<&'a SupersededLayerIndex>,
}
