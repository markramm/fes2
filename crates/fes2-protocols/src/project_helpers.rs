use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use fes2_model::{MetaKind, MetaRecord, VerificationStatus};
use fes2_patch::collapse_ascii_whitespace;
use serde_json::Value as JsonValue;
use serde_yaml::Value as YamlValue;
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

pub(crate) fn yaml_map_str<'a>(map: &'a serde_yaml::Mapping, key: &str) -> Option<&'a str> {
    map.get(YamlValue::String(key.to_owned()))
        .and_then(YamlValue::as_str)
}

pub(crate) fn yaml_map_bool(map: &serde_yaml::Mapping, key: &str) -> Option<bool> {
    map.get(YamlValue::String(key.to_owned()))
        .and_then(YamlValue::as_bool)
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
        Some(
            JsonValue::Null | JsonValue::Bool(_) | JsonValue::Number(_) | JsonValue::Object(_),
        )
        | None => Vec::new(),
    }
}

pub(crate) fn resolve_slot_or_literal(
    map: &serde_yaml::Mapping,
    fields: &BTreeMap<String, JsonValue>,
    slot: &str,
    default_lit: &str,
) -> String {
    let Some(spec_val) = yaml_map_str(map, slot) else {
        return default_lit.to_owned();
    };
    if let Some(JsonValue::String(s)) = fields.get(spec_val) {
        let t = s.trim();
        if !t.is_empty() {
            return t.to_owned();
        }
    }
    spec_val.trim().to_owned()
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

/// Returns `true` if a `MetaRecord` is a promoting verification record (non-negative verdict, non-self-cite, non-tier-3).
pub fn is_promoting_verification(rec: &MetaRecord) -> bool {
    if rec.kind != MetaKind::Verification {
        return false;
    }
    let verdict_lower = rec.verdict.as_deref().map(str::to_ascii_lowercase);
    if matches!(
        verdict_lower.as_deref(),
        Some("wrong" | "overstated" | "understated" | "unconfirmed")
    ) {
        return false;
    }
    let is_kb_self_cite = rec
        .source_ref
        .as_deref()
        .is_some_and(|s| s.trim().to_ascii_lowercase().starts_with("kb:"));
    let is_tier3 = rec
        .data
        .get("source_tier")
        .and_then(JsonValue::as_str)
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("3"));
    !is_kb_self_cite && !is_tier3
}

pub(crate) fn eval_verification_state(
    parsed: &fes2_patch::ParsedEntry,
    rec: &MetaRecord,
    superseded_ids: &BTreeSet<&str>,
) -> &'static str {
    if superseded_ids.contains(rec.id.as_str()) {
        return "superseded";
    }
    match fes2_patch::evaluate_verification(parsed, rec) {
        Some(VerificationStatus::Fresh) => "fresh",
        Some(VerificationStatus::Stale { .. }) => "stale",
        Some(VerificationStatus::Superseded { .. }) => "superseded",
        None => "unverified",
    }
}
