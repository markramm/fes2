//! `fes artifact ingest --from-proviso <PATH|->`: records the files of a Proviso capture in the
//! KB's artifact manifest.
//!
//! Files found in a configured Proviso archive (`$PROVISO_ARCHIVE`) are referenced where they are,
//! not copied into the KB.

use crate::artifact::proviso_parse::{parse_proviso_ingest_payload, ParsedProvisoIngest};
use crate::artifact::store::{
    append_artifact_manifest_records, read_artifact_manifest_records, store_local_blob_from_bytes,
};
use crate::artifact::{
    clean_opt, compute_staleness_delta, resolve_archive_root_by_name, same_opt_sha256_ref,
    same_sha256_ref, verify_archive_blob_must_pass,
};
use crate::authz::ScopedLibrary;
use crate::files::lock::KbWriteLock;
use crate::library::archives::{
    resolve_configured_archive_hash, ConfiguredArchiveRoot, ProvisoManifestArchive,
};
use crate::library::KbHandle;
use crate::sha256::sha256_bytes_hex;
use chrono::{DateTime, Utc};
use fes2_index::SqliteIndex;
use fes2_model::{
    compute_superseded_layers, normalize_sha256_ref, ArchiveRootKind, ArtifactAttachOutcome,
    ArtifactIngestProvisoRequest, ArtifactLayerKind, ArtifactLayerRecord, ArtifactRecordKind,
    ArtifactStorageLocation, Capability, ErrorCode, FesError,
};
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
    let (new_records, created_blobs) = build_proviso_records(
        handle,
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

    let zero_copy = new_records
        .iter()
        .all(|r| matches!(r.location, ArtifactStorageLocation::ArchiveRef { .. }));

    Ok(ArtifactAttachOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        source_hash,
        layer_hash: primary_layer_hash,
        zero_copy,
        created_blobs,
        records: new_records,
        superseded_layers,
        stale_entries,
    })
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
            "Declare an archive root in `.fes2-library.toml` using TOML (`[archives.proviso]\\npath = \"$PROVISO_ARCHIVE\"\\nkind = \"proviso_manifest\"`) and trust it with `fes library trust`. Note: `kb.yaml` `archives:` paths must stay inside the KB root.",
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
    if let Some(first) = ordered.into_iter().next() {
        return Ok(first);
    }
    if let Some((root_name, var)) = archives
        .values()
        .find_map(|r| r.unset_env_var.as_deref().map(|v| (r.name.as_str(), v)))
    {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!(
                "configured archive root '{root_name}' requires environment variable '{var}' which is not set"
            ),
        )
        .with_suggestion(format!(
            "Export `{var}=/path/to/archive` in your environment before running `fes artifact ingest`."
        )));
    }
    Err(FesError::new(
        ErrorCode::NotFound,
        "no configured accessible external archive root available",
    ))
}

struct ProvisoLayerCtx<'a> {
    handle: &'a KbHandle,
    root: &'a ConfiguredArchiveRoot,
    source_hash: &'a str,
    source_ref: Option<&'a str>,
    capture_id: Option<&'a str>,
    processor: Option<&'a str>,
    now: DateTime<Utc>,
    actor: &'a str,
}

fn build_proviso_records(
    handle: &KbHandle,
    root: &ConfiguredArchiveRoot,
    parsed: &ParsedProvisoIngest,
    processor_override: Option<&str>,
    supersedes_override: Option<&str>,
    actor: &str,
) -> Result<(Vec<ArtifactLayerRecord>, usize), FesError> {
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
        handle,
        root,
        source_hash: &source_hash,
        source_ref: source_ref.as_deref(),
        capture_id: cap_id.as_deref(),
        processor: effective_processor.as_deref(),
        now,
        actor,
    };
    let created_blobs = append_proviso_derived_layers(
        &lctx,
        archive_opt.as_ref(),
        parsed,
        supersedes_override,
        &mut out,
    )?;
    Ok((out, created_blobs))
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
) -> Result<usize, FesError> {
    let triple = lctx
        .capture_id
        .and_then(|cid| archive_opt.and_then(|a| a.capture_triple(cid)));
    let mut extracted_hex = parsed.extracted_sha256.clone();
    let screenshot_hex = parsed
        .screenshot_sha256
        .clone()
        .or_else(|| triple.and_then(|t| t.screenshot.as_ref().map(|e| e.sha256.clone())));

    let mut created_blobs = 0usize;
    let mut seen: BTreeSet<(String, ArtifactLayerKind)> = BTreeSet::new();
    let mut attached_inline = false;

    if extracted_hex.is_none() {
        if let Some(inline_text) = parsed.inline_text.as_deref() {
            let inline_hex = sha256_bytes_hex(inline_text.as_bytes());
            if resolve_configured_archive_hash(lctx.root, &inline_hex)
                .ok()
                .flatten()
                .is_some()
            {
                extracted_hex = Some(inline_hex);
            } else {
                let kind = text_layer_kind(parsed.extracted_verbatim_text_layer);
                let (rec, created) = build_inline_text_layer_record(
                    lctx,
                    inline_text,
                    kind,
                    parsed.extracted_verbatim_text_layer,
                    supersedes_override,
                )?;
                if created {
                    created_blobs += 1;
                }
                seen.insert((inline_hex, kind));
                out.push(rec);
                attached_inline = true;
            }
        }
    }
    if extracted_hex.is_none() && !attached_inline {
        extracted_hex = triple.and_then(|t| t.extracted.as_ref().map(|e| e.sha256.clone()));
    }

    if let Some(ext_hex) = extracted_hex {
        let kind = text_layer_kind(parsed.extracted_verbatim_text_layer);
        let rec = build_archive_layer_record(
            lctx,
            &ext_hex,
            kind,
            lctx.processor,
            parsed.extracted_verbatim_text_layer,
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
        let (effective_kind, effective_vtl) =
            resolve_extra_layer_kind_and_vtl(extra, parsed.payload_verbatim_text_layer);
        if !seen.insert((extra.sha256.clone(), effective_kind)) {
            continue;
        }
        let rec = build_archive_layer_record(
            lctx,
            &extra.sha256,
            effective_kind,
            extra.processor.as_deref().or(lctx.processor),
            effective_vtl,
            extra.supersedes_layer_hash.as_deref(),
        )?;
        out.push(rec);
    }
    Ok(created_blobs)
}

fn resolve_extra_layer_kind_and_vtl(
    extra: &crate::artifact::proviso_parse::ProvisoExtraLayer,
    payload_vtl: Option<bool>,
) -> (ArtifactLayerKind, Option<bool>) {
    let effective_vtl = match (extra.verbatim_text_layer, extra.kind) {
        (Some(v), _) => Some(v),
        (None, ArtifactLayerKind::OcrText) => payload_vtl.filter(|v| !*v),
        (None, ArtifactLayerKind::ExtractedText) if extra.explicit_extracted_text => {
            payload_vtl.filter(|v| *v)
        }
        (None, ArtifactLayerKind::ExtractedText | ArtifactLayerKind::Transcript) => payload_vtl,
        (
            None,
            ArtifactLayerKind::TableCsv
            | ArtifactLayerKind::StructuredJson
            | ArtifactLayerKind::Screenshot,
        ) => None,
    };
    let effective_kind = if extra.kind == ArtifactLayerKind::ExtractedText
        && !extra.explicit_extracted_text
        && effective_vtl == Some(false)
    {
        ArtifactLayerKind::OcrText
    } else {
        extra.kind
    };
    (effective_kind, effective_vtl)
}

const fn text_layer_kind(verbatim_text_layer: Option<bool>) -> ArtifactLayerKind {
    if matches!(verbatim_text_layer, Some(false)) {
        ArtifactLayerKind::OcrText
    } else {
        ArtifactLayerKind::ExtractedText
    }
}

fn build_inline_text_layer_record(
    lctx: &ProvisoLayerCtx<'_>,
    inline_text: &str,
    kind: ArtifactLayerKind,
    verbatim_text_layer: Option<bool>,
    supersedes_layer_hash: Option<&str>,
) -> Result<(ArtifactLayerRecord, bool), FesError> {
    let inline_ref = format!("sha256:{}", sha256_bytes_hex(inline_text.as_bytes()));
    if supersedes_layer_hash.is_some_and(|sup| same_sha256_ref(sup, &inline_ref)) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("layer '{inline_ref}' cannot supersede itself"),
        ));
    }
    let stored = store_local_blob_from_bytes(lctx.handle, inline_text.as_bytes())?;
    let rec = ArtifactLayerRecord {
        record_kind: ArtifactRecordKind::Layer,
        source_hash: lctx.source_hash.to_owned(),
        layer_hash: Some(stored.sha256_ref),
        layer_kind: Some(kind),
        processor: lctx.processor.map(str::to_owned),
        verbatim_text_layer,
        source_ref: lctx.source_ref.map(str::to_owned),
        capture_id: lctx.capture_id.map(str::to_owned),
        supersedes_layer_hash: supersedes_layer_hash.map(str::to_owned),
        size_bytes: stored.size_bytes,
        location: ArtifactStorageLocation::LocalBlob {
            rel_path: stored.rel_path,
        },
        attached_at: lctx.now,
        actor: lctx.actor.to_owned(),
        data: BTreeMap::new(),
    };
    Ok((rec, stored.created))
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
