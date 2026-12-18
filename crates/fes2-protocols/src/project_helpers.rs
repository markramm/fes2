use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use fes2_model::{
    split_entry_ref, EntryId, EpistemicPolicySpec, MetaKind, MetaRecord, VerificationStatus,
};
use fes2_patch::collapse_ascii_whitespace;
use serde_json::{Map as JsonMap, Value as JsonValue};
use std::collections::{BTreeMap, BTreeSet};

/// Parses ISO dates (`YYYY`, `YYYY-MM`, `YYYY-MM-DD`) or RFC3339 timestamps into
/// half-open UTC epoch seconds `[start_s, end_excl_s)` plus precision label.
pub fn parse_temporal_bounds(raw: &str) -> Option<(i64, i64, &'static str)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        let s = dt.timestamp();
        return Some((s, s.saturating_add(1), "timestamp"));
    }
    if trimmed.len() == 10 {
        if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
            let start = Utc.from_utc_datetime(&d.and_hms_opt(0, 0, 0)?).timestamp();
            let next = d.succ_opt()?;
            let end_excl = Utc
                .from_utc_datetime(&next.and_hms_opt(0, 0, 0)?)
                .timestamp();
            return Some((start, end_excl, "day"));
        }
    }
    if trimmed.len() == 7 {
        if let Some((y_s, m_s)) = trimmed.split_once('-') {
            if let (Ok(year), Ok(month)) = (y_s.parse::<i32>(), m_s.parse::<u32>()) {
                let start_date = NaiveDate::from_ymd_opt(year, month, 1)?;
                let (ny, nm) = if month == 12 {
                    (year.checked_add(1)?, 1)
                } else {
                    (year, month.checked_add(1)?)
                };
                let end_date = NaiveDate::from_ymd_opt(ny, nm, 1)?;
                let start = Utc
                    .from_utc_datetime(&start_date.and_hms_opt(0, 0, 0)?)
                    .timestamp();
                let end_excl = Utc
                    .from_utc_datetime(&end_date.and_hms_opt(0, 0, 0)?)
                    .timestamp();
                return Some((start, end_excl, "month"));
            }
        }
    }
    if trimmed.len() == 4 {
        if let Ok(year) = trimmed.parse::<i32>() {
            let start_date = NaiveDate::from_ymd_opt(year, 1, 1)?;
            let end_date = NaiveDate::from_ymd_opt(year.checked_add(1)?, 1, 1)?;
            let start = Utc
                .from_utc_datetime(&start_date.and_hms_opt(0, 0, 0)?)
                .timestamp();
            let end_excl = Utc
                .from_utc_datetime(&end_date.and_hms_opt(0, 0, 0)?)
                .timestamp();
            return Some((start, end_excl, "year"));
        }
    }
    None
}

/// Normalizes street addresses for consistent FTM deduplication (`--group-by locatable.address`).
pub fn normalize_address(raw: &str) -> String {
    let collapsed = collapse_ascii_whitespace(raw).to_ascii_lowercase();
    collapsed
        .trim_end_matches([',', '.', ';'])
        .trim()
        .to_owned()
}

pub(crate) fn json_val_to_str(val: &JsonValue) -> Option<String> {
    match val {
        JsonValue::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_owned())
        }
        JsonValue::Number(n) => Some(n.to_string()),
        JsonValue::Bool(b) => Some(b.to_string()),
        JsonValue::Null | JsonValue::Array(_) | JsonValue::Object(_) => None,
    }
}

pub(crate) fn each_item_slot(
    list_field: &str,
    obj: &JsonMap<String, JsonValue>,
    idx: usize,
) -> String {
    if let Some(item_id) = obj
        .get("id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        format!("{list_field}[{item_id}]")
    } else {
        format!("{list_field}[{idx}]")
    }
}

pub(crate) fn item_matches_when(
    obj: &JsonMap<String, JsonValue>,
    when: &BTreeMap<String, JsonValue>,
) -> bool {
    for (k, expected) in when {
        let Some(actual) = obj.get(k) else {
            return false;
        };
        let matched = match (expected, actual) {
            (JsonValue::String(e), JsonValue::String(a)) => a.trim().eq_ignore_ascii_case(e.trim()),
            (
                JsonValue::Null
                | JsonValue::Bool(_)
                | JsonValue::Number(_)
                | JsonValue::String(_)
                | JsonValue::Array(_)
                | JsonValue::Object(_),
                JsonValue::Null
                | JsonValue::Bool(_)
                | JsonValue::Number(_)
                | JsonValue::String(_)
                | JsonValue::Array(_)
                | JsonValue::Object(_),
            ) => actual == expected,
        };
        if !matched {
            return false;
        }
    }
    true
}

pub(crate) fn field_as_str(fields: &BTreeMap<String, JsonValue>, key: &str) -> Option<String> {
    match fields.get(key) {
        Some(JsonValue::String(s)) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_owned())
        }
        Some(JsonValue::Number(n)) => Some(n.to_string()),
        Some(JsonValue::Bool(b)) => Some(b.to_string()),
        Some(JsonValue::Null | JsonValue::Array(_) | JsonValue::Object(_)) | None => None,
    }
}

pub(crate) fn field_as_f64(fields: &BTreeMap<String, JsonValue>, key: &str) -> Option<f64> {
    match fields.get(key) {
        Some(JsonValue::Number(n)) => n.as_f64(),
        Some(JsonValue::String(s)) => s.trim().parse::<f64>().ok(),
        Some(JsonValue::Null | JsonValue::Bool(_) | JsonValue::Array(_) | JsonValue::Object(_))
        | None => None,
    }
}

pub(crate) fn field_as_string_list(fields: &BTreeMap<String, JsonValue>, key: &str) -> Vec<String> {
    match fields.get(key) {
        Some(JsonValue::Array(items)) => items
            .iter()
            .filter_map(|v| match v {
                JsonValue::String(s) => {
                    let t = s.trim();
                    (!t.is_empty()).then(|| t.to_owned())
                }
                JsonValue::Number(n) => Some(n.to_string()),
                JsonValue::Bool(b) => Some(b.to_string()),
                JsonValue::Null | JsonValue::Array(_) | JsonValue::Object(_) => None,
            })
            .collect(),
        Some(JsonValue::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Vec::new()
            } else {
                vec![t.to_owned()]
            }
        }
        Some(JsonValue::Number(n)) => vec![n.to_string()],
        Some(JsonValue::Null | JsonValue::Bool(_) | JsonValue::Object(_)) | None => Vec::new(),
    }
}

pub(crate) fn resolve_slot_or_literal_opt<'a, F>(
    spec_val: Option<&str>,
    get: &F,
    default_lit: &str,
) -> String
where
    F: Fn(&str) -> Option<&'a JsonValue>,
{
    let Some(sv) = spec_val else {
        return default_lit.to_owned();
    };
    if let Some(JsonValue::String(s)) = get(sv) {
        let t = s.trim();
        if !t.is_empty() {
            return t.to_owned();
        }
    }
    sv.trim().to_owned()
}

pub(crate) fn scale_to_micros(val: f64) -> i64 {
    if val.is_nan() {
        return 0;
    }
    let scaled = (val * 1_000_000.0).round();
    if scaled.is_nan() {
        return 0;
    }
    if scaled == f64::INFINITY || scaled >= i64::MAX as f64 {
        return i64::MAX;
    }
    if scaled == f64::NEG_INFINITY || scaled <= i64::MIN as f64 {
        return i64::MIN;
    }
    scaled as i64
}

const EXTERNAL_REF_SCHEMES: &[&str] = &[
    "archive",
    "arxiv",
    "blake3",
    "cage",
    "case",
    "cfr",
    "cik",
    "court",
    "cve",
    "data",
    "docket",
    "doi",
    "edgar",
    "ein",
    "exhibit",
    "fedreg",
    "file",
    "filing",
    "foia",
    "ftp",
    "ftps",
    "geo",
    "git",
    "gs",
    "http",
    "https",
    "ipfs",
    "isbn",
    "issn",
    "lei",
    "local",
    "mailto",
    "md5",
    "oig",
    "orcid",
    "pacer",
    "piid",
    "pmc",
    "pmid",
    "proviso",
    "record",
    "rfc",
    "ror",
    "s3",
    "sam",
    "sec",
    "sha256",
    "tel",
    "uei",
    "urn",
    "usaspending",
    "usc",
    "wikidata",
];

fn is_valid_kb_prefix(prefix: &str) -> bool {
    let mut chars = prefix.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

fn split_normalized_citation_ref(raw: &str) -> Option<(&str, &str)> {
    let mut s = raw.trim();
    if let Some(inner) = s.strip_prefix("[[").and_then(|t| t.strip_suffix("]]")) {
        let target = inner.split_once('|').map_or(inner, |(t, _)| t);
        s = target.trim();
    }
    if s.is_empty() || s.contains("://") {
        return None;
    }
    let (Some(prefix), rest) = split_entry_ref(s) else {
        return None;
    };
    if rest.is_empty() || rest.starts_with(char::is_whitespace) {
        return None;
    }
    let target = rest.split_once(['#', '^']).map_or(rest, |(head, _)| head);
    if target.is_empty() {
        return None;
    }
    Some((prefix, target))
}

/// Returns `true` when `raw` looks like an internal KB handle (`kb:<id>` or `<kb>:<id>`)
/// rather than an external URL, file path, or standard external URI/identifier scheme.
pub fn is_kb_self_citation_ref(raw: &str) -> bool {
    let Some((prefix, target)) = split_normalized_citation_ref(raw) else {
        return false;
    };
    let prefix_lower = prefix.to_ascii_lowercase();
    if prefix_lower == "kb" {
        return true;
    }
    if EXTERNAL_REF_SCHEMES.contains(&prefix_lower.as_str()) {
        return false;
    }
    if prefix.len() == 1 && (target.starts_with('/') || target.starts_with('\\')) {
        return false;
    }
    is_valid_kb_prefix(prefix) && EntryId::parse_lenient(target).is_ok()
}

/// Library-aware KB self-citation check: rejects `kb:<id>` and `<known_kb>:<id>` (case-insensitive)
/// after normalizing `[[...|alias]]` wikilinks and stripping `#`/`^` fragment suffixes.
pub fn is_kb_self_citation_ref_with_kbs(raw: &str, known_kbs: &[String]) -> bool {
    let Some((prefix, target)) = split_normalized_citation_ref(raw) else {
        return false;
    };
    if prefix.eq_ignore_ascii_case("kb") {
        return true;
    }
    known_kbs.iter().any(|kb| kb.eq_ignore_ascii_case(prefix))
        && EntryId::parse_lenient(target).is_ok()
}

/// Returns `true` if a `MetaRecord` is a promoting verification record under `policy`
/// (positive verdict, non-empty `source_ref` or `source_hash`, non-KB self-cite, and tier policy).
pub fn is_promoting_verification(rec: &MetaRecord, policy: &EpistemicPolicySpec) -> bool {
    is_promoting_verification_with_kbs(rec, policy, None)
}

/// Library-aware variant of `is_promoting_verification` checking `<known_kb>:<id>` when supplied.
pub fn is_promoting_verification_with_kbs(
    rec: &MetaRecord,
    policy: &EpistemicPolicySpec,
    known_kbs: Option<&[String]>,
) -> bool {
    if rec.kind != MetaKind::Verification {
        return false;
    }
    let verdict_lower = rec
        .verdict
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    if !verdict_lower.as_deref().is_none_or(|v| v == "verified") {
        return false;
    }
    let source_tier = rec
        .data
        .get("source_tier")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let source_ref = rec
        .source_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let source_hash = rec
        .data
        .get("source_hash")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if source_ref.is_none() && source_hash.is_none() {
        return false;
    }
    let is_self_cite = source_ref.is_some_and(|r| match known_kbs {
        Some(kbs) => is_kb_self_citation_ref_with_kbs(r, kbs),
        None => is_kb_self_citation_ref(r),
    });
    if !policy.allow_kb_self_citation && is_self_cite {
        return false;
    }
    match source_tier {
        Some(tier) => matches!(tier.to_ascii_uppercase().as_str(), "1A" | "1B" | "2"),
        None => !policy.require_primary_tier,
    }
}

pub(crate) fn eval_verification_state(
    parsed: &fes2_patch::ParsedEntry,
    rec: &MetaRecord,
    superseded_ids: &BTreeSet<&str>,
    superseded_layers: Option<&fes2_model::SupersededLayerIndex>,
) -> &'static str {
    if superseded_ids.contains(rec.id.as_str()) {
        return "superseded";
    }
    match fes2_patch::evaluate_verification_with_superseded_layers(parsed, rec, superseded_layers) {
        Some(VerificationStatus::Fresh) => "fresh",
        Some(VerificationStatus::Stale { .. }) => "stale",
        Some(VerificationStatus::Superseded { .. }) => "superseded",
        None => "unverified",
    }
}
