use crate::epistemic::EpistemicState;
use crate::error::FesError;
use crate::meta::MetaRecord;
use crate::outcome::Outcome;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Authentication channel asserting the caller's identity (ADR-0009 §1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    Local,
    Token,
    Remote,
}

/// Authenticated or local caller context passed into `Engine::execute_as`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueBoardRequest {
    pub kb: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueReadyRequest {
    pub kb: Option<String>,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueClaimRequest {
    pub kb: Option<String>,
    pub id: String,
    pub worker_id: String,
    pub run_id: Option<String>,
    pub ttl_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueHeartbeatRequest {
    pub kb: Option<String>,
    pub id: String,
    pub worker_id: String,
    pub ttl_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueReleaseRequest {
    pub kb: Option<String>,
    pub id: String,
    pub worker_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueTransitionRequest {
    pub kb: Option<String>,
    pub id: String,
    pub to_status: String,
    pub reason: Option<String>,
    pub expect_hash: Option<String>,
    pub release_lease: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuePulseRequest {
    pub kb: Option<String>,
    pub since: Option<DateTime<Utc>>,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitRequest {
    pub kb: Option<String>,
    pub ids: Vec<String>,
    pub message: String,
    pub dry_run: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<LeaseRecord>,
    pub epistemic_state: EpistemicState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueBoardOutcome {
    pub library: String,
    pub lanes: BTreeMap<String, Vec<QueueItem>>,
    pub active_leases: Vec<LeaseRecord>,
    pub ready_count: usize,
    pub proposed_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueReadyOutcome {
    pub library: String,
    pub total_ready: usize,
    pub items: Vec<QueueItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseOutcome {
    pub library: String,
    pub kb: String,
    pub id: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<LeaseRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PulseEvent {
    pub kb: String,
    pub id: String,
    pub entry_ref: String,
    pub record: MetaRecord,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueuePulseOutcome {
    pub library: String,
    pub active_leases: Vec<LeaseRecord>,
    pub proposed: Vec<QueueItem>,
    pub recent_meta: Vec<PulseEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitOutcome {
    pub library: String,
    pub repo_root: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    pub committed_paths: Vec<String>,
    pub dry_run: bool,
}

/// Tagged RPC / daemon response envelope wrapping `Outcome` or `FesError` (ADR-0009 §1).
#[derive(Debug, Clone, Serialize)]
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
