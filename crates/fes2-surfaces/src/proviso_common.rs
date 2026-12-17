use fes2_model::{ErrorCode, FesError};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

pub(crate) fn parse_proviso_json(path: &Path) -> Result<Value, FesError> {
    let raw = read_payload(path)?;
    serde_json::from_str(&raw).map_err(|err| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid Proviso JSON payload: {err}"),
        )
    })
}

fn read_payload(path: &Path) -> Result<String, FesError> {
    if path == Path::new("-") {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed reading Proviso payload from stdin: {e}"),
            )
        })?;
        return Ok(buf);
    }
    std::fs::read_to_string(path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading Proviso file '{}': {e}", path.display()),
        )
    })
}

pub(crate) fn normalize_outcome(raw: &str) -> String {
    raw.trim().to_ascii_lowercase().replace(['_', '-', ' '], "")
}

pub(crate) fn is_operational_blocker(normalized: &str) -> bool {
    matches!(
        normalized,
        "accessblocker" | "ratelimited" | "awaitinghuman" | "held"
    )
}

pub(crate) fn is_ocr_grep_miss(root: &Value, normalized_outcome: &str) -> bool {
    normalized_outcome == "hit" && root.get("grep_matched").and_then(Value::as_bool) == Some(false)
}

pub(crate) fn verbatim_text_layer(root: &Value) -> Option<bool> {
    root.get("provenance")
        .and_then(|p| p.get("verbatim_text_layer"))
        .or_else(|| root.get("verbatim_text_layer"))
        .and_then(Value::as_bool)
}

pub(crate) fn is_extract_payload(root: &Value) -> bool {
    pick_str(root, &["target"]).is_some()
        && (root.get("raw_sha256").is_some()
            || root.get("archived").is_some()
            || root.get("provenance").is_some()
            || root.get("grep_matched").is_some()
            || root.get("matches").is_some())
}

pub(crate) fn explicit_is_clean(root: &Value) -> Option<bool> {
    root.get("coverage")
        .and_then(|c| c.get("is_clean"))
        .or_else(|| root.get("is_clean"))
        .and_then(Value::as_bool)
}

pub(crate) fn compute_effective_is_clean(root: &Value) -> bool {
    if let Some(explicit) = explicit_is_clean(root) {
        return explicit;
    }
    let Some(cov) = root.get("coverage").and_then(Value::as_object) else {
        return false;
    };
    let queried_non_empty = cov
        .get("queried")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    let rate_limited_empty = cov
        .get("rate_limited")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty);
    let errored_empty = cov
        .get("errored")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty);
    queried_non_empty && rate_limited_empty && errored_empty
}

pub(crate) fn extract_primary_source(root: &Value) -> Option<String> {
    first_source_from_array(root.get("asked"))
        .or_else(|| first_source_from_array(root.get("coverage").and_then(|c| c.get("asked"))))
        .or_else(|| first_source_from_array(root.get("probes")))
        .or_else(|| join_non_empty_strings(root.get("coverage").and_then(|c| c.get("queried"))))
}

fn first_source_from_array(val: Option<&Value>) -> Option<String> {
    val?.as_array()?.iter().find_map(|item| {
        item.get("source")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    })
}

pub(crate) fn join_non_empty_strings(val: Option<&Value>) -> Option<String> {
    let parts: Vec<String> = val?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

pub(crate) fn pick_str(root: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(s) = root.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

pub(crate) fn clean_opt(opt: Option<String>) -> Option<String> {
    opt.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

pub(crate) fn copy_structured_coverage(root: &Value, data: &mut BTreeMap<String, Value>) {
    let Some(cov) = root.get("coverage").and_then(Value::as_object) else {
        return;
    };
    let mut out = Map::new();
    for key in [
        "is_clean",
        "queried",
        "responsive",
        "rate_limited",
        "errored",
        "cache_age_s",
    ] {
        if let Some(val) = cov.get(key) {
            out.insert(key.to_owned(), val.clone());
        }
    }
    if !out.contains_key("is_clean") {
        out.insert(
            "is_clean".to_owned(),
            Value::Bool(compute_effective_is_clean(root)),
        );
    }
    if !out.is_empty() {
        data.insert("coverage".to_owned(), Value::Object(out));
    }
}
