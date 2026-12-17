//! Zero-copy `$PROVISO_ARCHIVE` ingest (`fes artifact ingest --from-proviso <PATH|->`).

use crate::authz::ScopedLibrary;
use crate::fs_lock::KbWriteLock;
use crate::library_archives::{
    normalize_sha256_hex, resolve_configured_archive_hash, ConfiguredArchiveRoot,
    ProvisoManifestArchive,
};
use crate::ops_artifact::{
    clean_opt, compute_staleness_delta, resolve_archive_root_by_name, same_opt_sha256_ref,
    same_sha256_ref, verify_archive_blob_must_pass,
};
use crate::ops_artifact_store::{append_artifact_manifest_records, read_artifact_manifest_records};
use chrono::{DateTime, Utc};
use fes2_index::SqliteIndex;
use fes2_model::{
    compute_superseded_layers, normalize_sha256_ref, ArchiveRootKind, ArtifactAttachOutcome,
    ArtifactIngestProvisoRequest, ArtifactLayerKind, ArtifactLayerRecord, ArtifactRecordKind,
    ArtifactStorageLocation, Capability, ErrorCode, FesError,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub fn exec_artifact_ingest_proviso(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &ArtifactIngestProvisoRequest,
) -> Result<ArtifactAttachOutcome, FesError> {
    let handle = scoped.resolve_kb_for(req.kb.as_deref(), Capability::Write)?;
    let _guard = KbWriteLock::acquire(handle)?;

    let parsed = parse_proviso_ingest_payload(&req.payload)?;
    let supersedes_override = req
        .supersedes_layer_hash
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_sha256_ref)
        .transpose()?;

    let root = select_proviso_archive_root(
        scoped,
        handle.name(),
        req.archive_root.as_deref(),
        parsed.raw_sha256.as_deref(),
        parsed.capture_id.as_deref(),
    )?;

    let existing = read_artifact_manifest_records(handle)?;
    let prev_sup = compute_superseded_layers(&existing);
    let actor = scoped.principal().actor.clone();
    let new_records = build_zero_copy_proviso_records(
        root,
        &parsed,
        req.processor.as_deref(),
        supersedes_override.as_deref(),
        &actor,
    )?;

    let source_hash = new_records
        .first()
        .map(|r| r.source_hash.clone())
        .ok_or_else(|| {
            FesError::new(
                ErrorCode::ValidationFailed,
                "Proviso payload yielded no artifact records to ingest",
            )
        })?;
    let primary_layer_hash = new_records
        .iter()
        .find(|r| {
            r.record_kind == ArtifactRecordKind::Layer
                && !matches!(r.layer_kind, Some(ArtifactLayerKind::Screenshot))
        })
        .and_then(|r| r.layer_hash.clone());

    let mut to_append = Vec::new();
    for rec in &new_records {
        let already = existing.iter().any(|e| {
            e.record_kind == rec.record_kind
                && same_sha256_ref(&e.source_hash, &rec.source_hash)
                && same_opt_sha256_ref(e.layer_hash.as_deref(), rec.layer_hash.as_deref())
                && e.layer_kind == rec.layer_kind
                && e.location == rec.location
        });
        if !already {
            to_append.push(rec.clone());
        }
    }

    let mut combined = existing;
    if !to_append.is_empty() {
        append_artifact_manifest_records(handle, &to_append)?;
        combined.extend(to_append);
        index.sync_kb(&handle.as_disk_source())?;
    }
    let (superseded_layers, stale_entries) =
        compute_staleness_delta(scoped, handle, index, &prev_sup, &combined)?;

    Ok(ArtifactAttachOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        source_hash,
        layer_hash: primary_layer_hash,
        zero_copy: true,
        created_blobs: 0,
        records: new_records,
        superseded_layers,
        stale_entries,
    })
}

struct ParsedProvisoIngest {
    raw_sha256: Option<String>,
    extracted_sha256: Option<String>,
    screenshot_sha256: Option<String>,
    capture_id: Option<String>,
    source_ref: Option<String>,
    processor: Option<String>,
    verbatim_text_layer: Option<bool>,
    extra_layers: Vec<ProvisoExtraLayer>,
}

struct ProvisoExtraLayer {
    sha256: String,
    kind: ArtifactLayerKind,
    processor: Option<String>,
    verbatim_text_layer: Option<bool>,
    supersedes_layer_hash: Option<String>,
}

fn parse_proviso_ingest_payload(root: &Value) -> Result<ParsedProvisoIngest, FesError> {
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
                .and_then(|r| pick_str(r, &["sha256"]))
        })
        .or_else(|| {
            root.get("results")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|r| pick_str(r, &["raw_sha256"]))
        })
        .map(|s| normalize_sha256_hex(&s))
        .transpose()?;

    let extracted_sha256 = root
        .get("archived")
        .and_then(|a| a.get("extracted"))
        .and_then(|e| pick_str(e, &["sha256"]))
        .or_else(|| pick_str(root, &["extracted_sha256", "layer_hash"]))
        .map(|s| normalize_sha256_hex(&s))
        .transpose()?;

    let screenshot_sha256 = root
        .get("archived")
        .and_then(|a| a.get("screenshot"))
        .and_then(|s| pick_str(s, &["sha256"]))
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
    let verbatim_text_layer = prov
        .and_then(|p| p.get("verbatim_text_layer"))
        .or_else(|| root.get("verbatim_text_layer"))
        .and_then(Value::as_bool);
    let processor = prov
        .and_then(|p| pick_str(p, &["extractor", "processor"]))
        .or_else(|| pick_str(root, &["extractor", "processor"]));
    let extra_layers = parse_extra_layers(root)?;

    Ok(ParsedProvisoIngest {
        raw_sha256,
        extracted_sha256,
        screenshot_sha256,
        capture_id,
        source_ref,
        processor,
        verbatim_text_layer,
        extra_layers,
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
        let kind_raw =
            pick_str(item, &["kind", "layer_kind"]).unwrap_or_else(|| "extracted_text".to_owned());
        let kind = ArtifactLayerKind::parse(&kind_raw)?;
        let sup = pick_str(item, &["supersedes_layer_hash", "supersedes"])
            .map(|s| normalize_sha256_ref(&s))
            .transpose()?;
        extra_layers.push(ProvisoExtraLayer {
            sha256,
            kind,
            processor: pick_str(item, &["processor", "extractor"]),
            verbatim_text_layer: item.get("verbatim_text_layer").and_then(Value::as_bool),
            supersedes_layer_hash: sup,
        });
    }
    Ok(extra_layers)
}

fn select_proviso_archive_root<'a>(
    scoped: &'a ScopedLibrary<'_>,
    kb_name: &str,
    explicit_name: Option<&str>,
    raw_sha256: Option<&str>,
    capture_id: Option<&str>,
) -> Result<&'a ConfiguredArchiveRoot, FesError> {
    if let Some(name) = clean_opt(explicit_name) {
        return resolve_archive_root_by_name(scoped, kb_name, &name);
    }
    let archives = scoped.archives_for_kb(kb_name);
    if archives.is_empty() {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "no external archive roots configured for zero-copy Proviso ingest",
        )
        .with_suggestion(
            "Declare an archive root (e.g. `archives: { proviso: { path: \"$PROVISO_ARCHIVE\", kind: proviso_manifest } }`) in a trusted `.fes2-library.toml` or `kb.yaml`.",
        ));
    }
    let mut ordered: Vec<&ConfiguredArchiveRoot> = archives
        .values()
        .copied()
        .filter(|r| r.kind == ArchiveRootKind::ProvisoManifest && r.unset_env_var.is_none())
        .collect();
    ordered.extend(
        archives
            .values()
            .copied()
            .filter(|r| r.kind != ArchiveRootKind::ProvisoManifest && r.unset_env_var.is_none()),
    );

    for root in &ordered {
        if root.kind == ArchiveRootKind::ProvisoManifest {
            if let Ok(arch) = ProvisoManifestArchive::open(&root.root_dir) {
                let has_raw =
                    raw_sha256.is_some_and(|h| arch.resolve_hash(h).ok().flatten().is_some());
                let has_cap = capture_id.is_some_and(|c| arch.capture_triple(c).is_some());
                if has_raw || has_cap {
                    return Ok(root);
                }
            }
        } else if let Some(h) = raw_sha256 {
            if resolve_configured_archive_hash(root, h)
                .ok()
                .flatten()
                .is_some()
            {
                return Ok(root);
            }
        }
    }
    ordered.into_iter().next().ok_or_else(|| {
        FesError::new(
            ErrorCode::NotFound,
            "no configured accessible external archive root available",
        )
    })
}

struct ProvisoLayerCtx<'a> {
    root: &'a ConfiguredArchiveRoot,
    source_hash: &'a str,
    source_ref: Option<&'a str>,
    capture_id: Option<&'a str>,
    processor: Option<&'a str>,
    now: DateTime<Utc>,
    actor: &'a str,
}

fn build_zero_copy_proviso_records(
    root: &ConfiguredArchiveRoot,
    parsed: &ParsedProvisoIngest,
    processor_override: Option<&str>,
    supersedes_override: Option<&str>,
    actor: &str,
) -> Result<Vec<ArtifactLayerRecord>, FesError> {
    let now = Utc::now();
    let archive_opt = open_proviso_archive_if_applicable(root)?;
    let (raw_record, cap_id, source_ref) =
        build_raw_proviso_record(root, archive_opt.as_ref(), parsed, now, actor)?;
    let source_hash = raw_record.source_hash.clone();
    let mut out = vec![raw_record];

    let effective_processor = clean_opt(processor_override)
        .or_else(|| parsed.processor.clone())
        .or_else(|| Some("proviso".to_owned()));
    let lctx = ProvisoLayerCtx {
        root,
        source_hash: &source_hash,
        source_ref: source_ref.as_deref(),
        capture_id: cap_id.as_deref(),
        processor: effective_processor.as_deref(),
        now,
        actor,
    };
    append_proviso_derived_layers(
        &lctx,
        archive_opt.as_ref(),
        parsed,
        supersedes_override,
        &mut out,
    )?;
    Ok(out)
}

fn open_proviso_archive_if_applicable(
    root: &ConfiguredArchiveRoot,
) -> Result<Option<ProvisoManifestArchive>, FesError> {
    if root.kind != ArchiveRootKind::ProvisoManifest {
        return Ok(None);
    }
    if let Some(var) = &root.unset_env_var {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!(
                "archive root '{}' requires environment variable '{var}' which is not set",
                root.name
            ),
        ));
    }
    ProvisoManifestArchive::open(&root.root_dir).map(Some)
}

fn build_raw_proviso_record(
    root: &ConfiguredArchiveRoot,
    archive_opt: Option<&ProvisoManifestArchive>,
    parsed: &ParsedProvisoIngest,
    now: DateTime<Utc>,
    actor: &str,
) -> Result<(ArtifactLayerRecord, Option<String>, Option<String>), FesError> {
    let mut cap_id = parsed.capture_id.clone();
    let raw_hex = match &parsed.raw_sha256 {
        Some(h) => h.clone(),
        None => {
            let cid = cap_id.as_deref().ok_or_else(|| {
                FesError::new(
                    ErrorCode::ValidationFailed,
                    "Proviso payload missing raw_sha256 and capture_id",
                )
            })?;
            archive_opt
                .and_then(|a| a.capture_triple(cid))
                .and_then(|t| t.raw.as_ref())
                .map(|e| e.sha256.clone())
                .ok_or_else(|| {
                    FesError::new(
                        ErrorCode::NotFound,
                        format!(
                            "capture_id '{cid}' raw blob not found in archive '{}'",
                            root.name
                        ),
                    )
                })?
        }
    };
    let raw_verified = verify_archive_blob_must_pass(root, &raw_hex)?;
    let raw_manifest_entry = archive_opt
        .and_then(|a| a.resolve_hash(&raw_hex).ok().flatten())
        .map(|b| b.entry);
    if cap_id.is_none() {
        cap_id = raw_manifest_entry
            .as_ref()
            .and_then(|e| e.capture_id.clone());
    }
    let source_ref = parsed.source_ref.clone().or_else(|| {
        raw_manifest_entry
            .as_ref()
            .map(|e| e.url.trim().to_owned())
            .filter(|s| !s.is_empty())
    });
    let record = ArtifactLayerRecord {
        record_kind: ArtifactRecordKind::Raw,
        source_hash: format!("sha256:{}", raw_verified.sha256),
        layer_hash: None,
        layer_kind: None,
        processor: None,
        verbatim_text_layer: None,
        source_ref: source_ref.clone(),
        capture_id: cap_id.clone(),
        supersedes_layer_hash: None,
        size_bytes: raw_verified
            .actual_size
            .or(raw_verified.expected_size)
            .unwrap_or(0),
        location: ArtifactStorageLocation::ArchiveRef {
            archive_root: root.name.clone(),
            stored_name: raw_verified.stored_name,
            capture_id: cap_id.clone(),
        },
        attached_at: now,
        actor: actor.to_owned(),
        data: BTreeMap::new(),
    };
    Ok((record, cap_id, source_ref))
}

fn append_proviso_derived_layers(
    lctx: &ProvisoLayerCtx<'_>,
    archive_opt: Option<&ProvisoManifestArchive>,
    parsed: &ParsedProvisoIngest,
    supersedes_override: Option<&str>,
    out: &mut Vec<ArtifactLayerRecord>,
) -> Result<(), FesError> {
    let triple = lctx
        .capture_id
        .and_then(|cid| archive_opt.and_then(|a| a.capture_triple(cid)));
    let extracted_hex = parsed
        .extracted_sha256
        .clone()
        .or_else(|| triple.and_then(|t| t.extracted.as_ref().map(|e| e.sha256.clone())));
    let screenshot_hex = parsed
        .screenshot_sha256
        .clone()
        .or_else(|| triple.and_then(|t| t.screenshot.as_ref().map(|e| e.sha256.clone())));

    let mut seen: BTreeSet<(String, ArtifactLayerKind)> = BTreeSet::new();
    if let Some(ext_hex) = extracted_hex {
        let kind = if parsed.verbatim_text_layer == Some(false) {
            ArtifactLayerKind::OcrText
        } else {
            ArtifactLayerKind::ExtractedText
        };
        let rec = build_archive_layer_record(
            lctx,
            &ext_hex,
            kind,
            lctx.processor,
            parsed.verbatim_text_layer,
            supersedes_override,
        )?;
        seen.insert((ext_hex, kind));
        out.push(rec);
    }
    if let Some(shot_hex) = screenshot_hex {
        let kind = ArtifactLayerKind::Screenshot;
        let rec = build_archive_layer_record(lctx, &shot_hex, kind, lctx.processor, None, None)?;
        seen.insert((shot_hex, kind));
        out.push(rec);
    }
    for extra in &parsed.extra_layers {
        if !seen.insert((extra.sha256.clone(), extra.kind)) {
            continue;
        }
        let rec = build_archive_layer_record(
            lctx,
            &extra.sha256,
            extra.kind,
            extra.processor.as_deref().or(lctx.processor),
            extra.verbatim_text_layer.or(parsed.verbatim_text_layer),
            extra.supersedes_layer_hash.as_deref(),
        )?;
        out.push(rec);
    }
    Ok(())
}

fn build_archive_layer_record(
    lctx: &ProvisoLayerCtx<'_>,
    hex: &str,
    kind: ArtifactLayerKind,
    processor: Option<&str>,
    verbatim_text_layer: Option<bool>,
    supersedes_layer_hash: Option<&str>,
) -> Result<ArtifactLayerRecord, FesError> {
    if supersedes_layer_hash.is_some_and(|sup| same_sha256_ref(sup, hex)) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("layer 'sha256:{hex}' cannot supersede itself"),
        ));
    }
    let v = verify_archive_blob_must_pass(lctx.root, hex)?;
    let layer_hash = format!("sha256:{}", v.sha256);
    if supersedes_layer_hash.is_some_and(|sup| same_sha256_ref(sup, &layer_hash)) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("layer '{layer_hash}' cannot supersede itself"),
        ));
    }
    Ok(ArtifactLayerRecord {
        record_kind: ArtifactRecordKind::Layer,
        source_hash: lctx.source_hash.to_owned(),
        layer_hash: Some(layer_hash),
        layer_kind: Some(kind),
        processor: processor.map(str::to_owned),
        verbatim_text_layer,
        source_ref: lctx.source_ref.map(str::to_owned),
        capture_id: lctx.capture_id.map(str::to_owned),
        supersedes_layer_hash: supersedes_layer_hash.map(str::to_owned),
        size_bytes: v.actual_size.or(v.expected_size).unwrap_or(0),
        location: ArtifactStorageLocation::ArchiveRef {
            archive_root: lctx.root.name.clone(),
            stored_name: v.stored_name,
            capture_id: lctx.capture_id.map(str::to_owned),
        },
        attached_at: lctx.now,
        actor: lctx.actor.to_owned(),
        data: BTreeMap::new(),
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
