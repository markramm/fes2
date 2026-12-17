use crate::proviso_common::{
    clean_opt, copy_structured_coverage, extract_primary_source, is_extract_payload,
    is_ocr_grep_miss, is_operational_blocker, normalize_outcome, parse_proviso_json, pick_str,
    verbatim_text_layer,
};
use chrono::{Duration, Utc};
use fes2_model::{ErrorCode, FesError};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

pub(crate) struct VerifyProvisoInputs {
    pub verdict: String,
    pub source_ref: Option<String>,
    pub source_tier: Option<String>,
    pub source_hash: Option<String>,
    pub layer_hash: Option<String>,
    pub locator: Option<String>,
    pub excerpt: Option<String>,
    pub as_of: Option<String>,
    pub note: Option<String>,
}

pub(crate) struct ParsedProvisoVerify {
    pub source_ref: Option<String>,
    pub source_tier: Option<String>,
    pub source_hash: Option<String>,
    pub layer_hash: Option<String>,
    pub locator: Option<String>,
    pub excerpt: Option<String>,
    pub as_of: String,
    pub note: String,
    pub data: BTreeMap<String, Value>,
}

pub(crate) fn parse_proviso_verify(
    path: &Path,
    inputs: VerifyProvisoInputs,
) -> Result<ParsedProvisoVerify, FesError> {
    let root = parse_proviso_json(path)?;
    let outcome_raw = root
        .get("outcome")
        .or_else(|| root.get("status"))
        .and_then(Value::as_str)
        .ok_or_else(|| {
            FesError::new(
                ErrorCode::ValidationFailed,
                "Proviso payload missing 'outcome' string",
            )
        })?;
    let normalized = normalize_outcome(outcome_raw);
    validate_verify_outcome(&root, outcome_raw, &normalized)?;

    let detected_source = extract_primary_source(&root).or_else(|| pick_str(&root, &["source"]));
    let source_tier = validate_verify_tier(
        inputs.source_tier,
        &inputs.verdict,
        detected_source.as_deref(),
        is_extract_payload(&root),
    )?;

    let record_handle = extract_record_handle(&root);
    let source_ref = clean_opt(inputs.source_ref)
        .or_else(|| extract_source_ref(&root, record_handle.as_deref()));
    let source_hash = clean_opt(inputs.source_hash).or_else(|| extract_source_hash(&root));
    let layer_hash = clean_opt(inputs.layer_hash).or_else(|| extract_layer_hash(&root));
    let locator = clean_opt(inputs.locator).or_else(|| extract_locator(&root));
    let excerpt = clean_opt(inputs.excerpt).or_else(|| extract_excerpt(&root));
    let as_of = match clean_opt(inputs.as_of) {
        Some(explicit) => explicit,
        None => compute_as_of(&root)?,
    };

    if is_positive_verdict(&inputs.verdict) && source_ref.is_none() && source_hash.is_none() {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "Proviso Hit payload lacks verifiable source URL, record_id, target, or raw_sha256",
        )
        .with_suggestion(
            "Pass an explicit --source <ref> or verify against a Proviso search/extract Hit payload.",
        ));
    }

    let note = clean_opt(inputs.note).unwrap_or_else(|| {
        let label = detected_source
            .as_deref()
            .or(source_ref.as_deref())
            .unwrap_or("proviso");
        format!("Verified from Proviso Hit ({label})")
    });

    let mut data = BTreeMap::new();
    data.insert(
        "proviso_outcome".to_owned(),
        Value::String(outcome_raw.to_owned()),
    );
    if let Some(src) = detected_source {
        data.insert("proviso_source".to_owned(), Value::String(src));
    }
    if let Some(rec) = record_handle {
        data.insert("proviso_record".to_owned(), Value::String(rec));
    }
    if let Some(vtl) = verbatim_text_layer(&root) {
        data.insert("verbatim_text_layer".to_owned(), Value::Bool(vtl));
    }
    for key in ["searched", "archived", "provenance"] {
        if let Some(val) = root.get(key) {
            data.insert(key.to_owned(), val.clone());
        }
    }
    copy_structured_coverage(&root, &mut data);

    Ok(ParsedProvisoVerify {
        source_ref,
        source_tier,
        source_hash,
        layer_hash,
        locator,
        excerpt,
        as_of,
        note,
        data,
    })
}

fn validate_verify_outcome(
    root: &Value,
    outcome_raw: &str,
    normalized: &str,
) -> Result<(), FesError> {
    if normalized == "verifiedabsence" {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "Proviso VerifiedAbsence cannot verify a positive claim",
        )
        .with_suggestion(
            "Record clean negative coverage with 'fes meta sweep <id> --from-proviso <path|->' instead.",
        ));
    }
    if is_operational_blocker(normalized) {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!("Proviso outcome '{outcome_raw}' cannot verify a claim"),
        )
        .with_suggestion(
            "Log operational blockers with 'fes meta log <id> --kind work-log --note \"...\"'.",
        ));
    }
    if is_ocr_grep_miss(root, normalized) {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "Proviso extract OCR grep miss (outcome='Hit', grep_matched=false) cannot verify a claim",
        )
        .with_suggestion(
            "Inspect the OCR text layer manually or log with 'fes meta log <id> --kind work-log --note \"...\"'.",
        ));
    }
    if normalized != "hit" {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!("meta verify --from-proviso requires outcome 'Hit', found '{outcome_raw}'"),
        )
        .with_did_you_mean(vec!["Hit".to_owned()]));
    }
    Ok(())
}

fn validate_verify_tier(
    cli_tier: Option<String>,
    verdict: &str,
    detected_source: Option<&str>,
    is_extract: bool,
) -> Result<Option<String>, FesError> {
    let parsed = match clean_opt(cli_tier) {
        None => None,
        Some(raw) => {
            let upper = raw.to_ascii_uppercase();
            if matches!(upper.as_str(), "1A" | "1B" | "2" | "3") {
                Some(upper)
            } else {
                return Err(FesError::new(
                    ErrorCode::ValidationFailed,
                    format!("invalid --source-tier '{raw}'; expected 1A, 1B, 2, or 3"),
                )
                .with_did_you_mean(["1A", "1B", "2", "3"].map(str::to_owned).to_vec()));
            }
        }
    };
    if !is_positive_verdict(verdict) {
        return Ok(parsed);
    }
    match parsed.as_deref() {
        None => {
            let ctx = if is_extract {
                "arbitrary extract targets".to_owned()
            } else if let Some(src) = detected_source {
                format!("source '{src}'")
            } else {
                "Proviso hits".to_owned()
            };
            Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "meta verify --from-proviso requires explicit --source-tier 1A|1B|2; FeS2 never auto-promotes {ctx} to tier 1A"
                ),
            )
            .with_suggestion(
                "Pass --source-tier 1A (archived primary document), 1B (live system of record), or 2 (established original reporting).",
            ))
        }
        Some("3") => Err(FesError::new(
            ErrorCode::ValidationFailed,
            "Tier 3 commentary alone cannot promote an entry to verified (ADR-0008)",
        )
        .with_suggestion(
            "Verify against a Tier 1A, 1B, or 2 source, or log Tier 3 leads with 'fes meta log <id> --kind review'.",
        )),
        Some(_) => Ok(parsed),
    }
}

fn is_positive_verdict(verdict: &str) -> bool {
    let trimmed = verdict.trim();
    trimmed.is_empty() || trimmed.eq_ignore_ascii_case("verified")
}

fn first_result(root: &Value) -> Option<&Value> {
    root.get("results")?.as_array()?.first()
}

fn extract_record_handle(root: &Value) -> Option<String> {
    let first = first_result(root)?;
    let raw_id = first
        .get("meta")
        .and_then(|m| m.get("record_id"))
        .or_else(|| first.get("record_id"))
        .and_then(Value::as_str)?
        .trim();
    if raw_id.is_empty() {
        None
    } else if raw_id.starts_with("proviso:record:") {
        Some(raw_id.to_owned())
    } else {
        Some(format!("proviso:record:{raw_id}"))
    }
}

fn extract_source_ref(root: &Value, record_handle: Option<&str>) -> Option<String> {
    pick_str(root, &["target"])
        .or_else(|| first_result(root).and_then(|r| pick_str(r, &["url"])))
        .or_else(|| record_handle.map(str::to_owned))
}

fn extract_source_hash(root: &Value) -> Option<String> {
    let raw = pick_str(root, &["raw_sha256"])
        .or_else(|| {
            root.get("archived")
                .and_then(|a| a.get("raw"))
                .and_then(|r| pick_str(r, &["sha256"]))
        })
        .or_else(|| first_result(root).and_then(|r| pick_str(r, &["raw_sha256"])))?;
    normalize_digest_ref(&raw)
}

fn extract_layer_hash(root: &Value) -> Option<String> {
    let raw = root
        .get("archived")
        .and_then(|a| a.get("extracted"))
        .and_then(|e| pick_str(e, &["sha256"]))
        .or_else(|| pick_str(root, &["extracted_sha256", "layer_hash"]))?;
    normalize_digest_ref(&raw)
}

fn normalize_digest_ref(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains(':') {
        Some(trimmed.to_owned())
    } else if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(format!("sha256:{}", trimmed.to_ascii_lowercase()))
    } else {
        Some(trimmed.to_owned())
    }
}

fn extract_locator(root: &Value) -> Option<String> {
    if let Some(m) = root
        .get("matches")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    {
        if let Some(loc) = pick_str(m, &["locator"]) {
            return Some(loc);
        }
        let mut parts = Vec::new();
        for (field, prefix) in [("page", "page"), ("line", "line"), ("offset", "offset")] {
            if let Some(n) = m.get(field).and_then(Value::as_u64) {
                parts.push(format!("{prefix}:{n}"));
            }
        }
        if !parts.is_empty() {
            return Some(parts.join(","));
        }
    }
    first_result(root).and_then(|r| pick_str(r, &["locator"]))
}

fn extract_excerpt(root: &Value) -> Option<String> {
    root.get("matches")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|m| pick_str(m, &["text", "excerpt", "snippet", "match"]))
        .or_else(|| first_result(root).and_then(|r| pick_str(r, &["snippet", "excerpt", "text"])))
}

fn compute_as_of(root: &Value) -> Result<String, FesError> {
    let now = Utc::now();
    let Some(raw_val) = root
        .get("coverage")
        .and_then(|c| c.get("cache_age_s"))
        .filter(|v| !v.is_null())
    else {
        return Ok(now.format("%Y-%m-%d").to_string());
    };
    let Some(raw_secs) = raw_val.as_f64() else {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "Proviso coverage.cache_age_s must be a non-negative finite number",
        ));
    };
    let rounded = raw_secs.round();
    if !rounded.is_finite() || rounded < 0.0 || rounded >= (i64::MAX as f64) {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!("Proviso coverage.cache_age_s ({raw_secs}) is out of valid range"),
        ));
    }
    let secs = rounded as i64;
    let delta = Duration::try_seconds(secs).ok_or_else(|| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("Proviso coverage.cache_age_s ({raw_secs}) exceeds supported duration"),
        )
    })?;
    let effective = now.checked_sub_signed(delta).ok_or_else(|| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("Proviso coverage.cache_age_s ({raw_secs}) underflows valid date range"),
        )
    })?;
    Ok(effective.format("%Y-%m-%d").to_string())
}
