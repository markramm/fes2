//! `fes artifact attach` and `attach-layer`: record a source file, and the layers derived from it
//! such as extracted text, in a KB's artifact manifest. Also holds helpers that the other
//! artifact commands share.
//!
//! See ADR-0008 §4 and ADR-0009 §3.

pub(crate) mod proviso;
pub(crate) mod proviso_parse;
pub(crate) mod slice;
pub(crate) mod store;
pub(crate) mod verify;

use crate::artifact::store::{
    append_artifact_manifest_records, read_artifact_manifest_records, store_local_blob_from_bytes,
    store_local_blob_from_file,
};
use crate::authz::ScopedLibrary;
use crate::files::lock::KbWriteLock;
use crate::library::archives::{
    verify_configured_archive_blob, BlobVerification, BlobVerifyStatus, ConfiguredArchiveRoot,
    ProvisoManifestArchive,
};
use crate::library::KbHandle;
use chrono::Utc;
use fes2_index::SqliteIndex;
use fes2_model::{
    compute_superseded_layers, normalize_sha256_ref, ArchiveRootKind, ArtifactAttachLayerRequest,
    ArtifactAttachOutcome, ArtifactAttachRequest, ArtifactLayerRecord, ArtifactRecordKind,
    ArtifactStorageLocation, AuthMode, Capability, EntryId, ErrorCode, FesError,
    SupersededLayerIndex, VerificationStatus,
};
use fes2_patch::{evaluate_verification_with_superseded_layers, parse_entry_lenient};
use serde_json::Value;
use std::collections::BTreeSet;

pub use crate::artifact::proviso::exec_artifact_ingest_proviso;
pub use crate::artifact::slice::exec_artifact_slice;
pub use crate::artifact::verify::exec_artifact_verify;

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
            let root = resolve_archive_root_by_name(scoped, handle.name(), &root_name)?;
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
            && same_sha256_ref(&r.source_hash, &record.source_hash)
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
    let already = combined.iter().any(|r| {
        r.record_kind == ArtifactRecordKind::Layer
            && same_sha256_ref(&r.source_hash, &record.source_hash)
            && same_opt_sha256_ref(r.layer_hash.as_deref(), record.layer_hash.as_deref())
            && r.layer_kind == record.layer_kind
            && r.location == record.location
    });
    if !already {
        append_artifact_manifest_records(handle, std::slice::from_ref(&record))?;
        combined.push(record.clone());
        index.sync_kb(&handle.as_disk_source())?;
    }

    let (superseded_layers, stale_entries) =
        compute_staleness_delta(scoped, handle, index, &prev_sup, &combined)?;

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
        let root = resolve_archive_root_by_name(scoped, handle.name(), &root_name)?;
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
    scoped: &ScopedLibrary<'_>,
    handle: &KbHandle,
    index: &SqliteIndex,
    prev_sup: &SupersededLayerIndex,
    all_records: &[ArtifactLayerRecord],
) -> Result<(Vec<String>, Vec<String>), FesError> {
    let next_sup = compute_superseded_layers(all_records);
    let newly_superseded_pairs: Vec<(String, String)> = next_sup
        .by_source_and_layer()
        .keys()
        .filter(|pair| !prev_sup.by_source_and_layer().contains_key(*pair))
        .cloned()
        .collect();
    if newly_superseded_pairs.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let affected_sources: Vec<String> = newly_superseded_pairs
        .iter()
        .map(|(src, _)| src.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let newly_superseded: Vec<String> = newly_superseded_pairs
        .iter()
        .map(|(_, layer)| layer.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let newly_layers: BTreeSet<&str> = newly_superseded.iter().map(String::as_str).collect();
    let known_kbs = scoped.all_library_kb_names();
    let policy = &handle.schema().epistemic;
    let mut stale_entries = Vec::new();

    for (id, rel_path) in index.list_verification_entries_by_hashes(
        handle.name(),
        &affected_sources,
        &newly_superseded,
    )? {
        let Ok(eid) = EntryId::parse_lenient(&id) else {
            continue;
        };
        let Ok(recs) = handle.read_active_meta_records(&eid) else {
            continue;
        };
        if recs.is_empty() {
            continue;
        }
        let active_indices = fes2_index::epistemic::active_verification_indices_with_kbs(
            &recs,
            policy,
            Some(&known_kbs),
        );
        let candidate_indices: Vec<usize> = active_indices
            .into_iter()
            .filter(|&idx| {
                recs[idx]
                    .data
                    .get("layer_hash")
                    .and_then(Value::as_str)
                    .and_then(|s| normalize_sha256_ref(s).ok())
                    .is_some_and(|h| newly_layers.contains(h.as_str()))
            })
            .collect();
        if candidate_indices.is_empty() {
            continue;
        }
        let Ok(raw_entry) = handle.read_entry_raw(&rel_path) else {
            continue;
        };
        let Ok(parsed) = parse_entry_lenient(&raw_entry, &id) else {
            continue;
        };
        let newly_stale = candidate_indices.into_iter().any(|idx| {
            let rec = &recs[idx];
            matches!(
                evaluate_verification_with_superseded_layers(&parsed, rec, Some(prev_sup)),
                Some(VerificationStatus::Fresh)
            ) && matches!(
                evaluate_verification_with_superseded_layers(&parsed, rec, Some(&next_sup)),
                Some(VerificationStatus::Stale { .. })
            )
        });
        if newly_stale {
            stale_entries.push(id);
        }
    }
    stale_entries.sort();
    Ok((newly_superseded, stale_entries))
}

pub(crate) fn resolve_archive_root_by_name<'a>(
    scoped: &'a ScopedLibrary<'_>,
    kb_name: &str,
    name: &str,
) -> Result<&'a ConfiguredArchiveRoot, FesError> {
    scoped.archive_for_kb(kb_name, name).ok_or_else(|| {
        FesError::new(
            ErrorCode::NotFound,
            format!(
                "configured archive root '{name}' not found for KB '{kb_name}' in library '{}'",
                scoped.library_name()
            ),
        )
        .with_suggestion(format!(
            "Declare `[archives.{name}]` (with `path` and `kind`) in `.fes2-library.toml` and run `fes library trust`, or declare an in-KB `archives:` root in `kb.yaml`."
        ))
    })
}

pub(crate) fn same_sha256_ref(a: &str, b: &str) -> bool {
    match (normalize_sha256_ref(a), normalize_sha256_ref(b)) {
        (Ok(na), Ok(nb)) => na == nb,
        (Err(_), _) | (_, Err(_)) => a == b,
    }
}

pub(crate) fn same_opt_sha256_ref(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => same_sha256_ref(x, y),
        (None, None) => true,
        (Some(_), None) | (None, Some(_)) => false,
    }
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
