use fes2_model::{ErrorCode, FesError};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

pub(crate) struct ParsedProvisoSweep {
    pub scope: String,
    pub verdict: String,
    pub note: String,
    pub data: BTreeMap<String, Value>,
}

pub(crate) fn parse_proviso_sweep(
    path: &Path,
    cli_scope: Option<String>,
    cli_note: Option<String>,
) -> Result<ParsedProvisoSweep, FesError> {
    let raw = read_payload(path)?;
    let root: Value = serde_json::from_str(&raw).map_err(|err| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid Proviso JSON payload: {err}"),
        )
    })?;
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
    let normalized = outcome_raw
        .trim()
        .to_ascii_lowercase()
        .replace(['_', '-', ' '], "");

    let verdict = match normalized.as_str() {
        "accessblocker" | "ratelimited" | "awaitinghuman" | "held" => {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "Proviso outcome '{outcome_raw}' cannot be recorded as a negative sweep"
                ),
            )
            .with_suggestion(
                "Log this operational blocker with 'fes meta log <id> --kind work-log --note \"...\"' instead of a sweep.",
            ));
        }
        "verifiedabsence" => {
            let is_clean = root
                .get("coverage")
                .and_then(|c| c.get("is_clean"))
                .or_else(|| root.get("is_clean"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !is_clean {
                return Err(FesError::new(
                    ErrorCode::ValidationFailed,
                    "Proviso VerifiedAbsence sweep requires coverage.is_clean == true",
                )
                .with_suggestion(
                    "Incomplete coverage cannot corroborate absence; log with 'fes meta log <id> --kind work-log'.",
                ));
            }
            "supports_absence".to_owned()
        }
        "hit" => "corroborates".to_owned(),
        _ => {
            return Err(FesError::new(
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
            ));
        }
    };

    let scope = cli_scope
        .or_else(|| pick_str(&root, &["scope", "source", "query"]))
        .unwrap_or_else(|| "proviso".to_owned());
    let note = cli_note
        .or_else(|| pick_str(&root, &["note", "summary"]))
        .unwrap_or_else(|| format!("Proviso {outcome_raw} sweep on {scope}"));

    let mut data = BTreeMap::new();
    data.insert(
        "proviso_outcome".to_owned(),
        Value::String(outcome_raw.to_owned()),
    );
    copy_coverage_fields(&root, &mut data);

    Ok(ParsedProvisoSweep {
        scope,
        verdict,
        note,
        data,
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

fn pick_str(root: &Value, keys: &[&str]) -> Option<String> {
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

fn copy_coverage_fields(root: &Value, data: &mut BTreeMap<String, Value>) {
    let cov = root.get("coverage");
    for key in ["is_clean", "asked", "not_searched", "caveats"] {
        if let Some(val) = cov.and_then(|c| c.get(key)).or_else(|| root.get(key)) {
            data.insert(key.to_owned(), val.clone());
        }
    }
}
