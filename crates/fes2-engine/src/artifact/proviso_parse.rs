//! Reads the JSON payload given to `fes artifact ingest --from-proviso <PATH|->`: the source
//! hash, the capture id, the text layer and any extra layers.

use crate::library::archives::normalize_sha256_hex;
use fes2_model::{normalize_sha256_ref, ArtifactLayerKind, ErrorCode, FesError};
use serde_json::Value;

pub(crate) struct ParsedProvisoIngest {
    pub(crate) raw_sha256: Option<String>,
    pub(crate) extracted_sha256: Option<String>,
    pub(crate) inline_text: Option<String>,
    pub(crate) screenshot_sha256: Option<String>,
    pub(crate) capture_id: Option<String>,
    pub(crate) source_ref: Option<String>,
    pub(crate) processor: Option<String>,
    /// `verbatim_text_layer` for the primary extracted text layer (layer-level or payload-level).
    pub(crate) extracted_verbatim_text_layer: Option<bool>,
    /// Payload-level `provenance.verbatim_text_layer` / top-level `verbatim_text_layer` only
    /// (never populated from `archived.text`/`archived.extracted` so it cannot bleed onto `layers[]`).
    pub(crate) payload_verbatim_text_layer: Option<bool>,
    pub(crate) extra_layers: Vec<ProvisoExtraLayer>,
}

pub(crate) struct ProvisoExtraLayer {
    pub(crate) sha256: String,
    pub(crate) kind: ArtifactLayerKind,
    /// `true` when the layer explicitly declared `extracted_text` (not generic `"text"` or omitted).
    pub(crate) explicit_extracted_text: bool,
    pub(crate) processor: Option<String>,
    pub(crate) verbatim_text_layer: Option<bool>,
    pub(crate) supersedes_layer_hash: Option<String>,
}

struct ExtractedTextHint {
    sha256: Option<String>,
    inline_text: Option<String>,
    verbatim_text_layer: Option<bool>,
    processor: Option<String>,
}

pub(crate) fn parse_proviso_ingest_payload(root: &Value) -> Result<ParsedProvisoIngest, FesError> {
    if !root.is_object() {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "Proviso ingest payload must be a JSON object",
        ));
    }
    let raw_sha256 = pick_str(root, &["raw_sha256", "source_hash"])
        .or_else(|| {
            root.get("archived")
                .and_then(|a| a.get("raw"))
                .and_then(pick_sha_from_value)
        })
        .or_else(|| {
            root.get("results")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|r| pick_str(r, &["raw_sha256"]))
        })
        .map(|s| normalize_sha256_hex(&s))
        .transpose()?;

    let text_hint = extract_text_layer_hint(root)?;
    let screenshot_sha256 = root
        .get("archived")
        .and_then(|a| a.get("screenshot"))
        .and_then(pick_sha_from_value)
        .or_else(|| pick_str(root, &["screenshot_sha256"]))
        .map(|s| normalize_sha256_hex(&s))
        .transpose()?;

    let capture_id = pick_str(root, &["capture_id"]).or_else(|| {
        root.get("archived")
            .and_then(|a| pick_str(a, &["capture_id"]))
    });

    if raw_sha256.is_none() && capture_id.is_none() {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "Proviso ingest payload requires 'raw_sha256', 'archived.raw.sha256', or 'capture_id'",
        ));
    }

    let source_ref = pick_str(root, &["target", "url"]).or_else(|| {
        root.get("results")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|r| pick_str(r, &["url"]))
    });
    let prov = root.get("provenance");
    let payload_verbatim_text_layer = prov
        .and_then(|p| p.get("verbatim_text_layer"))
        .and_then(Value::as_bool)
        .or_else(|| root.get("verbatim_text_layer").and_then(Value::as_bool));
    let extracted_verbatim_text_layer = text_hint
        .verbatim_text_layer
        .or(payload_verbatim_text_layer);
    let processor = text_hint
        .processor
        .or_else(|| prov.and_then(|p| pick_str(p, &["extractor", "processor"])))
        .or_else(|| pick_str(root, &["extractor", "processor"]));
    let extra_layers = parse_extra_layers(root)?;

    Ok(ParsedProvisoIngest {
        raw_sha256,
        extracted_sha256: text_hint.sha256,
        inline_text: text_hint.inline_text,
        screenshot_sha256,
        capture_id,
        source_ref,
        processor,
        extracted_verbatim_text_layer,
        payload_verbatim_text_layer,
        extra_layers,
    })
}

fn extract_text_layer_hint(root: &Value) -> Result<ExtractedTextHint, FesError> {
    let mut sha_raw: Option<String> = None;
    let mut inline_text: Option<String> = None;
    let mut verbatim_text_layer: Option<bool> = None;
    let mut processor: Option<String> = None;

    let candidates = [
        root.get("archived").and_then(|a| a.get("extracted")),
        root.get("archived").and_then(|a| a.get("text")),
        root.get("archived").and_then(|a| a.get("extracted_text")),
        root.get("text").filter(|v| v.is_object()),
    ];
    for val in candidates.into_iter().flatten() {
        if sha_raw.is_none() {
            sha_raw = pick_sha_from_value(val);
        }
        if verbatim_text_layer.is_none() {
            verbatim_text_layer = pick_vtl_from_obj(val);
        }
        if processor.is_none() {
            processor = pick_processor_from_obj(val);
        }
    }

    if sha_raw.is_none() {
        sha_raw = pick_str(
            root,
            &[
                "extracted_sha256",
                "text_sha256",
                "extracted_text_sha256",
                "layer_hash",
            ],
        );
    }

    if let Some(raw_text) = root.get("text").and_then(Value::as_str) {
        if !raw_text.trim().is_empty() {
            if sha_raw.is_none() && normalize_sha256_hex(raw_text).is_ok() {
                sha_raw = Some(raw_text.trim().to_owned());
            } else {
                inline_text = Some(raw_text.to_owned());
            }
        }
    }

    let sha256 = sha_raw.map(|s| normalize_sha256_hex(&s)).transpose()?;
    Ok(ExtractedTextHint {
        sha256,
        inline_text,
        verbatim_text_layer,
        processor,
    })
}

fn parse_extra_layers(root: &Value) -> Result<Vec<ProvisoExtraLayer>, FesError> {
    let mut extra_layers = Vec::new();
    let Some(arr) = root.get("layers").and_then(Value::as_array) else {
        return Ok(extra_layers);
    };
    for item in arr {
        let Some(sha_raw) = pick_str(item, &["sha256", "layer_hash"]) else {
            continue;
        };
        let sha256 = normalize_sha256_hex(&sha_raw)?;
        let kind_opt = pick_str(item, &["kind", "layer_kind", "role"]);
        let explicit_extracted_text = kind_opt.as_deref().is_some_and(|k| {
            matches!(
                k.trim().to_ascii_lowercase().replace('-', "_").as_str(),
                "extracted_text"
            )
        });
        let kind_raw = kind_opt.unwrap_or_else(|| "extracted_text".to_owned());
        let vtl = pick_vtl_from_obj(item);
        let mut kind = ArtifactLayerKind::parse(&kind_raw)?;
        if kind == ArtifactLayerKind::ExtractedText
            && !explicit_extracted_text
            && vtl == Some(false)
        {
            kind = ArtifactLayerKind::OcrText;
        }
        let sup = pick_str(item, &["supersedes_layer_hash", "supersedes"])
            .map(|s| normalize_sha256_ref(&s))
            .transpose()?;
        extra_layers.push(ProvisoExtraLayer {
            sha256,
            kind,
            explicit_extracted_text,
            processor: pick_processor_from_obj(item),
            verbatim_text_layer: vtl,
            supersedes_layer_hash: sup,
        });
    }
    Ok(extra_layers)
}

fn pick_sha_from_value(val: &Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        let t = s.trim();
        return (!t.is_empty()).then(|| t.to_owned());
    }
    pick_str(val, &["sha256", "layer_hash"])
}

fn pick_vtl_from_obj(val: &Value) -> Option<bool> {
    val.get("verbatim_text_layer")
        .and_then(Value::as_bool)
        .or_else(|| {
            val.get("provenance")
                .and_then(|p| p.get("verbatim_text_layer"))
                .and_then(Value::as_bool)
        })
}

fn pick_processor_from_obj(val: &Value) -> Option<String> {
    pick_str(val, &["processor", "extractor"]).or_else(|| {
        val.get("provenance")
            .and_then(|p| pick_str(p, &["extractor", "processor"]))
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
