//! Parses a Proviso sweep payload into the scope, verdict and note of a sweep record.
//!
//! A result that says something is absent is accepted only when the payload shows clean and
//! complete coverage.

use crate::meta::proviso_common::{
    clean_opt, compute_effective_is_clean, copy_structured_coverage, explicit_is_clean,
    extract_primary_source, is_extract_payload, is_ocr_grep_miss, is_operational_blocker,
    join_non_empty_strings, normalize_outcome, pick_str, verbatim_text_layer,
};
use fes2_model::{ErrorCode, FesError};
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) struct ParsedProvisoSweep {
    pub scope: String,
    pub verdict: String,
    pub note: String,
    pub data: BTreeMap<String, Value>,
}

pub(crate) fn parse_proviso_sweep_value(
    root: &Value,
    cli_scope: Option<String>,
    cli_note: Option<String>,
) -> Result<ParsedProvisoSweep, FesError> {
    if !root.is_object() {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "Proviso payload must be a JSON object",
        ));
    }
    let is_investigate = is_investigate_bundle(root);
    let outcome_raw = resolve_sweep_outcome(root, is_investigate)?;
    let normalized = normalize_outcome(&outcome_raw);

    let verdict = evaluate_sweep_verdict(root, &outcome_raw, &normalized, is_investigate)?;
    let scope = derive_sweep_scope(root, cli_scope);
    let note = derive_sweep_note(root, cli_note, &outcome_raw, &scope);

    let mut data = BTreeMap::new();
    data.insert(
        "proviso_outcome".to_owned(),
        Value::String(outcome_raw.clone()),
    );
    copy_sweep_metadata(root, &normalized, is_investigate, &mut data);

    Ok(ParsedProvisoSweep {
        scope,
        verdict,
        note,
        data,
    })
}

fn evaluate_sweep_verdict(
    root: &Value,
    outcome_raw: &str,
    normalized: &str,
    is_investigate: bool,
) -> Result<String, FesError> {
    if is_operational_blocker(normalized) {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!("Proviso outcome '{outcome_raw}' cannot be recorded as a negative sweep"),
        )
        .with_suggestion(
            "Log this operational blocker with 'fes meta log <id> --kind work-log --note \"...\"' instead of a sweep.",
        ));
    }
    if is_ocr_grep_miss(root, normalized) {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "Proviso extract OCR grep miss (outcome='Hit', grep_matched=false) cannot be recorded as a sweep",
        )
        .with_suggestion(
            "OCR misses do not corroborate hits or absence; log with 'fes meta log <id> --kind work-log --note \"...\"'.",
        ));
    }
    match normalized {
        "verifiedabsence" => {
            ensure_clean_absence(root, is_investigate)?;
            Ok("supports_absence".to_owned())
        }
        "hit" => {
            if is_investigate && !is_investigate_complete(root) {
                return Err(incomplete_investigate_error());
            }
            Ok("corroborates".to_owned())
        }
        _ => Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!("unsupported Proviso outcome '{outcome_raw}'"),
        )
        .with_did_you_mean(
            [
                "VerifiedAbsence",
                "Hit",
                "AccessBlocker",
                "RateLimited",
                "AwaitingHuman",
                "Held",
            ]
            .map(str::to_owned)
            .to_vec(),
        )),
    }
}

fn ensure_clean_absence(root: &Value, is_investigate: bool) -> Result<(), FesError> {
    if root.get("grep_matched").and_then(Value::as_bool) == Some(true) {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "Proviso VerifiedAbsence payload cannot have grep_matched=true",
        )
        .with_suggestion(
            "Inspect the matched text and record a verification or log with 'fes meta log <id> --kind work-log --note \"...\"'.",
        ));
    }
    if is_investigate {
        if explicit_is_clean(root) == Some(false)
            || !is_investigate_complete(root)
            || has_unclean_investigate_child(root)
        {
            return Err(incomplete_investigate_error());
        }
        return Ok(());
    }
    if is_extract_payload(root) {
        return ensure_clean_extract_absence(root);
    }
    if !compute_effective_is_clean(root) {
        return Err(unclean_absence_error());
    }
    Ok(())
}

fn ensure_clean_extract_absence(root: &Value) -> Result<(), FesError> {
    match verbatim_text_layer(root) {
        Some(false) => Err(FesError::new(
            ErrorCode::ValidationFailed,
            "Proviso extract with non-verbatim OCR text layer (verbatim_text_layer=false) cannot corroborate VerifiedAbsence",
        )
        .with_suggestion(
            "Log OCR-only negative checks with 'fes meta log <id> --kind work-log --note \"...\"'.",
        )),
        Some(true) => {
            if let Some(explicit) = explicit_is_clean(root) {
                return if explicit {
                    Ok(())
                } else {
                    Err(unclean_absence_error())
                };
            }
            if root.get("coverage").is_some() && !compute_effective_is_clean(root) {
                return Err(unclean_absence_error());
            }
            Ok(())
        }
        None => {
            if has_clean_coverage_object(root) {
                Ok(())
            } else {
                Err(FesError::new(
                    ErrorCode::ValidationFailed,
                    "Proviso extract VerifiedAbsence requires provenance.verbatim_text_layer == true (or explicit clean coverage)",
                )
                .with_suggestion(
                    "Verify the document has a verbatim text layer or log with 'fes meta log <id> --kind work-log --note \"...\"'.",
                ))
            }
        }
    }
}

fn has_clean_coverage_object(root: &Value) -> bool {
    if root.get("is_clean").and_then(Value::as_bool) == Some(false) {
        return false;
    }
    let Some(cov) = root.get("coverage").and_then(Value::as_object) else {
        return false;
    };
    if let Some(explicit) = cov.get("is_clean").and_then(Value::as_bool) {
        return explicit;
    }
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

fn incomplete_investigate_error() -> FesError {
    FesError::new(
        ErrorCode::ValidationFailed,
        "Proviso investigate bundle requires summary.is_complete == true with clean child outcomes",
    )
    .with_suggestion(
        "Incomplete investigate bundles cannot corroborate absence; log partial coverage with 'fes meta log <id> --kind work-log --note \"...\"'.",
    )
}

fn unclean_absence_error() -> FesError {
    FesError::new(
        ErrorCode::ValidationFailed,
        "Proviso VerifiedAbsence sweep requires coverage.is_clean == true (or non-empty queried with empty rate_limited/errored)",
    )
    .with_suggestion(
        "Incomplete coverage cannot corroborate absence; log with 'fes meta log <id> --kind work-log --note \"...\"'.",
    )
}

fn is_investigate_bundle(root: &Value) -> bool {
    root.get("outcomes").is_some()
        || root
            .get("summary")
            .and_then(|s| s.get("is_complete"))
            .is_some()
        || root.get("investigated_sources").is_some()
}

fn resolve_sweep_outcome(root: &Value, is_investigate: bool) -> Result<String, FesError> {
    if let Some(s) = root
        .get("outcome")
        .or_else(|| root.get("status"))
        .and_then(Value::as_str)
    {
        return Ok(s.to_owned());
    }
    if is_investigate {
        if let Some(s) = root
            .get("summary")
            .and_then(|sm| sm.get("outcome"))
            .and_then(Value::as_str)
        {
            return Ok(s.to_owned());
        }
        if let Some(derived) = derive_investigate_outcome(root) {
            return Ok(derived);
        }
    }
    Err(FesError::new(
        ErrorCode::ValidationFailed,
        "Proviso payload missing 'outcome' string",
    ))
}

fn derive_investigate_outcome(root: &Value) -> Option<String> {
    let items: Vec<&Value> = match root.get("outcomes")? {
        Value::Object(map) => map.values().collect(),
        Value::Array(arr) => arr.iter().collect(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => return None,
    };
    if items.is_empty() {
        return None;
    }
    let mut saw_absence = false;
    let mut first_blocker: Option<String> = None;
    let mut first_hit: Option<String> = None;
    for child in items {
        let raw = child
            .get("outcome")
            .or_else(|| child.get("status"))
            .and_then(Value::as_str)?;
        let norm = normalize_outcome(raw);
        if is_operational_blocker(&norm) {
            if first_blocker.is_none() {
                first_blocker = Some(raw.to_owned());
            }
        } else if norm == "hit" {
            if first_hit.is_none() {
                first_hit = Some(raw.to_owned());
            }
        } else if norm == "verifiedabsence" {
            saw_absence = true;
        } else {
            return None;
        }
    }
    first_blocker
        .or(first_hit)
        .or_else(|| saw_absence.then(|| "VerifiedAbsence".to_owned()))
}

fn is_investigate_complete(root: &Value) -> bool {
    root.get("summary")
        .and_then(|s| s.get("is_complete"))
        .and_then(Value::as_bool)
        == Some(true)
}

fn has_unclean_investigate_child(root: &Value) -> bool {
    let items: Vec<&Value> = match root.get("outcomes") {
        Some(Value::Object(map)) => map.values().collect(),
        Some(Value::Array(arr)) => arr.iter().collect(),
        None | Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
            return true;
        }
    };
    if items.is_empty() {
        return true;
    }
    items.into_iter().any(|child| {
        let Some(raw) = child
            .get("outcome")
            .or_else(|| child.get("status"))
            .and_then(Value::as_str)
        else {
            return true;
        };
        if normalize_outcome(raw) != "verifiedabsence" {
            return true;
        }
        ensure_clean_absence(child, false).is_err()
    })
}

fn derive_sweep_scope(root: &Value, cli_scope: Option<String>) -> String {
    clean_opt(cli_scope)
        .or_else(|| pick_str(root, &["scope", "source"]))
        .or_else(|| extract_primary_source(root))
        .or_else(|| pick_str(root, &["target"]))
        .or_else(|| derive_investigated_sources_scope(root))
        .unwrap_or_else(|| "proviso".to_owned())
}

fn derive_investigated_sources_scope(root: &Value) -> Option<String> {
    if let Some(joined) = join_non_empty_strings(root.get("investigated_sources")) {
        return Some(joined);
    }
    let map = root.get("outcomes")?.as_object()?;
    let mut keys: Vec<String> = map
        .keys()
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty())
        .collect();
    keys.sort();
    (!keys.is_empty()).then(|| keys.join(", "))
}

fn derive_sweep_note(
    root: &Value,
    cli_note: Option<String>,
    outcome_raw: &str,
    scope: &str,
) -> String {
    if let Some(n) = clean_opt(cli_note) {
        return n;
    }
    if let Some(n) = pick_str(root, &["note"]) {
        return n;
    }
    let base = pick_str(root, &["searched"])
        .or_else(|| pick_str(root, &["summary"]))
        .unwrap_or_else(|| format!("Proviso {outcome_raw} sweep on {scope}"));
    let mut suffixes = Vec::new();
    for (key, label) in [("not_searched", "not_searched"), ("caveats", "caveats")] {
        let val = root
            .get(key)
            .or_else(|| root.get("coverage").and_then(|c| c.get(key)));
        if let Some(joined) = join_non_empty_strings(val) {
            suffixes.push(format!("{label}: {joined}"));
        }
    }
    if suffixes.is_empty() {
        base
    } else {
        format!("{base} ({})", suffixes.join("; "))
    }
}

fn copy_sweep_metadata(
    root: &Value,
    normalized: &str,
    is_investigate: bool,
    data: &mut BTreeMap<String, Value>,
) {
    let cov = root.get("coverage");
    if normalized == "verifiedabsence" {
        let clean = if is_investigate {
            is_investigate_complete(root)
        } else if is_extract_payload(root) && cov.is_none() && explicit_is_clean(root).is_none() {
            true
        } else {
            compute_effective_is_clean(root)
        };
        data.insert("is_clean".to_owned(), Value::Bool(clean));
    } else if let Some(explicit) = explicit_is_clean(root) {
        data.insert("is_clean".to_owned(), Value::Bool(explicit));
    }
    for key in ["asked", "not_searched", "caveats"] {
        if let Some(val) = root.get(key).or_else(|| cov.and_then(|c| c.get(key))) {
            data.insert(key.to_owned(), val.clone());
        }
    }
    for key in [
        "searched",
        "probes",
        "target",
        "raw_sha256",
        "archived",
        "provenance",
        "investigated_sources",
    ] {
        if let Some(val) = root.get(key) {
            data.insert(key.to_owned(), val.clone());
        }
    }
    if is_investigate {
        if let Some(summary) = root.get("summary") {
            data.insert("summary".to_owned(), summary.clone());
        }
    }
    if let Some(vtl) = verbatim_text_layer(root) {
        data.insert("verbatim_text_layer".to_owned(), Value::Bool(vtl));
    }
    copy_structured_coverage(root, data);
}
