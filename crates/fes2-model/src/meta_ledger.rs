//! Byte-tolerant `.kb/meta/<encoded-id>.jsonl` ledger parsing and delete-boundary slicing.

use crate::meta::{MetaKind, MetaRecord};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One skipped malformed or non-UTF-8 line from tolerant `.kb/meta/` JSONL parsing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkippedMetaLine {
    pub line_number: usize,
    pub error: String,
}

/// Result of tolerant `.kb/meta/<encoded>.jsonl` parsing with delete-boundary slicing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedMetaLedger {
    /// All valid records parsed from the file (including before any `deleted` boundary).
    pub all_records: Vec<MetaRecord>,
    /// Active records strictly AFTER the latest `deleted` tombstone boundary (including a
    /// corrupted/torn tombstone line whose raw text still carries `"verdict":"deleted"` or
    /// `"tombstone":true`).
    pub active_records: Vec<MetaRecord>,
    /// Malformed or non-UTF-8 non-blank lines skipped during tolerant parsing.
    pub skipped_lines: Vec<SkippedMetaLine>,
    /// `true` when the latest record or corrupt tombstone boundary in the ledger is a deletion
    /// boundary with no subsequent valid records (even if followed by non-tombstone corrupt tail lines).
    pub ended_at_delete_boundary: bool,
}

/// Returns `true` when `record` marks a deletion boundary (`work_log` with `verdict: "deleted"` or `data.tombstone: true`).
pub fn is_delete_boundary_record(record: &MetaRecord) -> bool {
    record.kind == MetaKind::WorkLog
        && (record
            .verdict
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case("deleted"))
            || record.data.get("tombstone") == Some(&Value::Bool(true)))
}

/// Slices `records` to only those strictly AFTER the latest delete boundary, so a re-created
/// entry with the same ID never reads historical records from before deletion.
pub fn active_records_after_delete(records: &[MetaRecord]) -> &[MetaRecord] {
    match records.iter().rposition(is_delete_boundary_record) {
        Some(idx) => &records[idx + 1..],
        None => records,
    }
}

fn trim_ascii_bytes(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(start, |i| i + 1);
    &bytes[start..end]
}

fn looks_like_corrupt_delete_tombstone(raw_line: &str) -> bool {
    let compact: String = raw_line
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    compact.contains("\"verdict\":\"deleted\"") || compact.contains("\"tombstone\":true")
}

/// Tolerantly parses raw `.kb/meta/<encoded>.jsonl` bytes line-by-line (splitting on `b'\n'`):
/// - Skips blank/whitespace-only lines silently.
/// - Records non-UTF-8 lines (e.g. a crash-torn multibyte UTF-8 sequence) and malformed JSON lines
///   in `skipped_lines` without dropping valid records on other lines.
/// - Slices `active_records` strictly after the latest delete boundary (including a corrupted
///   tombstone line carrying `"verdict": "deleted"` or `"tombstone": true`).
pub fn parse_meta_jsonl_bytes_tolerant(raw: &[u8]) -> ParsedMetaLedger {
    if raw.is_empty() {
        return ParsedMetaLedger::default();
    }
    let body = raw.strip_suffix(b"\n").unwrap_or(raw);
    let mut all_records = Vec::new();
    let mut skipped_lines = Vec::new();
    let mut active_start: Option<usize> = None;

    for (idx, raw_line) in body.split(|&b| b == b'\n').enumerate() {
        let trimmed_bytes = trim_ascii_bytes(raw_line);
        if trimmed_bytes.is_empty() {
            continue;
        }
        let Ok(trimmed_str) = std::str::from_utf8(trimmed_bytes) else {
            let lossy = String::from_utf8_lossy(trimmed_bytes);
            if looks_like_corrupt_delete_tombstone(&lossy) {
                active_start = Some(all_records.len());
            }
            let err_msg = match std::str::from_utf8(trimmed_bytes) {
                Ok(_) => "invalid UTF-8".to_owned(),
                Err(e) => format!("invalid UTF-8: {e}"),
            };
            skipped_lines.push(SkippedMetaLine {
                line_number: idx + 1,
                error: err_msg,
            });
            continue;
        };
        match serde_json::from_str::<MetaRecord>(trimmed_str) {
            Ok(rec) => {
                let is_del = is_delete_boundary_record(&rec);
                all_records.push(rec);
                if is_del {
                    active_start = Some(all_records.len());
                }
            }
            Err(err) => {
                if looks_like_corrupt_delete_tombstone(trimmed_str) {
                    active_start = Some(all_records.len());
                }
                skipped_lines.push(SkippedMetaLine {
                    line_number: idx + 1,
                    error: err.to_string(),
                });
            }
        }
    }

    let ended_at_delete_boundary = active_start == Some(all_records.len());
    let active_records = match active_start {
        Some(start) => all_records[start..].to_vec(),
        None => all_records.clone(),
    };
    ParsedMetaLedger {
        all_records,
        active_records,
        skipped_lines,
        ended_at_delete_boundary,
    }
}

/// Tolerantly parses a UTF-8 `.kb/meta/<encoded>.jsonl` string (delegating to
/// [`parse_meta_jsonl_bytes_tolerant`]).
pub fn parse_meta_jsonl_tolerant(raw: &str) -> ParsedMetaLedger {
    parse_meta_jsonl_bytes_tolerant(raw.as_bytes())
}
