use crate::epistemic::EpistemicState;
use crate::error::{ErrorCode, FesError};
use crate::meta::MetaRecord;
use crate::outcome::Outcome;
use crate::where_clause::WhereClause;
use chrono::{DateTime, NaiveDate, Utc};
use schemars::JsonSchema;
use serde::ser::{SerializeMap, SerializeStruct};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// Authentication channel asserting the caller's identity (ADR-0009 §1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    Local,
    Token,
    Remote,
}

/// Authenticated or local caller context passed into `Engine::execute_as`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Principal {
    pub actor: String,
    pub auth_mode: AuthMode,
}

impl Principal {
    pub fn local(actor: impl Into<String>) -> Self {
        Self {
            actor: actor.into(),
            auth_mode: AuthMode::Local,
        }
    }

    pub fn local_default() -> Self {
        Self::local("agent")
    }

    pub fn token(actor: impl Into<String>) -> Self {
        Self {
            actor: actor.into(),
            auth_mode: AuthMode::Token,
        }
    }
}

/// Ephemeral worker claim lease stored strictly in SQLite WAL (ADR-0001 §1, ADR-0002 §2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LeaseRecord {
    pub kb: String,
    pub id: String,
    pub worker_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub claimed_at: DateTime<Utc>,
    pub heartbeat_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

fn default_queue_limit() -> usize {
    25
}

fn default_lease_ttl_secs() -> u64 {
    1800
}

fn deserialize_ttl_secs<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<u64>::deserialize(deserializer)?.unwrap_or_else(default_lease_ttl_secs))
}

fn default_true() -> bool {
    true
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueBoardRequest {
    #[serde(default)]
    pub kb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub summary: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub include_settled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueReadyRequest {
    #[serde(default)]
    pub kb: Option<String>,
    #[serde(default = "default_queue_limit")]
    pub limit: usize,
    #[serde(default, skip_serializing_if = "is_false")]
    pub include_future_retest: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entry_types: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub where_clauses: Vec<WhereClause>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_prefixes: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub leaf_only: bool,
}

impl Default for QueueReadyRequest {
    fn default() -> Self {
        Self {
            kb: None,
            limit: default_queue_limit(),
            include_future_retest: false,
            entry_types: Vec::new(),
            tags: Vec::new(),
            where_clauses: Vec::new(),
            exclude_prefixes: Vec::new(),
            leaf_only: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueClaimRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    pub worker_id: String,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(
        default = "default_lease_ttl_secs",
        deserialize_with = "deserialize_ttl_secs"
    )]
    #[schemars(schema_with = "crate::json_schema::nullable_u64_schema")]
    pub ttl_secs: u64,
    #[serde(default)]
    pub durable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueHeartbeatRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    pub worker_id: String,
    #[serde(
        default = "default_lease_ttl_secs",
        deserialize_with = "deserialize_ttl_secs"
    )]
    #[schemars(schema_with = "crate::json_schema::nullable_u64_schema")]
    pub ttl_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueReleaseRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub worker_id: Option<String>,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueTransitionRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    pub to_status: String,
    #[serde(default)]
    pub worker_id: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub expect_hash: Option<String>,
    #[serde(default = "default_true")]
    pub release_lease: bool,
    #[serde(default)]
    pub force: bool,
}

fn is_strict_iso_date(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
}

fn parse_since_str(raw: &str) -> Result<DateTime<Utc>, String> {
    let trimmed = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Ok(dt.with_timezone(&Utc));
    }
    if is_strict_iso_date(trimmed) {
        if let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
            if let Some(naive_dt) = date.and_hms_opt(0, 0, 0) {
                return Ok(naive_dt.and_utc());
            }
        }
    }
    Err(format!(
        "invalid --since timestamp '{raw}'; expected YYYY-MM-DD or RFC3339 timestamp (e.g. 2026-12-17 or 2026-12-17T00:00:00Z)"
    ))
}

fn deserialize_optional_since<'de, D>(deserializer: D) -> Result<Option<DateTime<Utc>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let opt = Option::<String>::deserialize(deserializer)?;
    match opt {
        None => Ok(None),
        Some(raw) => parse_since_str(&raw)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueuePulseRequest {
    #[serde(default)]
    pub kb: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_since")]
    #[schemars(schema_with = "crate::json_schema::optional_since_schema")]
    pub since: Option<DateTime<Utc>>,
    #[serde(default = "default_queue_limit")]
    pub limit: usize,
}

impl QueuePulseRequest {
    pub fn parse_since(raw: &str) -> Result<DateTime<Utc>, FesError> {
        parse_since_str(raw).map_err(|msg| FesError::new(ErrorCode::InvalidArgument, msg))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CommitRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub ids: Vec<String>,
    pub message: String,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct QueueItem {
    pub entry_ref: String,
    pub kb: String,
    pub id: String,
    pub title: String,
    pub entry_type: String,
    pub disk_status: String,
    pub effective_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub blocked: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub parked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parked_awaiting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retest_after: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<LeaseRecord>,
    pub epistemic_state: EpistemicState,
}

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct QueueBoardOutcome {
    pub library: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lane_order: Vec<String>,
    pub lanes: BTreeMap<String, Vec<QueueItem>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lane_totals: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub summary: bool,
    pub active_leases: Vec<LeaseRecord>,
    pub ready_count: usize,
    pub proposed_count: usize,
}

impl QueueBoardOutcome {
    /// Returns board lanes in declared `lane_order`, followed by any remaining lanes in sorted order.
    pub fn ordered_lanes(&self) -> Vec<(&str, &[QueueItem])> {
        let mut out = Vec::with_capacity(self.lanes.len());
        let mut seen = HashSet::with_capacity(self.lanes.len());
        for name in &self.lane_order {
            if let Some(items) = self.lanes.get(name) {
                if seen.insert(name.as_str()) {
                    out.push((name.as_str(), items.as_slice()));
                }
            }
        }
        for (name, items) in &self.lanes {
            if seen.insert(name.as_str()) {
                out.push((name.as_str(), items.as_slice()));
            }
        }
        out
    }
}

struct OrderedLanesMap<'a>(&'a QueueBoardOutcome);

impl Serialize for OrderedLanesMap<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let ordered = self.0.ordered_lanes();
        let mut map = serializer.serialize_map(Some(ordered.len()))?;
        for (lane, items) in ordered {
            map.serialize_entry(lane, items)?;
        }
        map.end()
    }
}

impl Serialize for QueueBoardOutcome {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut field_count = 5;
        if !self.lane_order.is_empty() {
            field_count += 1;
        }
        if !self.lane_totals.is_empty() {
            field_count += 1;
        }
        if self.summary {
            field_count += 1;
        }
        let mut state = serializer.serialize_struct("QueueBoardOutcome", field_count)?;
        state.serialize_field("library", &self.library)?;
        if !self.lane_order.is_empty() {
            state.serialize_field("lane_order", &self.lane_order)?;
        }
        state.serialize_field("lanes", &OrderedLanesMap(self))?;
        if !self.lane_totals.is_empty() {
            state.serialize_field("lane_totals", &self.lane_totals)?;
        }
        if self.summary {
            state.serialize_field("summary", &self.summary)?;
        }
        state.serialize_field("active_leases", &self.active_leases)?;
        state.serialize_field("ready_count", &self.ready_count)?;
        state.serialize_field("proposed_count", &self.proposed_count)?;
        state.end()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct QueueReadyOutcome {
    pub library: String,
    pub total_ready: usize,
    pub items: Vec<QueueItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LeaseOutcome {
    pub library: String,
    pub kb: String,
    pub id: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<LeaseRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PulseEvent {
    pub kb: String,
    pub id: String,
    pub entry_ref: String,
    pub record: MetaRecord,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct QueuePulseOutcome {
    pub library: String,
    pub active_leases: Vec<LeaseRecord>,
    pub proposed: Vec<QueueItem>,
    pub recent_meta: Vec<PulseEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CommitOutcome {
    pub library: String,
    pub repo_root: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    pub committed_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub committed_kbs: Vec<String>,
    pub dry_run: bool,
}

/// Tagged RPC / daemon response envelope wrapping `Outcome` or `FesError` (ADR-0009 §1).
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct RpcEnvelope {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Outcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<FesError>,
}

impl RpcEnvelope {
    pub fn success(outcome: Outcome) -> Self {
        let kind = outcome.kind_name().to_owned();
        Self {
            ok: true,
            kind: Some(kind),
            result: Some(outcome),
            error: None,
        }
    }

    pub fn failure(err: FesError) -> Self {
        Self {
            ok: false,
            kind: None,
            result: None,
            error: Some(err),
        }
    }

    pub fn from_json_str(raw: &str) -> Result<Self, FesError> {
        #[derive(Deserialize)]
        struct RawEnvelope {
            ok: bool,
            kind: Option<String>,
            result: Option<serde_json::Value>,
            error: Option<FesError>,
        }
        let parsed: RawEnvelope = serde_json::from_str(raw).map_err(|err| {
            FesError::new(
                crate::error::ErrorCode::InvalidArgument,
                format!("invalid RPC envelope JSON: {err}"),
            )
        })?;
        if parsed.ok {
            let kind = parsed.kind.ok_or_else(|| {
                FesError::new(
                    crate::error::ErrorCode::InvalidArgument,
                    "RPC success envelope missing 'kind'",
                )
            })?;
            let result_val = parsed.result.ok_or_else(|| {
                FesError::new(
                    crate::error::ErrorCode::InvalidArgument,
                    "RPC success envelope missing 'result'",
                )
            })?;
            let outcome = Outcome::from_tagged_value(&kind, result_val)?;
            Ok(Self::success(outcome))
        } else {
            let err = parsed.error.ok_or_else(|| {
                FesError::new(
                    crate::error::ErrorCode::InvalidArgument,
                    "RPC error envelope missing 'error'",
                )
            })?;
            Ok(Self::failure(err))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CommitRequest, QueueClaimRequest, RpcEnvelope};
    use crate::outcome::{HealthOutcome, Outcome};
    use crate::request::{OrientRequest, Request};

    #[test]
    fn request_roundtrips_over_json_and_envelope_tags_outcome() {
        let req = Request::QueueClaim(QueueClaimRequest {
            kb: Some("proj".to_owned()),
            id: "task-1".to_owned(),
            worker_id: "worker-a".to_owned(),
            run_id: Some("run-7".to_owned()),
            ttl_secs: 900,
            durable: false,
        });
        let raw = serde_json::to_string(&req).unwrap();
        assert!(raw.contains("\"op\":\"queue_claim\""));
        let decoded: Request = serde_json::from_str(&raw).unwrap();
        let Request::QueueClaim(c) = decoded else {
            panic!("expected QueueClaim variant");
        };
        assert_eq!(c.worker_id, "worker-a");
        assert_eq!(c.ttl_secs, 900);

        let orient_req = Request::Orient(OrientRequest {
            kb: None,
            profile: Some("dev".to_owned()),
            id: Some("task-1".to_owned()),
            budget_words: Some(800),
            claim_worker: Some("worker-a".to_owned()),
            claim_ttl_secs: Some(600),
            claim_durable: false,
            cold_copy: false,
            strip_sections: Vec::new(),
            from_index: false,
        });
        let orient_json = serde_json::to_string(&orient_req).unwrap();
        let orient_back: Request = serde_json::from_str(&orient_json).unwrap();
        assert!(
            matches!(orient_back, Request::Orient(o) if o.claim_worker.as_deref() == Some("worker-a"))
        );

        let commit_req = Request::Commit(CommitRequest {
            kb: None,
            ids: vec!["task-1".to_owned()],
            message: "Ship feature".to_owned(),
            dry_run: true,
        });
        let commit_back: Request =
            serde_json::from_str(&serde_json::to_string(&commit_req).unwrap()).unwrap();
        assert!(matches!(commit_back, Request::Commit(cm) if cm.dry_run));

        let env = RpcEnvelope::success(Outcome::Health(HealthOutcome {
            library: "dev".to_owned(),
            cache_db_path: "/tmp/c.db".to_owned(),
            total_entries: 3,
            kbs: vec!["proj".to_owned()],
            unreadable_kbs: Vec::new(),
        }));
        let val = serde_json::to_value(&env).unwrap();
        assert_eq!(val["ok"], true);
        assert_eq!(val["kind"], "health");
        assert_eq!(val["result"]["total_entries"], 3);

        let decoded = RpcEnvelope::from_json_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert!(decoded.ok);
        assert_eq!(decoded.kind.as_deref(), Some("health"));

        let err_env = RpcEnvelope::failure(crate::error::FesError::new(
            crate::error::ErrorCode::NotFound,
            "missing item",
        ));
        let err_back =
            RpcEnvelope::from_json_str(&serde_json::to_string(&err_env).unwrap()).unwrap();
        assert!(!err_back.ok);
        assert_eq!(
            err_back.error.unwrap().code,
            crate::error::ErrorCode::NotFound
        );
    }
}
