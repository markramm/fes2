//! Limits and allowed values for request parameters, shared by every surface: numeric ranges,
//! closed lists of enum values, date formats, and "did you mean" suggestions for unknown names.

use crate::epistemic::EpistemicState;
use crate::error::{ErrorCode, FesError};
use crate::queue::workflows::ReviewVerdict;
use crate::request::SearchMode;
use chrono::{DateTime, NaiveDate, Utc};

pub use crate::param_validate::validate_request_params;

/// Canonical numeric parameter bounds shared across CLI, HTTP RPC, MCP schemas, and engine.
pub const MIN_QUERY_LIMIT: usize = 1;
pub const MAX_QUERY_LIMIT: usize = 10_000;
pub const MAX_QUERY_OFFSET: usize = 1_000_000;
pub const MIN_NEIGHBOR_DEPTH: usize = 1;
pub const MAX_NEIGHBOR_DEPTH: usize = 10;
pub const MIN_BUDGET_WORDS: usize = 1;
pub const MAX_BUDGET_WORDS: usize = 100_000;
pub const MIN_LEASE_TTL_SECS: u64 = 1;
pub const DEFAULT_LEASE_TTL_SECS: u64 = 1800;
pub const MAX_LEASE_TTL_SECS: u64 = 30 * 24 * 3600;
pub const MIN_MAX_BODY_LINES: usize = 1;
pub const MAX_MAX_BODY_LINES: usize = 100_000;
pub const MIN_LINT_LIMIT: usize = 1;
pub const MAX_LINT_LIMIT: usize = 10_000;

/// Canonical closed enum domains shared across surfaces.
pub const VALID_SEARCH_MODES: &[&str] = &["lexical", "semantic", "hybrid"];
pub const VALID_EPISTEMIC_STATES: &[&str] = &[
    "verified",
    "supported",
    "unverified",
    "stale",
    "contested",
    "refuted",
    "compromised",
];
pub const VALID_NEIGHBOR_DIRECTIONS: &[&str] = &["out", "in", "both"];
pub const VALID_LINT_SEVERITIES: &[&str] = &["error", "warning"];
pub const VALID_REVIEW_VERDICTS: &[&str] = &["approved", "changes_requested"];
pub const VALID_VERIFICATION_VERDICTS: &[&str] = &[
    "verified",
    "wrong",
    "overstated",
    "understated",
    "unconfirmed",
];
pub const VALID_SWEEP_VERDICTS: &[&str] = &[
    "negative",
    "supports_absence",
    "contradicts",
    "corroborates",
];
pub const VALID_SOURCE_TIERS: &[&str] = &["1A", "1B", "2", "3"];
pub const VALID_QUEUE_INSPECT_ACTIONS: &[&str] = &[
    "board",
    "ready",
    "pulse",
    "check_ready",
    "review_queue",
    "oldest",
    "retest_due",
    "asks",
    "changes",
];
pub const VALID_QUEUE_ACT_ACTIONS: &[&str] = &[
    "claim",
    "heartbeat",
    "release",
    "transition",
    "pull_next",
    "submit",
    "review",
    "park",
    "unpark",
    "absorb",
    "commit",
    "sync",
];

pub fn validate_query_limit(limit: usize, allow_zero: bool) -> Result<usize, FesError> {
    if limit == 0 && !allow_zero {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "query limit must be >= 1 (or pass group_by / facets_only with limit 0)",
        ));
    }
    if limit > MAX_QUERY_LIMIT {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("query limit {limit} exceeds maximum {MAX_QUERY_LIMIT}"),
        ));
    }
    Ok(limit)
}

pub fn validate_query_offset(offset: usize) -> Result<usize, FesError> {
    if offset > MAX_QUERY_OFFSET {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("query offset {offset} exceeds maximum {MAX_QUERY_OFFSET}"),
        ));
    }
    Ok(offset)
}

pub fn validate_neighbor_depth(depth: usize) -> Result<usize, FesError> {
    if depth < MIN_NEIGHBOR_DEPTH {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("neighbors depth must be >= {MIN_NEIGHBOR_DEPTH}"),
        ));
    }
    if depth > MAX_NEIGHBOR_DEPTH {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("neighbors depth {depth} exceeds maximum {MAX_NEIGHBOR_DEPTH}"),
        ));
    }
    Ok(depth)
}

pub fn validate_neighbor_limit(limit: usize) -> Result<usize, FesError> {
    if limit < MIN_QUERY_LIMIT {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("neighbors limit must be >= {MIN_QUERY_LIMIT}"),
        ));
    }
    if limit > MAX_QUERY_LIMIT {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("neighbors limit {limit} exceeds maximum {MAX_QUERY_LIMIT}"),
        ));
    }
    Ok(limit)
}

pub fn validate_budget_words(budget_words: usize) -> Result<usize, FesError> {
    if budget_words < MIN_BUDGET_WORDS {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("budget_words must be >= {MIN_BUDGET_WORDS}"),
        ));
    }
    if budget_words > MAX_BUDGET_WORDS {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("budget_words {budget_words} exceeds maximum {MAX_BUDGET_WORDS}"),
        ));
    }
    Ok(budget_words)
}

pub fn validate_lease_ttl_secs(ttl_secs: u64) -> Result<u64, FesError> {
    if ttl_secs < MIN_LEASE_TTL_SECS {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("lease ttl_secs must be >= {MIN_LEASE_TTL_SECS}"),
        ));
    }
    if ttl_secs > MAX_LEASE_TTL_SECS {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("lease ttl_secs {ttl_secs} exceeds maximum {MAX_LEASE_TTL_SECS}s"),
        ));
    }
    Ok(ttl_secs)
}

pub fn validate_max_body_lines(lines: usize) -> Result<usize, FesError> {
    if lines < MIN_MAX_BODY_LINES {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("max_body_lines must be >= {MIN_MAX_BODY_LINES}"),
        ));
    }
    if lines > MAX_MAX_BODY_LINES {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("max_body_lines {lines} exceeds maximum {MAX_MAX_BODY_LINES}"),
        ));
    }
    Ok(lines)
}

pub fn validate_lint_limit(limit: usize) -> Result<usize, FesError> {
    if limit < MIN_LINT_LIMIT {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("lint limit must be >= {MIN_LINT_LIMIT}"),
        ));
    }
    if limit > MAX_LINT_LIMIT {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("lint limit {limit} exceeds maximum {MAX_LINT_LIMIT}"),
        ));
    }
    Ok(limit)
}

pub fn validate_queue_limit(limit: usize, allow_zero: bool) -> Result<usize, FesError> {
    if limit == 0 && !allow_zero {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "queue limit must be >= 1",
        ));
    }
    if limit > MAX_QUERY_LIMIT {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("queue limit {limit} exceeds maximum {MAX_QUERY_LIMIT}"),
        ));
    }
    Ok(limit)
}

pub fn validate_non_empty_title(title: &str) -> Result<&str, FesError> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "title must not be empty or whitespace-only",
        ));
    }
    Ok(trimmed)
}

fn is_strict_iso_date_shape(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
}

/// Validates a `YYYY-MM-DD` calendar date (normalizing unpadded month/day such as `2026-2-5`).
pub fn validate_strict_iso_date(raw: &str, field: &str) -> Result<NaiveDate, FesError> {
    let trimmed = raw.trim();
    let mut parts = trimmed.split('-');
    let valid_parts = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(y), Some(m), Some(d), None) => {
            y.len() == 4
                && (1..=2).contains(&m.len())
                && (1..=2).contains(&d.len())
                && y.bytes().all(|b| b.is_ascii_digit())
                && m.bytes().all(|b| b.is_ascii_digit())
                && d.bytes().all(|b| b.is_ascii_digit())
        }
        _ => false,
    };
    if valid_parts {
        if let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
            return Ok(date);
        }
    }
    Err(FesError::new(
        ErrorCode::InvalidArgument,
        format!("invalid {field} date '{raw}'; expected YYYY-MM-DD (e.g. 2026-12-17)"),
    ))
}

/// Parses a strict `YYYY-MM-DD` calendar date or RFC3339 timestamp into UTC.
pub fn parse_iso_date_or_rfc3339_utc(raw: &str, field: &str) -> Result<DateTime<Utc>, FesError> {
    let trimmed = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Ok(dt.with_timezone(&Utc));
    }
    if is_strict_iso_date_shape(trimmed) {
        if let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
            if let Some(naive_dt) = date.and_hms_opt(0, 0, 0) {
                return Ok(naive_dt.and_utc());
            }
        }
    }
    Err(FesError::new(
        ErrorCode::InvalidArgument,
        format!(
            "invalid {field} timestamp '{raw}'; expected YYYY-MM-DD or RFC3339 timestamp (e.g. 2026-12-17 or 2026-12-17T00:00:00Z)"
        ),
    ))
}

/// Validates a strict `YYYY-MM-DD` calendar date or RFC3339 timestamp.
pub fn validate_iso_date_or_rfc3339(raw: &str, field: &str) -> Result<(), FesError> {
    let _ = parse_iso_date_or_rfc3339_utc(raw, field)?;
    Ok(())
}

/// Maximum supported relative duration span (100 years in seconds) to avoid timestamp overflow.
const MAX_RELATIVE_DURATION_SECS: i64 = 100 * 366 * 86_400;

/// Parses a positive relative duration (`<N><s|m|h|d|w>`, e.g. `15m`, `1h`, `24h`, `7d`) into
/// seconds. Returns `None` for non-duration strings, zero, or out-of-range durations.
pub fn parse_relative_duration_secs(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.len() < 2 {
        return None;
    }
    let mult: i64 = match trimmed.as_bytes().last()?.to_ascii_lowercase() {
        b's' => 1,
        b'm' => 60,
        b'h' => 3_600,
        b'd' => 86_400,
        b'w' => 7 * 86_400,
        _ => return None,
    };
    let digits = &trimmed[..trimmed.len() - 1];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let count = digits.parse::<i64>().ok()?;
    if count <= 0 {
        return None;
    }
    let secs = count.checked_mul(mult)?;
    (secs <= MAX_RELATIVE_DURATION_SECS).then_some(secs)
}

/// Validates a query date bound (`YYYY`, `YYYY-MM`, strict `YYYY-MM-DD`, RFC3339, or relative
/// duration like `15m`, `1h`, `24h`, `7d`).
pub fn validate_query_date_bound(raw: &str, field: &str) -> Result<(), FesError> {
    let trimmed = raw.trim();
    if parse_relative_duration_secs(trimmed).is_some() {
        return Ok(());
    }
    if trimmed.len() == 4 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(());
    }
    if trimmed.len() == 7 && trimmed.as_bytes()[4] == b'-' {
        let y_ok = trimmed[..4].bytes().all(|b| b.is_ascii_digit());
        let m_ok = trimmed[5..].bytes().all(|b| b.is_ascii_digit())
            && trimmed[5..]
                .parse::<u32>()
                .is_ok_and(|m| (1..=12).contains(&m));
        if y_ok && m_ok {
            return Ok(());
        }
    }
    if parse_iso_date_or_rfc3339_utc(trimmed, field).is_ok() {
        return Ok(());
    }
    Err(FesError::new(
        ErrorCode::InvalidArgument,
        format!(
            "invalid {field} date '{raw}'; expected YYYY, YYYY-MM, YYYY-MM-DD, RFC3339 timestamp, or relative duration (e.g. 15m, 1h, 7d)"
        ),
    ))
}

pub fn parse_search_mode(raw: &str) -> Result<SearchMode, FesError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "lexical" => Ok(SearchMode::Lexical),
        "semantic" => Ok(SearchMode::Semantic),
        "hybrid" => Ok(SearchMode::Hybrid),
        _ => Err(invalid_enum_error("search mode", raw, VALID_SEARCH_MODES)),
    }
}

pub fn parse_epistemic_state(raw: &str) -> Result<EpistemicState, FesError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "verified" => Ok(EpistemicState::Verified),
        "supported" => Ok(EpistemicState::Supported),
        "unverified" => Ok(EpistemicState::Unverified),
        "stale" => Ok(EpistemicState::Stale),
        "contested" => Ok(EpistemicState::Contested),
        "refuted" => Ok(EpistemicState::Refuted),
        "compromised" => Ok(EpistemicState::Compromised),
        _ => Err(invalid_enum_error(
            "epistemic filter",
            raw,
            VALID_EPISTEMIC_STATES,
        )),
    }
}

pub fn parse_review_verdict(raw: &str) -> Result<ReviewVerdict, FesError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "approved" | "approve" => Ok(ReviewVerdict::Approved),
        "changes_requested" | "request_changes" | "request-changes" => {
            Ok(ReviewVerdict::ChangesRequested)
        }
        _ => Err(invalid_enum_error(
            "review verdict",
            raw,
            VALID_REVIEW_VERDICTS,
        )),
    }
}

pub fn validate_neighbor_direction(raw: &str) -> Result<&'static str, FesError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "out" | "outgoing" => Ok("out"),
        "in" | "incoming" => Ok("in"),
        "both" => Ok("both"),
        _ => Err(invalid_enum_error(
            "neighbors direction",
            raw,
            VALID_NEIGHBOR_DIRECTIONS,
        )),
    }
}

pub fn validate_lint_severity(raw: &str) -> Result<&'static str, FesError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "error" | "err" => Ok("error"),
        "warning" | "warn" => Ok("warning"),
        _ => Err(invalid_enum_error(
            "lint min_severity",
            raw,
            VALID_LINT_SEVERITIES,
        )),
    }
}

/// Computes Levenshtein edit distance on ASCII-lowercased characters.
pub fn levenshtein_distance(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.to_ascii_lowercase().chars().collect();
    let b_chars: Vec<char> = b.to_ascii_lowercase().chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

/// Ranks allowed candidate names by similarity to `input`, returning `(best_close_match, ranked_list)`.
pub fn rank_suggestions(input: &str, allowed: &[&str]) -> (Option<String>, Vec<String>) {
    let trimmed = input.trim();
    let mut scored: Vec<(usize, usize, &str)> = allowed
        .iter()
        .enumerate()
        .map(|(idx, &cand)| (levenshtein_distance(trimmed, cand), idx, cand))
        .collect();
    scored.sort_by_key(|&(dist, idx, _)| (dist, idx));
    let threshold = (trimmed.chars().count() / 2).clamp(1, 3);
    let best = scored
        .first()
        .filter(|&&(dist, _, _)| dist <= threshold)
        .map(|&(_, _, cand)| cand.to_owned());
    let ranked = scored
        .into_iter()
        .map(|(_, _, cand)| cand.to_owned())
        .collect();
    (best, ranked)
}

/// Builds a structured `INVALID_ARGUMENT` error with a `did_you_mean` hint for an unknown argument.
pub fn unknown_argument_error(key: &str, allowed: &[&str]) -> FesError {
    let (best, ranked) = rank_suggestions(key, allowed);
    let message = match best {
        Some(ref closest) => format!("unknown argument '{key}'; did you mean '{closest}'?"),
        None => format!("unknown argument '{key}'"),
    };
    FesError::new(ErrorCode::InvalidArgument, message).with_did_you_mean(ranked)
}

/// Builds a structured `INVALID_ARGUMENT` error for an invalid closed-domain enum value.
pub fn invalid_enum_error(kind: &str, raw: &str, allowed: &[&str]) -> FesError {
    let (best, ranked) = rank_suggestions(raw, allowed);
    let message = match best {
        Some(ref closest) => format!("unknown {kind} '{raw}'; did you mean '{closest}'?"),
        None => format!("unknown {kind} '{raw}'"),
    };
    FesError::new(ErrorCode::InvalidArgument, message).with_did_you_mean(ranked)
}

#[cfg(test)]
mod tests {
    use super::{
        parse_relative_duration_secs, unknown_argument_error, validate_budget_words,
        validate_iso_date_or_rfc3339, validate_lease_ttl_secs, validate_neighbor_depth,
        validate_non_empty_title, validate_query_date_bound, validate_query_limit,
        MAX_LEASE_TTL_SECS, MAX_NEIGHBOR_DEPTH, MAX_QUERY_LIMIT,
    };
    use crate::error::ErrorCode;

    #[test]
    fn numeric_bounds_and_validators_reject_invalid_values() {
        assert!(validate_query_limit(1, false).is_ok());
        assert!(validate_query_limit(0, true).is_ok());
        assert_eq!(
            validate_query_limit(0, false).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            validate_query_limit(MAX_QUERY_LIMIT + 1, false)
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            validate_neighbor_depth(0).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            validate_neighbor_depth(MAX_NEIGHBOR_DEPTH + 1)
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            validate_budget_words(0).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            validate_lease_ttl_secs(0).unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            validate_lease_ttl_secs(MAX_LEASE_TTL_SECS + 1)
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn date_title_and_unknown_argument_validators_work() {
        assert!(validate_iso_date_or_rfc3339("2026-12-17", "as_of").is_ok());
        assert!(validate_iso_date_or_rfc3339("2026-12-17T08:30:00Z", "as_of").is_ok());
        assert!(validate_iso_date_or_rfc3339("2026-13-45", "as_of").is_err());
        assert!(validate_iso_date_or_rfc3339("not-a-date", "as_of").is_err());
        assert!(validate_query_date_bound("2026", "since").is_ok());
        assert!(validate_query_date_bound("2026-04", "since").is_ok());
        assert!(validate_query_date_bound("15m", "since").is_ok());
        assert!(validate_query_date_bound("1h", "since").is_ok());
        assert!(validate_query_date_bound("24h", "since").is_ok());
        assert!(validate_query_date_bound("7d", "since").is_ok());
        assert!(validate_query_date_bound("2w", "since").is_ok());
        assert_eq!(parse_relative_duration_secs("30s"), Some(30));
        assert_eq!(parse_relative_duration_secs("15M"), Some(900));
        assert_eq!(parse_relative_duration_secs("1h"), Some(3_600));
        assert_eq!(parse_relative_duration_secs("7d"), Some(7 * 86_400));
        assert_eq!(parse_relative_duration_secs("0m"), None);
        assert_eq!(parse_relative_duration_secs("-5m"), None);
        assert_eq!(parse_relative_duration_secs("yesterday"), None);
        assert_eq!(parse_relative_duration_secs("1é"), None);
        assert_eq!(parse_relative_duration_secs("7🚀"), None);
        assert_eq!(parse_relative_duration_secs("é"), None);
        assert!(validate_query_date_bound("0m", "since").is_err());
        assert!(validate_query_date_bound("1é", "since").is_err());
        assert!(validate_query_date_bound("7🚀", "since").is_err());
        assert!(validate_query_date_bound("é", "since").is_err());
        assert!(validate_query_date_bound("2026-13", "since").is_err());
        assert!(validate_query_date_bound("yesterday", "since").is_err());

        assert!(validate_non_empty_title("Valid Title").is_ok());
        assert_eq!(
            validate_non_empty_title("   \t\n").unwrap_err().code,
            ErrorCode::ValidationFailed
        );

        let err = unknown_argument_error("limt", &["kb", "text", "limit", "offset"]);
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        assert!(err.message.contains("did you mean 'limit'?"));
        assert_eq!(
            err.did_you_mean().first().map(String::as_str),
            Some("limit")
        );
    }
}
