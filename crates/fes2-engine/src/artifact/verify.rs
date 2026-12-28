//! `fes artifact verify`: hashes the files that the artifact manifest and meta records name, and
//! reports any that are missing or changed. `fes lint` runs the same check.

use crate::artifact::store::{
    read_artifact_manifest_records, verify_local_blob, ARTIFACTS_MANIFEST_REL,
};
use crate::authz::ScopedLibrary;
use crate::library::archives::{
    normalize_sha256_hex, verify_configured_archive_blob, BlobVerifyStatus,
};
use crate::library::KbHandle;
use fes2_index::SqliteIndex;
use fes2_model::{
    ArtifactLayerRecord, ArtifactStorageLocation, ArtifactVerifyIssue, ArtifactVerifyIssueKind,
    ArtifactVerifyOutcome, ArtifactVerifyRequest, Capability, ErrorCode, FesError, LintFinding,
    LintSeverity,
};
use std::collections::BTreeSet;

pub fn exec_artifact_verify(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &ArtifactVerifyRequest,
) -> Result<ArtifactVerifyOutcome, FesError> {
    let handles: Vec<&KbHandle> = if let Some(kb) = &req.kb {
        vec![scoped.resolve_kb_for(Some(kb), Capability::Read)?]
    } else {
        scoped.authorized_handles(Capability::Read)
    };
    let mut checked_kbs = Vec::with_capacity(handles.len());
    let mut checked_artifacts = 0usize;
    let mut verified_count = 0usize;
    let mut issues = Vec::new();

    for handle in handles {
        checked_kbs.push(handle.name().to_owned());
        let stats = verify_single_kb(scoped, handle, index, &mut issues)?;
        checked_artifacts += stats.checked;
        verified_count += stats.verified;
    }

    Ok(ArtifactVerifyOutcome {
        library: scoped.library_name().to_owned(),
        checked_kbs,
        checked_artifacts,
        verified_count,
        error_count: issues.len(),
        issues,
    })
}

/// Concise hook invoked from `ops_lint::lint_single_kb` to surface artifact integrity errors.
pub(crate) fn lint_kb_artifacts(
    scoped: &ScopedLibrary<'_>,
    handle: &KbHandle,
    index: &SqliteIndex,
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    let mut issues = Vec::new();
    let _ = verify_single_kb(scoped, handle, index, &mut issues)?;
    for issue in issues {
        findings.push(LintFinding::new(
            issue.kb,
            issue.entry_id,
            issue.path,
            LintSeverity::Error,
            "artifact_integrity",
            issue.message,
        ));
    }
    Ok(())
}

struct KbVerifyCounts {
    checked: usize,
    verified: usize,
}

fn verify_single_kb(
    scoped: &ScopedLibrary<'_>,
    handle: &KbHandle,
    index: &SqliteIndex,
    issues: &mut Vec<ArtifactVerifyIssue>,
) -> Result<KbVerifyCounts, FesError> {
    let mut counts = KbVerifyCounts {
        checked: 0,
        verified: 0,
    };
    let records = match read_artifact_manifest_records(handle) {
        Ok(recs) => recs,
        Err(err) if err.code == ErrorCode::OutsideKbRoot => {
            issues.push(ArtifactVerifyIssue {
                kb: handle.name().to_owned(),
                entry_id: None,
                expected_hash: String::new(),
                actual_hash: None,
                kind: ArtifactVerifyIssueKind::UnsafePath,
                path: ARTIFACTS_MANIFEST_REL.to_owned(),
                message: err.message,
            });
            return Ok(counts);
        }
        Err(err) => {
            issues.push(ArtifactVerifyIssue {
                kb: handle.name().to_owned(),
                entry_id: None,
                expected_hash: String::new(),
                actual_hash: None,
                kind: ArtifactVerifyIssueKind::CorruptManifest,
                path: ARTIFACTS_MANIFEST_REL.to_owned(),
                message: err.message,
            });
            return Ok(counts);
        }
    };

    let mut manifest_hashes = BTreeSet::new();
    for rec in &records {
        counts.checked += 1;
        if let Ok(hex) = normalize_sha256_hex(rec.content_hash()) {
            manifest_hashes.insert(hex);
        }
        if verify_manifest_record(scoped, handle, rec, issues) {
            counts.verified += 1;
        }
    }

    verify_meta_referenced_hashes(scoped, handle, index, &manifest_hashes, &mut counts, issues)?;
    Ok(counts)
}

fn verify_manifest_record(
    scoped: &ScopedLibrary<'_>,
    handle: &KbHandle,
    rec: &ArtifactLayerRecord,
    issues: &mut Vec<ArtifactVerifyIssue>,
) -> bool {
    if let Err(err) = rec.validate_record_kind_invariants() {
        issues.push(ArtifactVerifyIssue {
            kb: handle.name().to_owned(),
            entry_id: None,
            expected_hash: rec.content_hash().to_owned(),
            actual_hash: None,
            kind: ArtifactVerifyIssueKind::CorruptManifest,
            path: ARTIFACTS_MANIFEST_REL.to_owned(),
            message: err.message,
        });
        return false;
    }
    let expected = rec.content_hash().to_owned();
    match &rec.location {
        ArtifactStorageLocation::LocalBlob { rel_path } => {
            let v = verify_local_blob(handle, rel_path, &expected);
            let ok = record_blob_status(handle.name(), None, &expected, rel_path, v.status, issues);
            ok && check_manifest_size(
                handle.name(),
                &expected,
                rel_path,
                rec.size_bytes,
                v.actual_size,
                issues,
            )
        }
        ArtifactStorageLocation::ArchiveRef {
            archive_root,
            stored_name,
            ..
        } => {
            let display_path = match stored_name {
                Some(name) => format!("archive:{archive_root}/{name}"),
                None => format!("archive:{archive_root}/{expected}"),
            };
            let Some(root) = scoped.archive_for_kb(handle.name(), archive_root) else {
                issues.push(ArtifactVerifyIssue {
                    kb: handle.name().to_owned(),
                    entry_id: None,
                    expected_hash: expected,
                    actual_hash: None,
                    kind: ArtifactVerifyIssueKind::MissingArchiveRoot,
                    path: display_path,
                    message: format!("configured archive root '{archive_root}' is not registered"),
                });
                return false;
            };
            match verify_configured_archive_blob(root, &expected) {
                Ok(v) => {
                    let ok = record_blob_status(
                        handle.name(),
                        None,
                        &expected,
                        &display_path,
                        v.status,
                        issues,
                    );
                    ok && check_manifest_size(
                        handle.name(),
                        &expected,
                        &display_path,
                        rec.size_bytes,
                        v.actual_size,
                        issues,
                    )
                }
                Err(err) => {
                    let kind = if err.code == ErrorCode::OutsideKbRoot {
                        ArtifactVerifyIssueKind::UnsafePath
                    } else if err.code == ErrorCode::NotFound {
                        ArtifactVerifyIssueKind::MissingArchiveRoot
                    } else {
                        ArtifactVerifyIssueKind::ArchiveError
                    };
                    issues.push(ArtifactVerifyIssue {
                        kb: handle.name().to_owned(),
                        entry_id: None,
                        expected_hash: expected,
                        actual_hash: None,
                        kind,
                        path: display_path,
                        message: err.message,
                    });
                    false
                }
            }
        }
    }
}

fn check_manifest_size(
    kb: &str,
    expected_hash: &str,
    path: &str,
    recorded_size: u64,
    actual_size: Option<u64>,
    issues: &mut Vec<ArtifactVerifyIssue>,
) -> bool {
    if let Some(actual) = actual_size {
        if actual != recorded_size {
            issues.push(ArtifactVerifyIssue {
                kb: kb.to_owned(),
                entry_id: None,
                expected_hash: expected_hash.to_owned(),
                actual_hash: None,
                kind: ArtifactVerifyIssueKind::CorruptManifest,
                path: path.to_owned(),
                message: format!(
                    "manifest size_bytes mismatch for '{expected_hash}' at '{path}': recorded {recorded_size} bytes, actual {actual} bytes"
                ),
            });
            return false;
        }
    }
    true
}

fn verify_meta_referenced_hashes(
    scoped: &ScopedLibrary<'_>,
    handle: &KbHandle,
    index: &SqliteIndex,
    manifest_hashes: &BTreeSet<String>,
    counts: &mut KbVerifyCounts,
    issues: &mut Vec<ArtifactVerifyIssue>,
) -> Result<(), FesError> {
    let mut checked_meta_hashes: BTreeSet<(String, String)> = BTreeSet::new();
    for (id, _, _) in index.list_kb_entries_with_paths(handle.name())? {
        let Ok(eid) = fes2_model::EntryId::parse_lenient(&id) else {
            continue;
        };
        let meta_rel = format!(".kb/meta/{}", eid.encoded_meta_filename());
        let ledger = match handle.read_meta_ledger(&eid) {
            Ok(ledger) => ledger,
            Err(err) => {
                let kind = if err.code == ErrorCode::OutsideKbRoot {
                    ArtifactVerifyIssueKind::UnsafePath
                } else {
                    ArtifactVerifyIssueKind::CorruptManifest
                };
                issues.push(ArtifactVerifyIssue {
                    kb: handle.name().to_owned(),
                    entry_id: Some(id),
                    expected_hash: String::new(),
                    actual_hash: None,
                    kind,
                    path: meta_rel,
                    message: err.message,
                });
                continue;
            }
        };
        if let Some(first) = ledger.skipped_lines.first() {
            issues.push(ArtifactVerifyIssue {
                kb: handle.name().to_owned(),
                entry_id: Some(id.clone()),
                expected_hash: String::new(),
                actual_hash: None,
                kind: ArtifactVerifyIssueKind::CorruptManifest,
                path: meta_rel.clone(),
                message: format!(
                    "corrupt .kb/meta JSONL at line {}: {}",
                    first.line_number, first.error
                ),
            });
        }
        for rec in ledger.active_records {
            for field in ["source_hash", "layer_hash"] {
                let Some(raw_val) = rec.data.get(field).and_then(serde_json::Value::as_str) else {
                    continue;
                };
                let Ok(hex) = normalize_sha256_hex(raw_val) else {
                    continue;
                };
                if manifest_hashes.contains(&hex)
                    || !checked_meta_hashes.insert((id.clone(), hex.clone()))
                {
                    continue;
                }
                counts.checked += 1;
                if verify_unregistered_meta_hash(scoped, handle, &id, &meta_rel, &hex, issues) {
                    counts.verified += 1;
                }
            }
        }
    }
    Ok(())
}

fn verify_unregistered_meta_hash(
    scoped: &ScopedLibrary<'_>,
    handle: &KbHandle,
    entry_id: &str,
    meta_rel: &str,
    hex: &str,
    issues: &mut Vec<ArtifactVerifyIssue>,
) -> bool {
    let expected = format!("sha256:{hex}");
    let local_rel = format!(".kb/artifacts/blobs/{}/{hex}", &hex[..2]);
    let local_v = verify_local_blob(handle, &local_rel, &expected);
    match local_v.status {
        BlobVerifyStatus::Verified => return true,
        BlobVerifyStatus::HashMismatch { .. } | BlobVerifyStatus::UnsafePath { .. } => {
            return record_blob_status(
                handle.name(),
                Some(entry_id.to_owned()),
                &expected,
                &local_rel,
                local_v.status,
                issues,
            );
        }
        BlobVerifyStatus::MissingFile | BlobVerifyStatus::NotInManifest => {}
    }

    let mut had_archive_err = false;
    let mut verified_in_archive = false;
    for root in scoped.archives_for_kb(handle.name()).into_values() {
        if root.unset_env_var.is_some() {
            continue;
        }
        let p = format!("archive:{}/{hex}", root.name);
        match verify_configured_archive_blob(root, hex) {
            Ok(v) => match v.status {
                BlobVerifyStatus::Verified => {
                    verified_in_archive = true;
                    break;
                }
                BlobVerifyStatus::HashMismatch { .. } | BlobVerifyStatus::UnsafePath { .. } => {
                    return record_blob_status(
                        handle.name(),
                        Some(entry_id.to_owned()),
                        &expected,
                        &p,
                        v.status,
                        issues,
                    );
                }
                BlobVerifyStatus::MissingFile | BlobVerifyStatus::NotInManifest => {}
            },
            Err(err) => {
                had_archive_err = true;
                let kind = if err.code == ErrorCode::OutsideKbRoot {
                    ArtifactVerifyIssueKind::UnsafePath
                } else {
                    ArtifactVerifyIssueKind::ArchiveError
                };
                issues.push(ArtifactVerifyIssue {
                    kb: handle.name().to_owned(),
                    entry_id: Some(entry_id.to_owned()),
                    expected_hash: expected.clone(),
                    actual_hash: None,
                    kind,
                    path: p,
                    message: err.message,
                });
            }
        }
    }
    if verified_in_archive {
        return !had_archive_err;
    }
    if had_archive_err {
        return false;
    }

    issues.push(ArtifactVerifyIssue {
        kb: handle.name().to_owned(),
        entry_id: Some(entry_id.to_owned()),
        expected_hash: expected.clone(),
        actual_hash: None,
        kind: ArtifactVerifyIssueKind::MissingFile,
        path: meta_rel.to_owned(),
        message: format!(
            "meta ledger references missing artifact '{expected}' (not found in .kb/artifacts/ or configured archive roots)"
        ),
    });
    false
}

fn record_blob_status(
    kb: &str,
    entry_id: Option<String>,
    expected_hash: &str,
    path: &str,
    status: BlobVerifyStatus,
    issues: &mut Vec<ArtifactVerifyIssue>,
) -> bool {
    match status {
        BlobVerifyStatus::Verified => true,
        BlobVerifyStatus::MissingFile => {
            issues.push(ArtifactVerifyIssue {
                kb: kb.to_owned(),
                entry_id,
                expected_hash: expected_hash.to_owned(),
                actual_hash: None,
                kind: ArtifactVerifyIssueKind::MissingFile,
                path: path.to_owned(),
                message: format!("missing artifact blob for '{expected_hash}' at '{path}'"),
            });
            false
        }
        BlobVerifyStatus::NotInManifest => {
            issues.push(ArtifactVerifyIssue {
                kb: kb.to_owned(),
                entry_id,
                expected_hash: expected_hash.to_owned(),
                actual_hash: None,
                kind: ArtifactVerifyIssueKind::NotInManifest,
                path: path.to_owned(),
                message: format!("artifact '{expected_hash}' is not listed in external archive manifest '{path}'"),
            });
            false
        }
        BlobVerifyStatus::HashMismatch { expected, actual } => {
            issues.push(ArtifactVerifyIssue {
                kb: kb.to_owned(),
                entry_id,
                expected_hash: format!("sha256:{expected}"),
                actual_hash: Some(format!("sha256:{actual}")),
                kind: ArtifactVerifyIssueKind::HashMismatch,
                path: path.to_owned(),
                message: format!(
                    "tampered artifact blob at '{path}': expected sha256:{expected}, actual sha256:{actual}"
                ),
            });
            false
        }
        BlobVerifyStatus::UnsafePath { reason } => {
            issues.push(ArtifactVerifyIssue {
                kb: kb.to_owned(),
                entry_id,
                expected_hash: expected_hash.to_owned(),
                actual_hash: None,
                kind: ArtifactVerifyIssueKind::UnsafePath,
                path: path.to_owned(),
                message: format!("unsafe artifact path '{path}': {reason}"),
            });
            false
        }
    }
}
