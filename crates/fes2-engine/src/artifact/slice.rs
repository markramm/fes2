//! `fes artifact slice`: returns a range of lines or rows from an artifact file.
//!
//! The file's SHA-256 is computed while it is read and must match the recorded hash.

use crate::artifact::store::{
    map_artifact_io_err, read_artifact_manifest_records, resolve_contained_local_artifact_path,
};
use crate::artifact::{resolve_archive_root_by_name, same_opt_sha256_ref, same_sha256_ref};
use crate::authz::ScopedLibrary;
use crate::library::archives::{normalize_sha256_hex, resolve_configured_archive_hash};
use crate::library::KbHandle;
use crate::sha256::{sha256_bytes_hex, Sha256Hasher};
use crate::write::paths::apply_nofollow;
use fes2_model::{
    normalize_sha256_ref, ArtifactLayerRecord, ArtifactRecordKind, ArtifactSliceLocator,
    ArtifactSliceOutcome, ArtifactSliceRequest, ArtifactStorageLocation, Capability, ErrorCode,
    FesError,
};
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

/// Upper bound on returned slice bytes to prevent RPC OOM on huge ranges.
pub(crate) const MAX_SLICE_OUTPUT_BYTES: usize = 2 * 1024 * 1024;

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
    let (path, expected_hex, source_hash, layer_hash, verbatim_text_layer) = match matched {
        Some(rec) => {
            let p = resolve_record_file_path(scoped, handle, rec)?;
            let expected_hex = normalize_sha256_hex(rec.content_hash()).map_err(|err| {
                FesError::new(
                    ErrorCode::ValidationFailed,
                    format!(
                        "invalid manifest digest '{}': {}",
                        rec.content_hash(),
                        err.message
                    ),
                )
            })?;
            let norm_src =
                normalize_sha256_ref(&rec.source_hash).unwrap_or_else(|_| rec.source_hash.clone());
            let norm_layer = rec
                .layer_hash
                .as_deref()
                .map(|lh| normalize_sha256_ref(lh).unwrap_or_else(|_| lh.to_owned()));
            (
                p,
                expected_hex,
                norm_src,
                norm_layer,
                rec.verbatim_text_layer,
            )
        }
        None => {
            let lookup_hash = explicit_layer.as_deref().unwrap_or(&target_hash);
            let expected_hex = normalize_sha256_hex(lookup_hash)?;
            let p = resolve_unregistered_hash_path(scoped, handle, lookup_hash)?;
            (p, expected_hex, target_hash, explicit_layer, None)
        }
    };

    let (start_line, end_line) = locator.bounds();
    let locator_str = locator.to_canonical_string();
    let (slice_content, total_lines) = slice_verified_text_file_nofollow(
        &path,
        &expected_hex,
        start_line,
        end_line,
        &locator_str,
    )?;
    let slice_sha256 = format!("sha256:{}", sha256_bytes_hex(slice_content.as_bytes()));

    Ok(ArtifactSliceOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        source_hash,
        layer_hash,
        locator: locator_str,
        start_line,
        end_line,
        total_lines,
        verbatim_text_layer,
        slice_sha256,
        content: slice_content,
    })
}

fn find_slice_record<'a>(
    records: &'a [ArtifactLayerRecord],
    hash: &str,
    explicit_layer: Option<&str>,
) -> Option<&'a ArtifactLayerRecord> {
    if let Some(lh) = explicit_layer {
        return records.iter().rev().find(|r| {
            r.record_kind == ArtifactRecordKind::Layer
                && same_sha256_ref(&r.source_hash, hash)
                && same_opt_sha256_ref(r.layer_hash.as_deref(), Some(lh))
        });
    }
    if let Some(layer_match) = records.iter().rev().find(|r| {
        r.record_kind == ArtifactRecordKind::Layer
            && same_opt_sha256_ref(r.layer_hash.as_deref(), Some(hash))
    }) {
        return Some(layer_match);
    }
    records
        .iter()
        .rev()
        .find(|r| r.record_kind == ArtifactRecordKind::Raw && same_sha256_ref(&r.source_hash, hash))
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
            let root = resolve_archive_root_by_name(scoped, handle.name(), archive_root)?;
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
    for root in scoped.archives_for_kb(handle.name()).into_values() {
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

fn slice_verified_text_file_nofollow(
    path: &Path,
    expected_hex: &str,
    start_line: usize,
    end_line: usize,
    locator_label: &str,
) -> Result<(String, usize), FesError> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    apply_nofollow(&mut opts);
    let file = opts.open(path).map_err(|e| map_artifact_io_err(path, &e))?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256Hasher::new();
    let mut raw_line = Vec::new();
    let mut total_lines = 0usize;
    let mut captured = String::new();
    let mut captured_lines = 0usize;
    let mut utf8_err: Option<String> = None;

    loop {
        raw_line.clear();
        let n = reader
            .read_until(b'\n', &mut raw_line)
            .map_err(|e| map_artifact_io_err(path, &e))?;
        if n == 0 {
            break;
        }
        hasher.update(&raw_line);
        total_lines += 1;
        let line_bytes = raw_line
            .strip_suffix(b"\n")
            .map_or(raw_line.as_slice(), |s| s.strip_suffix(b"\r").unwrap_or(s));
        match std::str::from_utf8(line_bytes) {
            Ok(line_str) => {
                if total_lines >= start_line && total_lines <= end_line {
                    if captured_lines > 0 {
                        captured.push('\n');
                    }
                    captured.push_str(line_str);
                    captured_lines += 1;
                    if captured.len() > MAX_SLICE_OUTPUT_BYTES {
                        return Err(FesError::new(
                            ErrorCode::InvalidArgument,
                            format!(
                                "requested slice '{locator_label}' exceeds maximum output size of {MAX_SLICE_OUTPUT_BYTES} bytes"
                            ),
                        ));
                    }
                }
            }
            Err(err) if utf8_err.is_none() => {
                utf8_err = Some(format!(
                    "artifact '{}' is not valid UTF-8 text: {err}",
                    path.display()
                ));
            }
            Err(_) => {}
        }
        if raw_line.capacity() > 64 * 1024 {
            raw_line.shrink_to(64 * 1024);
        }
    }

    let actual_hex = hasher.finalize_hex();
    if actual_hex != expected_hex {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!(
                "artifact blob '{}' failed SHA-256 verification (expected sha256:{expected_hex}, got sha256:{actual_hex})",
                path.display()
            ),
        ));
    }
    if let Some(msg) = utf8_err {
        return Err(FesError::new(ErrorCode::ValidationFailed, msg));
    }
    if total_lines == 0 || start_line > total_lines || end_line > total_lines {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "slice locator '{locator_label}' is out of bounds for artifact with {total_lines} line(s)"
            ),
        ));
    }
    Ok((captured, total_lines))
}
