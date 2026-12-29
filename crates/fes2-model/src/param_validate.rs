//! Checks a `Request` against the limits in `param_bounds` before the engine runs it.

use crate::changes::ChangesRequest;
use crate::claims::ClaimsRequest;
use crate::error::{ErrorCode, FesError};
use crate::meta::{MetaIngestProvisoRequest, MetaKind};
use crate::param_bounds::{
    validate_budget_words, validate_iso_date_or_rfc3339, validate_lease_ttl_secs,
    validate_lint_limit, validate_lint_severity, validate_max_body_lines, validate_neighbor_depth,
    validate_neighbor_direction, validate_neighbor_limit, validate_non_empty_title,
    validate_query_date_bound, validate_query_limit, validate_query_offset, validate_queue_limit,
    validate_strict_iso_date,
};
use crate::request::{
    GetRequest, LintRequest, MetaAppendRequest, NeighborsRequest, PatchOp, PatchRequest,
    QueryRequest, Request,
};

/// Validates all shared numeric, enum, date, and title parameter bounds on a `Request` before dispatch.
pub fn validate_request_params(request: &Request) -> Result<(), FesError> {
    match request {
        Request::Orient(req) => {
            if let Some(budget) = req.budget_words {
                validate_budget_words(budget)?;
            }
            if let Some(ttl) = req.claim_ttl_secs {
                validate_lease_ttl_secs(ttl)?;
            }
            Ok(())
        }
        Request::Query(req) => validate_query_request(req),
        Request::Get(req) => validate_get_request(req),
        Request::GetMany(reqs) => {
            for req in reqs {
                validate_get_request(req)?;
            }
            Ok(())
        }
        Request::Claims(req) => validate_claims_request(req),
        Request::Changes(req) => validate_changes_request(req),
        Request::Create(req) => {
            validate_non_empty_title(&req.title)?;
            Ok(())
        }
        Request::Patch(req) => validate_patch_request(req),
        Request::Neighbors(req) => validate_neighbors_request(req),
        Request::Lint(req) => validate_lint_request(req),
        Request::MetaAppend(req) => validate_meta_append_dates(req),
        Request::MetaIngestProviso(req) => validate_meta_proviso_dates(req),
        Request::QueueBoard(_)
        | Request::QueueReady(_)
        | Request::QueueReviewQueue(_)
        | Request::QueueOldest(_)
        | Request::QueueRetestDue(_)
        | Request::QueueAsks(_)
        | Request::QueuePulse(_)
        | Request::QueuePullNext(_)
        | Request::QueueClaim(_)
        | Request::QueueHeartbeat(_)
        | Request::QueuePark(_) => validate_queue_request_params(request),
        Request::Init(_)
        | Request::Feedback(_)
        | Request::Migrate(_)
        | Request::Section(_)
        | Request::Move(_)
        | Request::Delete(_)
        | Request::MetaResolve(_)
        | Request::MetaList(_)
        | Request::MetaStaleDiff(_)
        | Request::MetaInline(_)
        | Request::Schema(_)
        | Request::QueueCheckReady(_)
        | Request::QueueRelease(_)
        | Request::QueueSubmit(_)
        | Request::QueueReview(_)
        | Request::QueueUnpark(_)
        | Request::QueueAbsorb(_)
        | Request::QueueTransition(_)
        | Request::Commit(_)
        | Request::ArtifactAttach(_)
        | Request::ArtifactAttachLayer(_)
        | Request::ArtifactIngestProviso(_)
        | Request::ArtifactVerify(_)
        | Request::ArtifactSlice(_)
        | Request::Sync { .. }
        | Request::CacheGc(_)
        | Request::Health => Ok(()),
    }
}

fn validate_get_request(req: &GetRequest) -> Result<(), FesError> {
    if let Some(lines) = req.max_body_lines {
        validate_max_body_lines(lines)?;
    }
    if !req.include_fields && !req.fields.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "cannot combine --no-fields (include_fields: false) with --fields",
        ));
    }
    if req.include.iter().any(|s| s.trim().is_empty()) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "get 'include' entries must be non-empty strings",
        ));
    }
    if !req.include_fields {
        let has_field_include = req.include.iter().any(|s| {
            let t = s.trim();
            !t.eq_ignore_ascii_case("meta") && !t.eq_ignore_ascii_case("meta_tail")
        });
        if has_field_include {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "cannot combine --no-fields (include_fields: false) with field includes (only --include meta is allowed with --no-fields)",
            ));
        }
    }
    if req.fields.iter().any(|s| s.trim().is_empty()) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "get 'fields' entries must be non-empty strings",
        ));
    }
    Ok(())
}

fn validate_changes_request(req: &ChangesRequest) -> Result<(), FesError> {
    if req.limit == 0 || req.limit > crate::param_bounds::MAX_QUERY_LIMIT {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "changes limit must be between 1 and {}",
                crate::param_bounds::MAX_QUERY_LIMIT
            ),
        ));
    }
    if req.git.is_some() && req.since.is_some() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "changes takes 'since' (the change log) or 'git' (a commit range), not both",
        ));
    }
    Ok(())
}

fn validate_claims_request(req: &ClaimsRequest) -> Result<(), FesError> {
    if req.id.trim().is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "claims 'id' must not be empty",
        ));
    }
    for (label, val) in [
        ("outcome", req.outcome.as_deref()),
        ("read", req.read.as_deref()),
        ("claim_type", req.claim_type.as_deref()),
    ] {
        if val.is_some_and(|s| s.trim().is_empty()) {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("claims '{label}' filter must not be empty"),
            ));
        }
    }
    Ok(())
}

fn validate_neighbors_request(req: &NeighborsRequest) -> Result<(), FesError> {
    if let Some(depth) = req.depth {
        validate_neighbor_depth(depth)?;
    }
    if let Some(limit) = req.limit {
        validate_neighbor_limit(limit)?;
    }
    if let Some(dir) = req
        .direction
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_neighbor_direction(dir)?;
    }
    Ok(())
}

fn validate_lint_request(req: &LintRequest) -> Result<(), FesError> {
    if let Some(limit) = req.limit {
        validate_lint_limit(limit)?;
    }
    if let Some(sev) = req
        .min_severity
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_lint_severity(sev)?;
    }
    Ok(())
}

fn validate_meta_proviso_dates(req: &MetaIngestProvisoRequest) -> Result<(), FesError> {
    if let Some(as_of) = req.as_of.as_deref() {
        validate_iso_date_or_rfc3339(as_of, "as_of")?;
    }
    if let Some(retest) = req.retest_after.as_deref() {
        validate_strict_iso_date(retest, "retest_after")?;
    }
    Ok(())
}

fn validate_queue_request_params(request: &Request) -> Result<(), FesError> {
    match request {
        Request::QueueBoard(req) => {
            if let Some(limit) = req.limit {
                validate_queue_limit(limit, true)?;
            }
            Ok(())
        }
        Request::QueueReady(req) => {
            validate_queue_limit(req.limit, true)?;
            Ok(())
        }
        Request::QueueReviewQueue(req) => {
            validate_queue_limit(req.limit, true)?;
            Ok(())
        }
        Request::QueueOldest(req) => {
            validate_queue_limit(req.limit, true)?;
            Ok(())
        }
        Request::QueueRetestDue(req) => {
            validate_queue_limit(req.limit, true)?;
            Ok(())
        }
        Request::QueueAsks(req) => {
            validate_queue_limit(req.limit, true)?;
            Ok(())
        }
        Request::QueuePulse(req) => {
            validate_queue_limit(req.limit, true)?;
            Ok(())
        }
        Request::QueuePullNext(req) => validate_queue_pull_next(req),
        Request::QueueClaim(req) => {
            if let Some(ttl) = req.ttl_secs {
                validate_lease_ttl_secs(ttl)?;
            }
            Ok(())
        }
        Request::QueueHeartbeat(req) => {
            if let Some(ttl) = req.ttl_secs {
                validate_lease_ttl_secs(ttl)?;
            }
            Ok(())
        }
        Request::QueuePark(req) => {
            if let Some(raw) = req
                .retest_after
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                validate_strict_iso_date(raw, "retest_after")?;
            }
            Ok(())
        }
        Request::Init(_)
        | Request::Feedback(_)
        | Request::Migrate(_)
        | Request::Orient(_)
        | Request::Query(_)
        | Request::Get(_)
        | Request::GetMany(_)
        | Request::Section(_)
        | Request::Create(_)
        | Request::Patch(_)
        | Request::Move(_)
        | Request::Delete(_)
        | Request::MetaAppend(_)
        | Request::MetaResolve(_)
        | Request::MetaList(_)
        | Request::Claims(_)
        | Request::Changes(_)
        | Request::MetaStaleDiff(_)
        | Request::MetaIngestProviso(_)
        | Request::MetaInline(_)
        | Request::Neighbors(_)
        | Request::Schema(_)
        | Request::Lint(_)
        | Request::QueueCheckReady(_)
        | Request::QueueRelease(_)
        | Request::QueueSubmit(_)
        | Request::QueueReview(_)
        | Request::QueueUnpark(_)
        | Request::QueueAbsorb(_)
        | Request::QueueTransition(_)
        | Request::Commit(_)
        | Request::ArtifactAttach(_)
        | Request::ArtifactAttachLayer(_)
        | Request::ArtifactIngestProviso(_)
        | Request::ArtifactVerify(_)
        | Request::ArtifactSlice(_)
        | Request::Sync { .. }
        | Request::CacheGc(_)
        | Request::Health => Ok(()),
    }
}

fn validate_queue_pull_next(req: &crate::QueuePullNextRequest) -> Result<(), FesError> {
    if let Some(ttl) = req.ttl_secs {
        validate_lease_ttl_secs(ttl)?;
    }
    if let Some(profile) = req.orient_profile.as_deref() {
        if profile.trim().is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "orient_profile must be a non-empty profile name",
            ));
        }
    }
    if let Some(budget) = req.budget_words {
        validate_budget_words(budget)?;
    }
    Ok(())
}

fn validate_query_request(req: &QueryRequest) -> Result<(), FesError> {
    let allow_zero = req.facets_only
        || req
            .group_by
            .as_deref()
            .is_some_and(|g| !g.trim().is_empty());
    validate_query_limit(req.limit, allow_zero)?;
    validate_query_offset(req.offset)?;
    if let Some(min_score) = req.min_score {
        crate::schema::search::validate_semantic_min_score(
            min_score,
            ErrorCode::InvalidArgument,
            "query 'min_score'",
        )?;
    }
    if let Some(since) = req
        .since
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_query_date_bound(since, "since")?;
    }
    if let Some(until) = req
        .until
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_query_date_bound(until, "until")?;
    }
    for raw_kind in &req.meta_kinds {
        let trimmed = raw_kind.trim();
        if trimmed.is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "meta kind filter cannot be empty",
            ));
        }
        MetaKind::parse(trimmed)?;
    }
    validate_non_empty_filter_list(&req.exclude_types, "exclude_types")?;
    validate_non_empty_filter_list(&req.exclude_tags, "exclude_tags")?;
    validate_non_empty_filter_list(&req.exclude_kbs, "exclude_kbs")?;
    Ok(())
}

fn validate_non_empty_filter_list(items: &[String], name: &str) -> Result<(), FesError> {
    for raw in items {
        if raw.trim().is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("query '{name}' filter cannot contain empty or whitespace-only values"),
            ));
        }
    }
    Ok(())
}

fn validate_patch_request(req: &PatchRequest) -> Result<(), FesError> {
    for op in &req.ops {
        if let PatchOp::Set { field, value } = op {
            if field == "title" {
                match value {
                    serde_json::Value::String(s) => {
                        validate_non_empty_title(s)?;
                    }
                    serde_json::Value::Null => {
                        return Err(FesError::new(
                            ErrorCode::ValidationFailed,
                            "title must not be empty or null",
                        ));
                    }
                    serde_json::Value::Bool(_)
                    | serde_json::Value::Number(_)
                    | serde_json::Value::Array(_)
                    | serde_json::Value::Object(_) => {}
                }
            }
        }
    }
    Ok(())
}

fn validate_meta_append_dates(req: &MetaAppendRequest) -> Result<(), FesError> {
    if let Some(val) = req.data.get("as_of") {
        match val {
            serde_json::Value::Null => {}
            serde_json::Value::String(s) => validate_iso_date_or_rfc3339(s, "as_of")?,
            serde_json::Value::Bool(_)
            | serde_json::Value::Number(_)
            | serde_json::Value::Array(_)
            | serde_json::Value::Object(_) => {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    "meta data field 'as_of' must be a YYYY-MM-DD or RFC3339 date string",
                ));
            }
        }
    }
    if let Some(val) = req.data.get("retest_after") {
        match val {
            serde_json::Value::Null => {}
            serde_json::Value::String(s) => {
                let _ = validate_strict_iso_date(s, "retest_after")?;
            }
            serde_json::Value::Bool(_)
            | serde_json::Value::Number(_)
            | serde_json::Value::Array(_)
            | serde_json::Value::Object(_) => {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    "meta data field 'retest_after' must be a YYYY-MM-DD date string",
                ));
            }
        }
    }
    Ok(())
}
