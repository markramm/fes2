use crate::error::{ErrorCode, FesError};
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Kind of record persisted in `.kb/artifacts/manifest.jsonl` (ADR-0008 §4, ADR-0009 §3).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactRecordKind {
    Raw,
    Layer,
}

impl ArtifactRecordKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Layer => "layer",
        }
    }
}

/// Kind of immutable derived artifact layer keyed by `(source_hash, layer_hash)` (ADR-0009 §3).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactLayerKind {
    ExtractedText,
    OcrText,
    Transcript,
    TableCsv,
    StructuredJson,
    Screenshot,
}

impl ArtifactLayerKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExtractedText => "extracted_text",
            Self::OcrText => "ocr_text",
            Self::Transcript => "transcript",
            Self::TableCsv => "table_csv",
            Self::StructuredJson => "structured_json",
            Self::Screenshot => "screenshot",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, FesError> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "extracted_text" | "extracted" | "text" => Ok(Self::ExtractedText),
            "ocr_text" | "ocr" => Ok(Self::OcrText),
            "transcript" => Ok(Self::Transcript),
            "table_csv" | "csv" => Ok(Self::TableCsv),
            "structured_json" | "json" => Ok(Self::StructuredJson),
            "screenshot" => Ok(Self::Screenshot),
            other => Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid artifact layer kind '{other}'"),
            )
            .with_did_you_mean(
                [
                    "extracted_text",
                    "ocr_text",
                    "transcript",
                    "table_csv",
                    "structured_json",
                    "screenshot",
                ]
                .map(str::to_owned)
                .to_vec(),
            )),
        }
    }
}

/// Storage backing for an artifact record: local `.kb/artifacts/` blob or zero-copy external archive reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ArtifactStorageLocation {
    LocalBlob {
        rel_path: String,
    },
    ArchiveRef {
        archive_root: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stored_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capture_id: Option<String>,
    },
}

/// One append-only JSONL record in `.kb/artifacts/manifest.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactLayerRecord {
    pub record_kind: ArtifactRecordKind,
    pub source_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_kind: Option<ArtifactLayerKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verbatim_text_layer: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes_layer_hash: Option<String>,
    pub size_bytes: u64,
    pub location: ArtifactStorageLocation,
    pub attached_at: DateTime<Utc>,
    pub actor: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub data: BTreeMap<String, serde_json::Value>,
}

impl ArtifactLayerRecord {
    /// Returns the content digest (`layer_hash` for derived layers, `source_hash` for raw blobs).
    pub fn content_hash(&self) -> &str {
        match self.record_kind {
            ArtifactRecordKind::Raw => &self.source_hash,
            ArtifactRecordKind::Layer => self.layer_hash.as_deref().unwrap_or(&self.source_hash),
        }
    }

    /// Validates that `Raw` records omit `layer_hash` and `Layer` records provide `layer_hash`.
    pub fn validate_record_kind_invariants(&self) -> Result<(), FesError> {
        match self.record_kind {
            ArtifactRecordKind::Layer if self.layer_hash.is_none() => Err(FesError::new(
                ErrorCode::ValidationFailed,
                "artifact layer record is missing required 'layer_hash'",
            )),
            ArtifactRecordKind::Raw if self.layer_hash.is_some() => Err(FesError::new(
                ErrorCode::ValidationFailed,
                "artifact raw record must not specify 'layer_hash'",
            )),
            ArtifactRecordKind::Layer | ArtifactRecordKind::Raw => Ok(()),
        }
    }
}

/// Canonicalizes `<64-hex>` or `sha256:<64-hex>` into `sha256:<lowercase-64-hex>`.
pub fn normalize_sha256_ref(raw: &str) -> Result<String, FesError> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
        .unwrap_or(trimmed);
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(format!("sha256:{}", hex.to_ascii_lowercase()))
    } else {
        Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid sha256 digest '{trimmed}'; expected 64 hex chars"),
        ))
    }
}

/// Parses `.kb/artifacts/manifest.jsonl` lines into `ArtifactLayerRecord` items.
pub fn parse_artifact_manifest_jsonl(raw: &str) -> Result<Vec<ArtifactLayerRecord>, FesError> {
    let mut out = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let rec: ArtifactLayerRecord = serde_json::from_str(trimmed).map_err(|err| {
            FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "corrupt .kb/artifacts/manifest.jsonl at line {}: {err}",
                    idx + 1
                ),
            )
        })?;
        rec.validate_record_kind_invariants().map_err(|err| {
            FesError::new(
                err.code,
                format!(
                    "corrupt .kb/artifacts/manifest.jsonl at line {}: {}",
                    idx + 1,
                    err.message
                ),
            )
        })?;
        out.push(rec);
    }
    Ok(out)
}

/// Precomputed map of superseded derived `layer_hash`es within a KB artifact manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SupersededLayerIndex {
    by_source_and_layer: BTreeMap<(String, String), String>,
    by_layer: BTreeMap<String, String>,
}

impl SupersededLayerIndex {
    pub fn is_empty(&self) -> bool {
        self.by_layer.is_empty()
    }

    /// Returns the newer replacement `layer_hash` if `layer_hash` has been superseded.
    pub fn replacement_for(&self, source_hash: Option<&str>, layer_hash: &str) -> Option<&str> {
        let norm_layer = normalize_sha256_ref(layer_hash).ok()?;
        if let Some(src_raw) = source_hash.map(str::trim).filter(|s| !s.is_empty()) {
            if let Ok(norm_src) = normalize_sha256_ref(src_raw) {
                return self
                    .by_source_and_layer
                    .get(&(norm_src, norm_layer))
                    .map(String::as_str);
            }
        }
        self.by_layer.get(&norm_layer).map(String::as_str)
    }

    pub fn superseded_layer_hashes(&self) -> Vec<String> {
        self.by_layer.keys().cloned().collect()
    }

    pub fn by_source_and_layer(&self) -> &BTreeMap<(String, String), String> {
        &self.by_source_and_layer
    }
}

/// Computes superseded derived `layer_hash`es from an ordered slice of manifest records.
///
/// A layer is superseded whenever a subsequent layer record for the same `source_hash`:
/// - explicitly declares `supersedes_layer_hash`, or
/// - attaches a newer distinct `layer_hash` for the same `(source_hash, layer_kind)`.
pub fn compute_superseded_layers(records: &[ArtifactLayerRecord]) -> SupersededLayerIndex {
    let mut active_by_source_kind: BTreeMap<(String, ArtifactLayerKind), String> = BTreeMap::new();
    let mut direct: BTreeMap<(String, String), String> = BTreeMap::new();

    for rec in records {
        if rec.record_kind != ArtifactRecordKind::Layer {
            continue;
        }
        let Ok(src) = normalize_sha256_ref(&rec.source_hash) else {
            continue;
        };
        let Some(Ok(new_layer)) = rec.layer_hash.as_deref().map(normalize_sha256_ref) else {
            continue;
        };
        if let Some(old_raw) = rec.supersedes_layer_hash.as_deref() {
            if let Ok(old_layer) = normalize_sha256_ref(old_raw) {
                if old_layer != new_layer {
                    direct.insert((src.clone(), old_layer), new_layer.clone());
                }
            }
        }
        if let Some(kind) = rec.layer_kind {
            if let Some(prev) = active_by_source_kind.insert((src.clone(), kind), new_layer.clone())
            {
                if prev != new_layer {
                    direct.remove(&(src.clone(), new_layer.clone()));
                    direct.insert((src, prev), new_layer);
                }
            }
        }
    }

    let mut by_source_and_layer = BTreeMap::new();
    let mut by_layer = BTreeMap::new();
    let max_hops = direct.len().saturating_add(1);
    for ((src, old_layer), first_next) in &direct {
        let mut cur = first_next.clone();
        let mut seen = BTreeSet::new();
        seen.insert(old_layer.clone());
        seen.insert(cur.clone());
        for _ in 0..max_hops {
            match direct.get(&(src.clone(), cur.clone())) {
                Some(next) if next != &cur => {
                    if !seen.insert(next.clone()) {
                        break;
                    }
                    cur = next.clone();
                }
                Some(_) | None => break,
            }
        }
        if cur != *old_layer {
            by_source_and_layer.insert((src.clone(), old_layer.clone()), cur.clone());
            by_layer.insert(old_layer.clone(), cur);
        }
    }

    SupersededLayerIndex {
        by_source_and_layer,
        by_layer,
    }
}

/// Deterministic 1-based line/row slice locator (`line:1420`, `lines:1420-1435`, `row:10`, `rows:10-20`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactSliceLocator {
    Line(usize),
    LineRange { start: usize, end: usize },
}

impl ArtifactSliceLocator {
    pub fn parse(raw: &str) -> Result<Self, FesError> {
        let trimmed = raw.trim();
        let lower = trimmed.to_ascii_lowercase();
        if let Some(rest) = lower
            .strip_prefix("line:")
            .or_else(|| lower.strip_prefix("row:"))
        {
            let n = parse_positive_line_num(rest, trimmed)?;
            return Ok(Self::Line(n));
        }
        if let Some(rest) = lower
            .strip_prefix("lines:")
            .or_else(|| lower.strip_prefix("rows:"))
        {
            let Some((a, b)) = rest.split_once('-') else {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "invalid slice locator '{trimmed}'; expected 'lines:<start>-<end>' (e.g. 'lines:1420-1435')"
                    ),
                ));
            };
            let start = parse_positive_line_num(a, trimmed)?;
            let end = parse_positive_line_num(b, trimmed)?;
            if start > end {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "invalid slice locator '{trimmed}': start line {start} > end line {end}"
                    ),
                ));
            }
            return Ok(Self::LineRange { start, end });
        }
        Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "invalid slice locator '{trimmed}'; expected 'line:<N>' or 'lines:<start>-<end>'"
            ),
        ))
    }

    pub const fn bounds(self) -> (usize, usize) {
        match self {
            Self::Line(n) => (n, n),
            Self::LineRange { start, end } => (start, end),
        }
    }

    pub fn to_canonical_string(self) -> String {
        match self {
            Self::Line(n) => format!("line:{n}"),
            Self::LineRange { start, end } if start == end => format!("line:{start}"),
            Self::LineRange { start, end } => format!("lines:{start}-{end}"),
        }
    }
}

fn parse_positive_line_num(raw: &str, full: &str) -> Result<usize, FesError> {
    let n = raw.trim().parse::<usize>().map_err(|_| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid line number in locator '{full}'"),
        )
    })?;
    if n == 0 {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("line numbers in locator '{full}' are 1-based and must be >= 1"),
        ));
    }
    Ok(n)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ArtifactAttachRequest {
    pub kb: Option<String>,
    pub file: Option<PathBuf>,
    pub archive_root: Option<String>,
    pub source_hash: Option<String>,
    pub source_ref: Option<String>,
    pub capture_id: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub data: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactAttachLayerRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub source_hash: String,
    pub layer_kind: ArtifactLayerKind,
    #[serde(default)]
    pub file: Option<PathBuf>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub archive_root: Option<String>,
    #[serde(default)]
    pub layer_hash: Option<String>,
    #[serde(default)]
    pub processor: Option<String>,
    #[serde(default)]
    pub verbatim_text_layer: Option<bool>,
    #[serde(default)]
    pub supersedes_layer_hash: Option<String>,
    #[serde(default)]
    pub source_ref: Option<String>,
    #[serde(default)]
    pub capture_id: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub data: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactIngestProvisoRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub payload: serde_json::Value,
    #[serde(default)]
    pub archive_root: Option<String>,
    #[serde(default)]
    pub processor: Option<String>,
    #[serde(default)]
    pub supersedes_layer_hash: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ArtifactVerifyRequest {
    pub kb: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactSliceRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub hash: String,
    #[serde(default)]
    pub layer_hash: Option<String>,
    pub locator: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactAttachOutcome {
    pub library: String,
    pub kb: String,
    pub source_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_hash: Option<String>,
    pub zero_copy: bool,
    pub created_blobs: usize,
    pub records: Vec<ArtifactLayerRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub superseded_layers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_entries: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactVerifyIssueKind {
    MissingFile,
    NotInManifest,
    HashMismatch,
    UnsafePath,
    MissingArchiveRoot,
    CorruptManifest,
    ArchiveError,
}

impl ArtifactVerifyIssueKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MissingFile => "missing_file",
            Self::NotInManifest => "not_in_manifest",
            Self::HashMismatch => "hash_mismatch",
            Self::UnsafePath => "unsafe_path",
            Self::MissingArchiveRoot => "missing_archive_root",
            Self::CorruptManifest => "corrupt_manifest",
            Self::ArchiveError => "archive_error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactVerifyIssue {
    pub kb: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_id: Option<String>,
    pub expected_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_hash: Option<String>,
    pub kind: ArtifactVerifyIssueKind,
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactVerifyOutcome {
    pub library: String,
    pub checked_kbs: Vec<String>,
    pub checked_artifacts: usize,
    pub verified_count: usize,
    pub error_count: usize,
    pub issues: Vec<ArtifactVerifyIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactSliceOutcome {
    pub library: String,
    pub kb: String,
    pub source_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_hash: Option<String>,
    pub locator: String,
    pub start_line: usize,
    pub end_line: usize,
    pub total_lines: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verbatim_text_layer: Option<bool>,
    pub slice_sha256: String,
    pub content: String,
}

#[cfg(test)]
mod tests {
    use super::{
        compute_superseded_layers, normalize_sha256_ref, ArtifactLayerKind, ArtifactLayerRecord,
        ArtifactRecordKind, ArtifactSliceLocator, ArtifactStorageLocation,
    };
    use chrono::Utc;
    use std::collections::BTreeMap;

    fn hex(ch: char) -> String {
        format!("sha256:{}", ch.to_string().repeat(64))
    }

    #[test]
    fn parses_line_and_range_locators_and_rejects_invalid() {
        let single = ArtifactSliceLocator::parse("line:1420").unwrap();
        assert_eq!(single.bounds(), (1420, 1420));
        assert_eq!(single.to_canonical_string(), "line:1420");

        let range = ArtifactSliceLocator::parse("lines:1420-1435").unwrap();
        assert_eq!(range.bounds(), (1420, 1435));
        assert_eq!(range.to_canonical_string(), "lines:1420-1435");

        let row = ArtifactSliceLocator::parse("rows:2-5").unwrap();
        assert_eq!(row.bounds(), (2, 5));

        assert!(ArtifactSliceLocator::parse("line:0").is_err());
        assert!(ArtifactSliceLocator::parse("lines:10-5").is_err());
        assert!(ArtifactSliceLocator::parse("page:3").is_err());
    }

    #[test]
    fn computes_superseded_layer_chains_explicit_and_implicit() {
        let src = hex('a');
        let l1 = hex('1');
        let l2 = hex('2');
        let l3 = hex('3');
        let mk = |layer: &str, kind: ArtifactLayerKind, sup: Option<&str>| ArtifactLayerRecord {
            record_kind: ArtifactRecordKind::Layer,
            source_hash: src.clone(),
            layer_hash: Some(layer.to_owned()),
            layer_kind: Some(kind),
            processor: Some("tesseract".to_owned()),
            verbatim_text_layer: Some(false),
            source_ref: None,
            capture_id: None,
            supersedes_layer_hash: sup.map(str::to_owned),
            size_bytes: 10,
            location: ArtifactStorageLocation::LocalBlob {
                rel_path: ".kb/artifacts/blobs/11/x".to_owned(),
            },
            attached_at: Utc::now(),
            actor: "agent".to_owned(),
            data: BTreeMap::new(),
        };
        let idx = compute_superseded_layers(&[
            mk(&l1, ArtifactLayerKind::OcrText, None),
            mk(&l2, ArtifactLayerKind::OcrText, None),
            mk(&l3, ArtifactLayerKind::ExtractedText, Some(&l2)),
        ]);
        assert_eq!(idx.replacement_for(Some(&src), &l1), Some(l3.as_str()));
        assert_eq!(idx.replacement_for(Some(&src), &l2), Some(l3.as_str()));
        assert_eq!(idx.replacement_for(Some(&src), &l3), None);
        assert_eq!(normalize_sha256_ref(&"A".repeat(64)).unwrap(), src);
    }
}
