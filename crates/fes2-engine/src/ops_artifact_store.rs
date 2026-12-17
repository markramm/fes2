//! Safe `.kb/artifacts/` manifest ledger and immutable content-addressed local blob storage
//! (`O_NOFOLLOW` + canonical KB-root containment + never-overwrite CAS).

use crate::library::KbHandle;
use crate::library_archives::{normalize_sha256_hex, BlobVerification, BlobVerifyStatus};
use crate::ops_write_paths::{
    apply_nofollow, cleanup_stale_tmp_files_in_dir, is_symlink_loop_io_error,
};
use crate::sha256::{sha256_bytes_hex, sha256_reader_hex};
use fes2_model::{
    compute_superseded_layers, parse_artifact_manifest_jsonl, ArtifactLayerRecord, ErrorCode,
    FesError, SupersededLayerIndex,
};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const ARTIFACTS_MANIFEST_REL: &str = ".kb/artifacts/manifest.jsonl";

static TMP_BLOB_SEQ: AtomicU64 = AtomicU64::new(0);

fn map_artifact_io_err(path: &Path, err: &std::io::Error) -> FesError {
    if is_symlink_loop_io_error(err) {
        return FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("refusing symlinked artifact path '{}'", path.display()),
        );
    }
    let code = if err.kind() == ErrorKind::NotFound {
        ErrorCode::NotFound
    } else if err.kind() == ErrorKind::PermissionDenied {
        ErrorCode::PermissionDenied
    } else {
        ErrorCode::IoError
    };
    FesError::new(
        code,
        format!("artifact I/O error '{}': {err}", path.display()),
    )
}

fn ensure_real_dir(
    canon_root: &Path,
    dir: &Path,
    create_if_missing: bool,
) -> Result<bool, FesError> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("refusing symlinked artifact directory '{}'", dir.display()),
                ));
            }
            if !meta.is_dir() {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!("expected directory at '{}'", dir.display()),
                ));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            if !create_if_missing {
                return Ok(false);
            }
            if let Err(cerr) = std::fs::create_dir(dir) {
                if cerr.kind() != ErrorKind::AlreadyExists {
                    return Err(map_artifact_io_err(dir, &cerr));
                }
            }
            let meta = std::fs::symlink_metadata(dir).map_err(|e| map_artifact_io_err(dir, &e))?;
            if meta.file_type().is_symlink() {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("refusing symlinked artifact directory '{}'", dir.display()),
                ));
            }
            if !meta.is_dir() {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!("expected directory at '{}'", dir.display()),
                ));
            }
        }
        Err(err) => return Err(map_artifact_io_err(dir, &err)),
    }
    let canon = std::fs::canonicalize(dir).map_err(|_| {
        FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("artifact directory '{}' escapes KB root", dir.display()),
        )
    })?;
    if !canon.starts_with(canon_root) {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!(
                "artifact directory '{}' resolves outside KB root",
                dir.display()
            ),
        ));
    }
    Ok(true)
}

pub(crate) fn validate_contained_artifacts_dir(
    handle: &KbHandle,
    create_if_missing: bool,
) -> Result<Option<(PathBuf, PathBuf)>, FesError> {
    let canon_root = std::fs::canonicalize(handle.root_dir())
        .map_err(|e| map_artifact_io_err(handle.root_dir(), &e))?;
    let kb_dir = handle.root_dir().join(".kb");
    if !ensure_real_dir(&canon_root, &kb_dir, create_if_missing)? {
        return Ok(None);
    }
    let art_dir = kb_dir.join("artifacts");
    if !ensure_real_dir(&canon_root, &art_dir, create_if_missing)? {
        return Ok(None);
    }
    Ok(Some((canon_root, art_dir)))
}

fn validate_contained_regular_file(canon_root: &Path, path: &Path) -> Result<bool, FesError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("refusing symlinked artifact file '{}'", path.display()),
                ));
            }
            if !meta.is_file() {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("artifact path '{}' is not a regular file", path.display()),
                ));
            }
            let canon = std::fs::canonicalize(path).map_err(|_| {
                FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("artifact file '{}' escapes KB root", path.display()),
                )
            })?;
            if !canon.starts_with(canon_root) {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!(
                        "artifact file '{}' resolves outside KB root",
                        path.display()
                    ),
                ));
            }
            Ok(true)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(map_artifact_io_err(path, &err)),
    }
}

pub(crate) fn read_artifact_manifest_records(
    handle: &KbHandle,
) -> Result<Vec<ArtifactLayerRecord>, FesError> {
    let Some((canon_root, art_dir)) = validate_contained_artifacts_dir(handle, false)? else {
        return Ok(Vec::new());
    };
    let manifest_path = art_dir.join("manifest.jsonl");
    if !validate_contained_regular_file(&canon_root, &manifest_path)? {
        return Ok(Vec::new());
    }
    let raw = read_contained_text_file_nofollow(&manifest_path)?;
    parse_artifact_manifest_jsonl(&raw)
}

pub(crate) fn load_kb_superseded_layers(handle: &KbHandle) -> SupersededLayerIndex {
    match read_artifact_manifest_records(handle) {
        Ok(records) => compute_superseded_layers(&records),
        Err(_) => SupersededLayerIndex::default(),
    }
}

pub(crate) fn append_artifact_manifest_records(
    handle: &KbHandle,
    records: &[ArtifactLayerRecord],
) -> Result<(), FesError> {
    if records.is_empty() {
        return Ok(());
    }
    let Some((canon_root, art_dir)) = validate_contained_artifacts_dir(handle, true)? else {
        return Err(FesError::new(
            ErrorCode::IoError,
            "failed initializing .kb/artifacts directory",
        ));
    };
    cleanup_stale_tmp_files_in_dir(&art_dir);
    let manifest_path = art_dir.join("manifest.jsonl");
    let _ = validate_contained_regular_file(&canon_root, &manifest_path)?;

    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    apply_nofollow(&mut opts);
    let mut file = opts
        .open(&manifest_path)
        .map_err(|e| map_artifact_io_err(&manifest_path, &e))?;
    for rec in records {
        let mut line = serde_json::to_string(rec)
            .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
        line.push('\n');
        file.write_all(line.as_bytes())
            .map_err(|e| map_artifact_io_err(&manifest_path, &e))?;
    }
    file.sync_all()
        .map_err(|e| map_artifact_io_err(&manifest_path, &e))?;
    Ok(())
}

pub(crate) struct StoredLocalBlob {
    pub sha256_ref: String,
    pub size_bytes: u64,
    pub rel_path: String,
    pub created: bool,
}

pub(crate) fn store_local_blob_from_file(
    handle: &KbHandle,
    src_path: &Path,
) -> Result<StoredLocalBlob, FesError> {
    let meta = std::fs::metadata(src_path).map_err(|e| map_artifact_io_err(src_path, &e))?;
    if !meta.is_file() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "artifact source '{}' is not a regular file",
                src_path.display()
            ),
        ));
    }
    let src_file = File::open(src_path).map_err(|e| map_artifact_io_err(src_path, &e))?;
    let (hex, size_bytes) =
        sha256_reader_hex(src_file).map_err(|e| map_artifact_io_err(src_path, &e))?;
    let (shard_dir, target_path, rel_path) = prepare_blob_target(handle, &hex)?;
    if let Some(existing) =
        check_existing_immutable_blob(&target_path, &hex, &rel_path, size_bytes)?
    {
        return Ok(existing);
    }
    let tmp_path = temp_blob_path(&shard_dir);
    let mut reader = File::open(src_path).map_err(|e| map_artifact_io_err(src_path, &e))?;
    let mut writer = File::create(&tmp_path).map_err(|e| map_artifact_io_err(&tmp_path, &e))?;
    let mut hasher = crate::sha256::Sha256Hasher::new();
    let mut buf = [0u8; 16 * 1024];
    let mut copied = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| map_artifact_io_err(src_path, &e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        writer
            .write_all(&buf[..n])
            .map_err(|e| map_artifact_io_err(&tmp_path, &e))?;
        copied = copied.saturating_add(n as u64);
    }
    writer
        .sync_all()
        .map_err(|e| map_artifact_io_err(&tmp_path, &e))?;
    drop(writer);
    let copied_hex = hasher.finalize_hex();
    if copied_hex != hex {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(FesError::new(
            ErrorCode::IoError,
            format!(
                "source file '{}' changed concurrently while hashing",
                src_path.display()
            ),
        ));
    }
    finalize_atomic_blob(&tmp_path, &target_path)?;
    Ok(StoredLocalBlob {
        sha256_ref: format!("sha256:{hex}"),
        size_bytes: copied,
        rel_path,
        created: true,
    })
}

pub(crate) fn store_local_blob_from_bytes(
    handle: &KbHandle,
    bytes: &[u8],
) -> Result<StoredLocalBlob, FesError> {
    let hex = sha256_bytes_hex(bytes);
    let size_bytes = bytes.len() as u64;
    let (shard_dir, target_path, rel_path) = prepare_blob_target(handle, &hex)?;
    if let Some(existing) =
        check_existing_immutable_blob(&target_path, &hex, &rel_path, size_bytes)?
    {
        return Ok(existing);
    }
    let tmp_path = temp_blob_path(&shard_dir);
    let mut writer = File::create(&tmp_path).map_err(|e| map_artifact_io_err(&tmp_path, &e))?;
    writer
        .write_all(bytes)
        .and_then(|()| writer.sync_all())
        .map_err(|e| map_artifact_io_err(&tmp_path, &e))?;
    drop(writer);
    finalize_atomic_blob(&tmp_path, &target_path)?;
    Ok(StoredLocalBlob {
        sha256_ref: format!("sha256:{hex}"),
        size_bytes,
        rel_path,
        created: true,
    })
}

fn prepare_blob_target(
    handle: &KbHandle,
    hex: &str,
) -> Result<(PathBuf, PathBuf, String), FesError> {
    let Some((canon_root, art_dir)) = validate_contained_artifacts_dir(handle, true)? else {
        return Err(FesError::new(
            ErrorCode::IoError,
            "failed initializing .kb/artifacts directory",
        ));
    };
    let blobs_dir = art_dir.join("blobs");
    ensure_real_dir(&canon_root, &blobs_dir, true)?;
    let shard = &hex[..2];
    let shard_dir = blobs_dir.join(shard);
    ensure_real_dir(&canon_root, &shard_dir, true)?;
    cleanup_stale_tmp_files_in_dir(&shard_dir);
    let target_path = shard_dir.join(hex);
    let rel_path = format!(".kb/artifacts/blobs/{shard}/{hex}");
    Ok((shard_dir, target_path, rel_path))
}

fn temp_blob_path(shard_dir: &Path) -> PathBuf {
    let seq = TMP_BLOB_SEQ.fetch_add(1, Ordering::Relaxed);
    shard_dir.join(format!(".fes2-tmp-{}-{seq}", std::process::id()))
}

fn check_existing_immutable_blob(
    target_path: &Path,
    expected_hex: &str,
    rel_path: &str,
    size_bytes: u64,
) -> Result<Option<StoredLocalBlob>, FesError> {
    let meta = match std::fs::symlink_metadata(target_path) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(map_artifact_io_err(target_path, &err)),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!(
                "refusing symlinked or non-regular local artifact blob '{}'",
                target_path.display()
            ),
        ));
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    apply_nofollow(&mut opts);
    let file = opts
        .open(target_path)
        .map_err(|e| map_artifact_io_err(target_path, &e))?;
    let (actual_hex, actual_size) =
        sha256_reader_hex(file).map_err(|e| map_artifact_io_err(target_path, &e))?;
    if actual_hex != expected_hex {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!(
                "existing immutable artifact blob '{rel_path}' failed integrity check (expected sha256:{expected_hex}, got sha256:{actual_hex}); refusing overwrite"
            ),
        ));
    }
    Ok(Some(StoredLocalBlob {
        sha256_ref: format!("sha256:{expected_hex}"),
        size_bytes: actual_size.max(size_bytes),
        rel_path: rel_path.to_owned(),
        created: false,
    }))
}

fn finalize_atomic_blob(tmp_path: &Path, target_path: &Path) -> Result<(), FesError> {
    if let Err(err) = std::fs::rename(tmp_path, target_path) {
        let _ = std::fs::remove_file(tmp_path);
        return Err(map_artifact_io_err(target_path, &err));
    }
    Ok(())
}

pub(crate) fn resolve_contained_local_artifact_path(
    handle: &KbHandle,
    rel_path: &str,
) -> Result<PathBuf, FesError> {
    let has_drive = rel_path.len() >= 2
        && rel_path.as_bytes()[0].is_ascii_alphabetic()
        && rel_path.as_bytes()[1] == b':';
    let path = Path::new(rel_path);
    if !rel_path.starts_with(".kb/artifacts/")
        || rel_path.contains('\0')
        || rel_path.contains('\\')
        || has_drive
        || path.is_absolute()
        || rel_path
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        || !path.components().all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("artifact local path '{rel_path}' escapes '.kb/artifacts/'"),
        ));
    }
    let Some((canon_root, _)) = validate_contained_artifacts_dir(handle, false)? else {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!("local artifact blob '{rel_path}' not found"),
        ));
    };
    let abs = handle.root_dir().join(path);
    if !validate_contained_regular_file(&canon_root, &abs)? {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!("local artifact blob '{rel_path}' not found"),
        ));
    }
    std::fs::canonicalize(&abs).map_err(|_| {
        FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("local artifact blob '{rel_path}' escapes KB root"),
        )
    })
}

pub(crate) fn verify_local_blob(
    handle: &KbHandle,
    rel_path: &str,
    expected_sha256: &str,
) -> BlobVerification {
    let expected_hex = match normalize_sha256_hex(expected_sha256) {
        Ok(h) => h,
        Err(err) => {
            return BlobVerification {
                sha256: expected_sha256.to_owned(),
                stored_name: Some(rel_path.to_owned()),
                path: None,
                expected_size: None,
                actual_size: None,
                status: BlobVerifyStatus::UnsafePath {
                    reason: err.message,
                },
            };
        }
    };
    let safe_path = match resolve_contained_local_artifact_path(handle, rel_path) {
        Ok(p) => p,
        Err(err) if err.code == ErrorCode::NotFound => {
            return BlobVerification {
                sha256: expected_hex,
                stored_name: Some(rel_path.to_owned()),
                path: None,
                expected_size: None,
                actual_size: None,
                status: BlobVerifyStatus::MissingFile,
            };
        }
        Err(err) => {
            return BlobVerification {
                sha256: expected_hex,
                stored_name: Some(rel_path.to_owned()),
                path: None,
                expected_size: None,
                actual_size: None,
                status: BlobVerifyStatus::UnsafePath {
                    reason: err.message,
                },
            };
        }
    };
    let mut opts = OpenOptions::new();
    opts.read(true);
    apply_nofollow(&mut opts);
    let file = match opts.open(&safe_path) {
        Ok(f) => f,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return BlobVerification {
                sha256: expected_hex,
                stored_name: Some(rel_path.to_owned()),
                path: None,
                expected_size: None,
                actual_size: None,
                status: BlobVerifyStatus::MissingFile,
            };
        }
        Err(err) => {
            return BlobVerification {
                sha256: expected_hex,
                stored_name: Some(rel_path.to_owned()),
                path: Some(safe_path.clone()),
                expected_size: None,
                actual_size: None,
                status: BlobVerifyStatus::UnsafePath {
                    reason: map_artifact_io_err(&safe_path, &err).message,
                },
            };
        }
    };
    match sha256_reader_hex(file) {
        Ok((actual_hex, actual_size)) => {
            let status = if actual_hex == expected_hex {
                BlobVerifyStatus::Verified
            } else {
                BlobVerifyStatus::HashMismatch {
                    expected: expected_hex.clone(),
                    actual: actual_hex,
                }
            };
            BlobVerification {
                sha256: expected_hex,
                stored_name: Some(rel_path.to_owned()),
                path: Some(safe_path),
                expected_size: None,
                actual_size: Some(actual_size),
                status,
            }
        }
        Err(err) => BlobVerification {
            sha256: expected_hex,
            stored_name: Some(rel_path.to_owned()),
            path: Some(safe_path),
            expected_size: None,
            actual_size: None,
            status: BlobVerifyStatus::UnsafePath {
                reason: format!("failed hashing local blob '{rel_path}': {err}"),
            },
        },
    }
}

pub(crate) fn read_contained_text_file_nofollow(path: &Path) -> Result<String, FesError> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    apply_nofollow(&mut opts);
    let mut file = opts.open(path).map_err(|e| map_artifact_io_err(path, &e))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| map_artifact_io_err(path, &e))?;
    String::from_utf8(bytes).map_err(|err| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!(
                "artifact '{}' is not valid UTF-8 text: {err}",
                path.display()
            ),
        )
    })
}
