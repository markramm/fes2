//! Layered source artifacts (`attach`, `attach-layer`, `slice`) and shared artifact helpers
//! (ADR-0008 §4, ADR-0009 §3).

use crate::authz::ScopedLibrary;
use crate::fs_lock::KbWriteLock;
use crate::library::KbHandle;
use crate::library_archives::{
    normalize_sha256_hex, resolve_configured_archive_hash, verify_configured_archive_blob,
    BlobVerification, BlobVerifyStatus, ConfiguredArchiveRoot, ProvisoManifestArchive,
};
use crate::ops_artifact_store::{
    append_artifact_manifest_records, read_artifact_manifest_records,
    read_contained_text_file_nofollow, resolve_contained_local_artifact_path,
    store_local_blob_from_bytes, store_local_blob_from_file,
};
use crate::sha256::sha256_bytes_hex;
use chrono::Utc;
use fes2_index::SqliteIndex;
use fes2_model::{
    compute_superseded_layers, normalize_sha256_ref, ArchiveRootKind, ArtifactAttachLayerRequest,
    ArtifactAttachOutcome, ArtifactAttachRequest, ArtifactLayerRecord, ArtifactRecordKind,
    ArtifactSliceLocator, ArtifactSliceOutcome, ArtifactSliceRequest, ArtifactStorageLocation,
    AuthMode, Capability, EntryId, ErrorCode, FesError, SupersededLayerIndex,
};
use fes2_patch::parse_meta_jsonl;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::PathBuf;

pub use crate::ops_artifact_proviso::exec_artifact_ingest_proviso;
pub use crate::ops_artifact_verify::exec_artifact_verify;

pub fn exec_artifact_attach(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &ArtifactAttachRequest,
) -> Result<ArtifactAttachOutcome, FesError> {
    let handle = scoped.resolve_kb_for(req.kb.as_deref(), Capability::Write)?;
    let _guard = KbWriteLock::acquire(handle)?;
    let existing = read_artifact_manifest_records(handle)?;
    let actor = scoped.principal().actor.clone();

    let (source_hash, size_bytes, location, zero_copy, created_blobs, capture_id, source_ref) =
        if let Some(file_path) = &req.file {
            require_local_host_file_access(scoped, "artifact_attach")?;
            let stored = store_local_blob_from_file(handle, file_path)?;
            let src_ref = clean_opt(req.source_ref.as_deref()).or_else(|| {
                file_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_owned)
            });
            (
                stored.sha256_ref,
                stored.size_bytes,
                ArtifactStorageLocation::LocalBlob {
                    rel_path: stored.rel_path,
                },
                false,
                usize::from(stored.created),
                clean_opt(req.capture_id.as_deref()),
                src_ref,
            )
        } else if let (Some(root_name), Some(raw_hash)) = (
            clean_opt(req.archive_root.as_deref()),
            clean_opt(req.source_hash.as_deref()),
        ) {
            let root = resolve_archive_root_by_name(scoped, &root_name)?;
            let verified = verify_archive_blob_must_pass(root, &raw_hash)?;
            let norm_hash = format!("sha256:{}", verified.sha256);
            let (cap_id, manifest_url) = lookup_proviso_meta(root, &verified.sha256);
            let final_cap = clean_opt(req.capture_id.as_deref()).or(cap_id);
            let final_ref = clean_opt(req.source_ref.as_deref()).or(manifest_url);
            (
                norm_hash,
                verified.actual_size.or(verified.expected_size).unwrap_or(0),
                ArtifactStorageLocation::ArchiveRef {
                    archive_root: root.name.clone(),
                    stored_name: verified.stored_name,
                    capture_id: final_cap.clone(),
                },
                true,
                0,
                final_cap,
                final_ref,
            )
        } else {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "artifact attach requires either a local <file> or --archive-root <name> with --source-hash <sha256>",
            ));
        };

    let record = ArtifactLayerRecord {
        record_kind: ArtifactRecordKind::Raw,
        source_hash: source_hash.clone(),
        layer_hash: None,
        layer_kind: None,
        processor: None,
        verbatim_text_layer: None,
        source_ref,
        capture_id,
        supersedes_layer_hash: None,
        size_bytes,
        location,
        attached_at: Utc::now(),
        actor,
        data: req.data.clone(),
    };
    let already = existing.iter().any(|r| {
        r.record_kind == ArtifactRecordKind::Raw
            && r.source_hash == record.source_hash
            && r.location == record.location
    });
    if !already {
        append_artifact_manifest_records(handle, std::slice::from_ref(&record))?;
        index.sync_kb(&handle.as_disk_source())?;
    }

    Ok(ArtifactAttachOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        source_hash,
        layer_hash: None,
        zero_copy,
        created_blobs,
        records: vec![record],
        superseded_layers: Vec::new(),
        stale_entries: Vec::new(),
    })
}

pub fn exec_artifact_attach_layer(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &ArtifactAttachLayerRequest,
) -> Result<ArtifactAttachOutcome, FesError> {
    let handle = scoped.resolve_kb_for(req.kb.as_deref(), Capability::Write)?;
    let _guard = KbWriteLock::acquire(handle)?;
    let source_hash = normalize_sha256_ref(&req.source_hash)?;
    let supersedes_layer_hash = req
        .supersedes_layer_hash
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_sha256_ref)
        .transpose()?;

    let existing = read_artifact_manifest_records(handle)?;
    let prev_sup = compute_superseded_layers(&existing);
    let payload = resolve_layer_payload(scoped, handle, req)?;

    if supersedes_layer_hash.as_deref() == Some(payload.layer_hash.as_str()) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("layer '{}' cannot supersede itself", payload.layer_hash),
        ));
    }

    let record = ArtifactLayerRecord {
        record_kind: ArtifactRecordKind::Layer,
        source_hash: source_hash.clone(),
        layer_hash: Some(payload.layer_hash.clone()),
        layer_kind: Some(req.layer_kind),
        processor: clean_opt(req.processor.as_deref()),
        verbatim_text_layer: req.verbatim_text_layer,
        source_ref: clean_opt(req.source_ref.as_deref()),
        capture_id: clean_opt(req.capture_id.as_deref()).or(payload.capture_id),
        supersedes_layer_hash,
        size_bytes: payload.size_bytes,
        location: payload.location,
        attached_at: Utc::now(),
        actor: scoped.principal().actor.clone(),
        data: req.data.clone(),
    };

    let mut combined = existing;
    let is_dup_latest = combined.last().is_some_and(|r| {
        r.record_kind == ArtifactRecordKind::Layer
            && r.source_hash == record.source_hash
            && r.layer_hash == record.layer_hash
            && r.layer_kind == record.layer_kind
            && r.location == record.location
    });
    if !is_dup_latest {
        append_artifact_manifest_records(handle, std::slice::from_ref(&record))?;
        combined.push(record.clone());
        index.sync_kb(&handle.as_disk_source())?;
    }

    let (superseded_layers, stale_entries) =
        compute_staleness_delta(handle, index, &prev_sup, &combined)?;

    Ok(ArtifactAttachOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        source_hash,
        layer_hash: Some(payload.layer_hash),
        zero_copy: payload.zero_copy,
        created_blobs: payload.created_blobs,
        records: vec![record],
        superseded_layers,
        stale_entries,
    })
}

pub fn exec_artifact_slice(
    scoped: &ScopedLibrary<'_>,
    req: &ArtifactSliceRequest,
) -> Result<ArtifactSliceOutcome, FesError> {
    let handle = scoped.resolve_kb_for(req.kb.as_deref(), Capability::Read)?;
    let locator = ArtifactSliceLocator::parse(&req.locator)?;
    let target_hash = normalize_sha256_ref(&req.hash)?;
    let explicit_layer = req
        .layer_hash
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_sha256_ref)
        .transpose()?;

    let records = read_artifact_manifest_records(handle)?;
    let matched = find_slice_record(&records, &target_hash, explicit_layer.as_deref());
    let (path, source_hash, layer_hash, verbatim_text_layer) = match matched {
        Some(rec) => {
            let p = resolve_record_file_path(scoped, handle, rec)?;
            (
                p,
                rec.source_hash.clone(),
                rec.layer_hash.clone(),
                rec.verbatim_text_layer,
            )
        }
        None => {
            let lookup_hash = explicit_layer.as_deref().unwrap_or(&target_hash);
            let p = resolve_unregistered_hash_path(scoped, handle, lookup_hash)?;
            (p, target_hash, explicit_layer, None)
        }
    };

    let text = read_contained_text_file_nofollow(&path)?;
    let all_lines: Vec<&str> = text.lines().collect();
    let total_lines = all_lines.len();
    let (start_line, end_line) = locator.bounds();
    if total_lines == 0 || start_line > total_lines || end_line > total_lines {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "slice locator '{}' is out of bounds for artifact with {} line(s)",
                locator.to_canonical_string(),
                total_lines
            ),
        ));
    }
    let slice_content = all_lines[start_line - 1..end_line].join("\n");
    let slice_sha256 = format!("sha256:{}", sha256_bytes_hex(slice_content.as_bytes()));

    Ok(ArtifactSliceOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        source_hash,
        layer_hash,
        locator: locator.to_canonical_string(),
        start_line,
        end_line,
        total_lines,
        verbatim_text_layer,
        slice_sha256,
        content: slice_content,
    })
}

struct ResolvedLayerPayload {
    layer_hash: String,
    size_bytes: u64,
    location: ArtifactStorageLocation,
    zero_copy: bool,
    created_blobs: usize,
    capture_id: Option<String>,
}

fn resolve_layer_payload(
    scoped: &ScopedLibrary<'_>,
    handle: &KbHandle,
    req: &ArtifactAttachLayerRequest,
) -> Result<ResolvedLayerPayload, FesError> {
    if let Some(file_path) = &req.file {
        require_local_host_file_access(scoped, "artifact_attach_layer")?;
        let stored = store_local_blob_from_file(handle, file_path)?;
        return Ok(ResolvedLayerPayload {
            layer_hash: stored.sha256_ref,
            size_bytes: stored.size_bytes,
            location: ArtifactStorageLocation::LocalBlob {
                rel_path: stored.rel_path,
            },
            zero_copy: false,
            created_blobs: usize::from(stored.created),
            capture_id: None,
        });
    }
    if let Some(content) = &req.content {
        let stored = store_local_blob_from_bytes(handle, content.as_bytes())?;
        return Ok(ResolvedLayerPayload {
            layer_hash: stored.sha256_ref,
            size_bytes: stored.size_bytes,
            location: ArtifactStorageLocation::LocalBlob {
                rel_path: stored.rel_path,
            },
            zero_copy: false,
            created_blobs: usize::from(stored.created),
            capture_id: None,
        });
    }
    if let (Some(root_name), Some(raw_layer)) = (
        clean_opt(req.archive_root.as_deref()),
        clean_opt(req.layer_hash.as_deref()),
    ) {
        let root = resolve_archive_root_by_name(scoped, &root_name)?;
        let verified = verify_archive_blob_must_pass(root, &raw_layer)?;
        let (cap_id, _) = lookup_proviso_meta(root, &verified.sha256);
        let loc = ArtifactStorageLocation::ArchiveRef {
            archive_root: root.name.clone(),
            stored_name: verified.stored_name,
            capture_id: clean_opt(req.capture_id.as_deref()).or_else(|| cap_id.clone()),
        };
        return Ok(ResolvedLayerPayload {
            layer_hash: format!("sha256:{}", verified.sha256),
            size_bytes: verified.actual_size.or(verified.expected_size).unwrap_or(0),
            location: loc,
            zero_copy: true,
            created_blobs: 0,
            capture_id: cap_id,
        });
    }
    Err(FesError::new(
        ErrorCode::InvalidArgument,
        "artifact attach-layer requires --file <path>, inline content, or --archive-root <name> with --layer-hash <sha256>",
    ))
}

pub(crate) fn verify_archive_blob_must_pass(
    root: &ConfiguredArchiveRoot,
    raw_hash: &str,
) -> Result<BlobVerification, FesError> {
    let verified = verify_configured_archive_blob(root, raw_hash)?;
    match &verified.status {
        BlobVerifyStatus::Verified => Ok(verified),
        BlobVerifyStatus::NotInManifest => Err(FesError::new(
            ErrorCode::NotFound,
            format!(
                "sha256:{} not found in manifest of archive root '{}'",
                verified.sha256, root.name
            ),
        )),
        BlobVerifyStatus::MissingFile => Err(FesError::new(
            ErrorCode::NotFound,
            format!(
                "blob sha256:{} is missing on disk in archive root '{}'",
                verified.sha256, root.name
            ),
        )),
        BlobVerifyStatus::HashMismatch { expected, actual } => Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!(
                "archive blob in '{}' failed SHA-256 verification (expected sha256:{expected}, got sha256:{actual})",
                root.name
            ),
        )),
        BlobVerifyStatus::UnsafePath { reason } => Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("unsafe path in archive root '{}': {reason}", root.name),
        )),
    }
}

pub(crate) fn compute_staleness_delta(
    handle: &KbHandle,
    index: &SqliteIndex,
    prev_sup: &SupersededLayerIndex,
    all_records: &[ArtifactLayerRecord],
) -> Result<(Vec<String>, Vec<String>), FesError> {
    let next_sup = compute_superseded_layers(all_records);
    let prev_set: BTreeSet<String> = prev_sup.superseded_layer_hashes().into_iter().collect();
    let newly_superseded: Vec<String> = next_sup
        .superseded_layer_hashes()
        .into_iter()
        .filter(|h| !prev_set.contains(h))
        .collect();
    if newly_superseded.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let newly_set: BTreeSet<&str> = newly_superseded.iter().map(String::as_str).collect();
    let mut stale_entries = Vec::new();
    for (id, _, _) in index.list_kb_entries_with_paths(handle.name())? {
        let Ok(eid) = EntryId::parse_lenient(&id) else {
            continue;
        };
        let Ok(Some(raw_meta)) = handle.read_meta_raw(&eid) else {
            continue;
        };
        let Ok(recs) = parse_meta_jsonl(&raw_meta) else {
            continue;
        };
        let hit = recs.iter().any(|r| {
            r.kind == fes2_model::MetaKind::Verification
                && r.data
                    .get("layer_hash")
                    .and_then(Value::as_str)
                    .and_then(|s| normalize_sha256_ref(s).ok())
                    .is_some_and(|h| newly_set.contains(h.as_str()))
        });
        if hit {
            stale_entries.push(id);
        }
    }
    stale_entries.sort();
    Ok((newly_superseded, stale_entries))
}

fn find_slice_record<'a>(
    records: &'a [ArtifactLayerRecord],
    hash: &str,
    explicit_layer: Option<&str>,
) -> Option<&'a ArtifactLayerRecord> {
    if let Some(lh) = explicit_layer {
        return records.iter().rev().find(|r| {
            r.record_kind == ArtifactRecordKind::Layer
                && r.source_hash == hash
                && r.layer_hash.as_deref() == Some(lh)
        });
    }
    if let Some(layer_match) = records.iter().rev().find(|r| {
        r.record_kind == ArtifactRecordKind::Layer && r.layer_hash.as_deref() == Some(hash)
    }) {
        return Some(layer_match);
    }
    records
        .iter()
        .rev()
        .find(|r| r.record_kind == ArtifactRecordKind::Raw && r.source_hash == hash)
}

fn resolve_record_file_path(
    scoped: &ScopedLibrary<'_>,
    handle: &KbHandle,
    rec: &ArtifactLayerRecord,
) -> Result<PathBuf, FesError> {
    match &rec.location {
        ArtifactStorageLocation::LocalBlob { rel_path } => {
            resolve_contained_local_artifact_path(handle, rel_path)
        }
        ArtifactStorageLocation::ArchiveRef { archive_root, .. } => {
            let root = resolve_archive_root_by_name(scoped, archive_root)?;
            resolve_configured_archive_hash(root, rec.content_hash())?.ok_or_else(|| {
                FesError::new(
                    ErrorCode::NotFound,
                    format!(
                        "artifact '{}' not found in configured archive root '{archive_root}'",
                        rec.content_hash()
                    ),
                )
            })
        }
    }
}

fn resolve_unregistered_hash_path(
    scoped: &ScopedLibrary<'_>,
    handle: &KbHandle,
    sha256_ref: &str,
) -> Result<PathBuf, FesError> {
    let hex = normalize_sha256_hex(sha256_ref)?;
    let local_rel = format!(".kb/artifacts/blobs/{}/{hex}", &hex[..2]);
    if let Ok(path) = resolve_contained_local_artifact_path(handle, &local_rel) {
        return Ok(path);
    }
    for root in scoped.archives().values() {
        if root.unset_env_var.is_some() {
            continue;
        }
        if let Ok(Some(path)) = resolve_configured_archive_hash(root, &hex) {
            return Ok(path);
        }
    }
    Err(FesError::new(
        ErrorCode::NotFound,
        format!("artifact '{sha256_ref}' not found in local store or configured archive roots"),
    ))
}

pub(crate) fn resolve_archive_root_by_name<'a>(
    scoped: &'a ScopedLibrary<'_>,
    name: &str,
) -> Result<&'a ConfiguredArchiveRoot, FesError> {
    scoped.archive(name).ok_or_else(|| {
        FesError::new(
            ErrorCode::NotFound,
            format!(
                "configured archive root '{name}' not found in library '{}'",
                scoped.library_name()
            ),
        )
    })
}

fn lookup_proviso_meta(
    root: &ConfiguredArchiveRoot,
    hex: &str,
) -> (Option<String>, Option<String>) {
    if root.kind != ArchiveRootKind::ProvisoManifest || root.unset_env_var.is_some() {
        return (None, None);
    }
    let Ok(arch) = ProvisoManifestArchive::open(&root.root_dir) else {
        return (None, None);
    };
    let Ok(Some(blob)) = arch.resolve_hash(hex) else {
        return (None, None);
    };
    let url = (!blob.entry.url.trim().is_empty()).then_some(blob.entry.url);
    (blob.entry.capture_id, url)
}

fn require_local_host_file_access(scoped: &ScopedLibrary<'_>, op: &str) -> Result<(), FesError> {
    if scoped.principal().auth_mode != AuthMode::Local {
        return Err(FesError::new(
            ErrorCode::PermissionDenied,
            format!(
                "operation '{op}' with local host file paths is restricted to direct local CLI callers; use archive_root or inline content over HTTP RPC"
            ),
        ));
    }
    Ok(())
}

pub(crate) fn clean_opt(opt: Option<&str>) -> Option<String> {
    opt.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
