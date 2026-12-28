//! Read-only access to external archives of source files: a directory of files named by SHA-256
//! (`cas_sha256`), or a Proviso archive with a manifest (`proviso_manifest`).
//!
//! Resolves a hash to a file inside the archive root and verifies the file's SHA-256.

use crate::library::archives_parse::parse_manifest_tsv;
pub use crate::library::archives_parse::{
    decode_tsv_escapes, normalize_sha256_hex, validate_proviso_stored_name, ManifestRowError,
    ProvisoCaptureTriple, ProvisoLayerKind, ProvisoManifestEntry,
};
pub(crate) use crate::library::archives_parse::{
    merge_kb_archive_roots, resolve_archive_roots_for_kb, resolve_archive_roots_for_toml,
};
use crate::sha256::sha256_reader_hex;
use crate::write::paths::{apply_nofollow, is_symlink_loop_io_error};
use fes2_model::{ArchiveRootKind, ErrorCode, FesError};
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

pub const PROVISO_MANIFEST_FILENAME: &str = "MANIFEST-proviso.txt";
pub const LEGACY_MANIFEST_FILENAME: &str = "MANIFEST-evidence-search.txt";

/// Resolved external archive root attached to a `LibraryContext`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredArchiveRoot {
    pub name: String,
    pub root_dir: PathBuf,
    pub kind: ArchiveRootKind,
    pub read_only: bool,
    pub unset_env_var: Option<String>,
    pub owner_kb: Option<String>,
}

/// Resolved safe regular file backing a manifest hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedArchiveBlob {
    pub sha256: String,
    pub stored_name: String,
    pub path: PathBuf,
    pub entry: ProvisoManifestEntry,
}

/// Outcome of reading and SHA-256 verifying an archive blob.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobVerifyStatus {
    Verified,
    NotInManifest,
    MissingFile,
    HashMismatch { expected: String, actual: String },
    UnsafePath { reason: String },
}

/// Structured result returned by `verify_blob` and `verify_configured_archive_blob`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobVerification {
    pub sha256: String,
    pub stored_name: Option<String>,
    pub path: Option<PathBuf>,
    pub expected_size: Option<u64>,
    pub actual_size: Option<u64>,
    pub status: BlobVerifyStatus,
}

/// Read-only index over a Proviso `$PROVISO_ARCHIVE` directory and its manifest TSV.
#[derive(Debug, Clone)]
pub struct ProvisoManifestArchive {
    canon_root: PathBuf,
    manifest_path: PathBuf,
    entries: Vec<ProvisoManifestEntry>,
    by_hash: BTreeMap<String, usize>,
    invalid_by_hash: BTreeMap<String, String>,
    captures: BTreeMap<String, ProvisoCaptureTriple>,
    manifest_errors: Vec<ManifestRowError>,
}

impl ProvisoManifestArchive {
    /// Opens a read-only Proviso archive, reading `MANIFEST-proviso.txt` or falling back to
    /// `MANIFEST-evidence-search.txt` when the primary manifest is absent.
    pub fn open(root_dir: &Path) -> Result<Self, FesError> {
        let canon_root = std::fs::canonicalize(root_dir).map_err(|err| {
            FesError::new(
                archive_io_error_code(err.kind()),
                format!("cannot open archive root '{}': {err}", root_dir.display()),
            )
        })?;
        if !canon_root.is_dir() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("archive root '{}' is not a directory", canon_root.display()),
            ));
        }
        let manifest_path = select_manifest_path(&canon_root)?;
        let raw = read_contained_text_file(&canon_root, &manifest_path)?;
        let parsed = parse_manifest_tsv(&raw);
        Ok(Self {
            canon_root,
            manifest_path,
            entries: parsed.entries,
            by_hash: parsed.by_hash,
            invalid_by_hash: parsed.invalid_by_hash,
            captures: parsed.captures,
            manifest_errors: parsed.manifest_errors,
        })
    }

    pub fn root_dir(&self) -> &Path {
        &self.canon_root
    }

    pub fn manifest_path(&self) -> &Path {
        &self.manifest_path
    }

    pub fn entries(&self) -> &[ProvisoManifestEntry] {
        &self.entries
    }

    pub fn manifest_errors(&self) -> &[ManifestRowError] {
        &self.manifest_errors
    }

    pub fn capture_triple(&self, cap_id: &str) -> Option<&ProvisoCaptureTriple> {
        self.captures.get(cap_id)
    }

    pub fn capture_triples(&self) -> &BTreeMap<String, ProvisoCaptureTriple> {
        &self.captures
    }

    /// Resolves `sha256` (`<64-hex>` or `sha256:<64-hex>`) to a validated, non-symlink regular file
    /// contained inside the archive root. Returns `Ok(None)` when absent from the manifest.
    pub fn resolve_hash(&self, sha256: &str) -> Result<Option<ResolvedArchiveBlob>, FesError> {
        let hex = normalize_sha256_hex(sha256)?;
        if let Some(reason) = self.invalid_by_hash.get(&hex) {
            return Err(FesError::new(ErrorCode::OutsideKbRoot, reason.clone()));
        }
        let Some(&idx) = self.by_hash.get(&hex) else {
            return Ok(None);
        };
        let entry = &self.entries[idx];
        let safe_path = resolve_contained_archive_file(&self.canon_root, &entry.stored_name)?;
        Ok(Some(ResolvedArchiveBlob {
            sha256: hex,
            stored_name: entry.stored_name.clone(),
            path: safe_path,
            entry: entry.clone(),
        }))
    }

    /// Opens the resolved file with `O_NOFOLLOW` and verifies its live SHA-256 digest.
    pub fn verify_blob(&self, sha256: &str) -> Result<BlobVerification, FesError> {
        let hex = normalize_sha256_hex(sha256)?;
        if let Some(reason) = self.invalid_by_hash.get(&hex) {
            return Ok(blob_result(
                hex,
                None,
                None,
                None,
                BlobVerifyStatus::UnsafePath {
                    reason: reason.clone(),
                },
            ));
        }
        let Some(&idx) = self.by_hash.get(&hex) else {
            return Ok(blob_result(
                hex,
                None,
                None,
                None,
                BlobVerifyStatus::NotInManifest,
            ));
        };
        let entry = &self.entries[idx];
        Ok(verify_file_against_hash(
            &self.canon_root,
            &entry.stored_name,
            &hex,
            entry.size_bytes,
        ))
    }
}

/// Verifies a SHA-256 digest against a configured `cas_sha256` or `proviso_manifest` archive root.
pub fn verify_configured_archive_blob(
    root: &ConfiguredArchiveRoot,
    sha256: &str,
) -> Result<BlobVerification, FesError> {
    ensure_env_resolved(root)?;
    match root.kind {
        ArchiveRootKind::ProvisoManifest => {
            ProvisoManifestArchive::open(&root.root_dir)?.verify_blob(sha256)
        }
        ArchiveRootKind::CasSha256 => verify_cas_blob(&root.root_dir, sha256),
    }
}

/// Resolves a SHA-256 digest to a safe contained file path inside a configured archive root.
pub fn resolve_configured_archive_hash(
    root: &ConfiguredArchiveRoot,
    sha256: &str,
) -> Result<Option<PathBuf>, FesError> {
    ensure_env_resolved(root)?;
    match root.kind {
        ArchiveRootKind::ProvisoManifest => Ok(ProvisoManifestArchive::open(&root.root_dir)?
            .resolve_hash(sha256)?
            .map(|blob| blob.path)),
        ArchiveRootKind::CasSha256 => resolve_cas_hash(&root.root_dir, sha256),
    }
}

fn ensure_env_resolved(root: &ConfiguredArchiveRoot) -> Result<(), FesError> {
    if let Some(var) = &root.unset_env_var {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!(
                "archive root '{}' requires environment variable '{var}' which is not set",
                root.name
            ),
        ));
    }
    Ok(())
}

fn blob_result(
    sha256: String,
    stored_name: Option<String>,
    path: Option<PathBuf>,
    expected_size: Option<u64>,
    status: BlobVerifyStatus,
) -> BlobVerification {
    BlobVerification {
        sha256,
        stored_name,
        path,
        expected_size,
        actual_size: None,
        status,
    }
}

fn select_manifest_path(canon_root: &Path) -> Result<PathBuf, FesError> {
    let primary = canon_root.join(PROVISO_MANIFEST_FILENAME);
    if std::fs::symlink_metadata(&primary).is_ok() {
        return Ok(primary);
    }
    let legacy = canon_root.join(LEGACY_MANIFEST_FILENAME);
    if std::fs::symlink_metadata(&legacy).is_ok() {
        return Ok(legacy);
    }
    Err(FesError::new(
        ErrorCode::NotFound,
        format!(
            "archive root '{}' contains neither '{}' nor '{}'",
            canon_root.display(),
            PROVISO_MANIFEST_FILENAME,
            LEGACY_MANIFEST_FILENAME
        ),
    ))
}

fn archive_io_error_code(kind: ErrorKind) -> ErrorCode {
    if kind == ErrorKind::NotFound {
        ErrorCode::NotFound
    } else if kind == ErrorKind::PermissionDenied {
        ErrorCode::PermissionDenied
    } else {
        ErrorCode::IoError
    }
}

fn read_contained_text_file(canon_root: &Path, path: &Path) -> Result<String, FesError> {
    let meta = std::fs::symlink_metadata(path).map_err(|err| {
        FesError::new(
            archive_io_error_code(err.kind()),
            format!("failed reading manifest '{}': {err}", path.display()),
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!(
                "refusing non-regular or symlinked manifest '{}'",
                path.display()
            ),
        ));
    }
    let canon = std::fs::canonicalize(path).map_err(|_| {
        FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("manifest '{}' escapes archive root", path.display()),
        )
    })?;
    if !canon.starts_with(canon_root) {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!(
                "manifest '{}' resolves outside archive root",
                path.display()
            ),
        ));
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    apply_nofollow(&mut opts);
    let mut file = opts
        .open(path)
        .map_err(|err| map_nofollow_open_err(path, &err))?;
    let mut buf = String::new();
    file.read_to_string(&mut buf).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading manifest '{}': {err}", path.display()),
        )
    })?;
    Ok(buf)
}

fn map_nofollow_open_err(path: &Path, err: &std::io::Error) -> FesError {
    if is_symlink_loop_io_error(err) {
        FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("refusing symlinked path '{}'", path.display()),
        )
    } else {
        FesError::new(
            archive_io_error_code(err.kind()),
            format!("failed opening '{}': {err}", path.display()),
        )
    }
}

fn resolve_contained_archive_file(
    canon_root: &Path,
    stored_name: &str,
) -> Result<PathBuf, FesError> {
    validate_proviso_stored_name(stored_name)?;
    let candidate = canon_root.join(stored_name);
    let meta = std::fs::symlink_metadata(&candidate).map_err(|err| {
        FesError::new(
            archive_io_error_code(err.kind()),
            format!("archive blob '{stored_name}' not accessible: {err}"),
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("refusing symlinked or non-regular archive blob '{stored_name}'"),
        ));
    }
    let canon = std::fs::canonicalize(&candidate).map_err(|_| {
        FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("archive blob '{stored_name}' escapes archive root"),
        )
    })?;
    if !canon.starts_with(canon_root) {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("archive blob '{stored_name}' resolves outside archive root"),
        ));
    }
    Ok(canon)
}

fn open_and_hash_blob(
    safe_path: PathBuf,
    stored_name: Option<String>,
    expected_hex: String,
    expected_size: Option<u64>,
) -> BlobVerification {
    let mut opts = OpenOptions::new();
    opts.read(true);
    apply_nofollow(&mut opts);
    let file = match opts.open(&safe_path) {
        Ok(f) => f,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return blob_result(
                expected_hex,
                stored_name,
                None,
                expected_size,
                BlobVerifyStatus::MissingFile,
            );
        }
        Err(err) => {
            let reason = map_nofollow_open_err(&safe_path, &err).message;
            return blob_result(
                expected_hex,
                stored_name,
                Some(safe_path),
                expected_size,
                BlobVerifyStatus::UnsafePath { reason },
            );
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
                stored_name,
                path: Some(safe_path),
                expected_size,
                actual_size: Some(actual_size),
                status,
            }
        }
        Err(err) => blob_result(
            expected_hex,
            stored_name,
            Some(safe_path),
            expected_size,
            BlobVerifyStatus::UnsafePath {
                reason: format!("failed hashing archive blob: {err}"),
            },
        ),
    }
}

fn verify_file_against_hash(
    canon_root: &Path,
    stored_name: &str,
    expected_hex: &str,
    expected_size: Option<u64>,
) -> BlobVerification {
    let name_opt = Some(stored_name.to_owned());
    let safe_path = match resolve_contained_archive_file(canon_root, stored_name) {
        Ok(p) => p,
        Err(err) if err.code == ErrorCode::NotFound => {
            return blob_result(
                expected_hex.to_owned(),
                name_opt,
                None,
                expected_size,
                BlobVerifyStatus::MissingFile,
            );
        }
        Err(err) => {
            return blob_result(
                expected_hex.to_owned(),
                name_opt,
                None,
                expected_size,
                BlobVerifyStatus::UnsafePath {
                    reason: err.message,
                },
            );
        }
    };
    open_and_hash_blob(safe_path, name_opt, expected_hex.to_owned(), expected_size)
}

fn open_cas_root(root_dir: &Path) -> Result<PathBuf, FesError> {
    let canon_root = std::fs::canonicalize(root_dir).map_err(|err| {
        FesError::new(
            archive_io_error_code(err.kind()),
            format!(
                "cannot open cas archive root '{}': {err}",
                root_dir.display()
            ),
        )
    })?;
    if !canon_root.is_dir() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "cas archive root '{}' is not a directory",
                canon_root.display()
            ),
        ));
    }
    Ok(canon_root)
}

fn resolve_cas_in_root(canon_root: &Path, hex: &str) -> Result<Option<PathBuf>, FesError> {
    let flat = canon_root.join(hex);
    if std::fs::symlink_metadata(&flat).is_ok() {
        return verify_cas_candidate(canon_root, &flat).map(Some);
    }
    let shard_dir = canon_root.join(&hex[..2]);
    if let Ok(shard_meta) = std::fs::symlink_metadata(&shard_dir) {
        if shard_meta.file_type().is_symlink() {
            return Err(FesError::new(
                ErrorCode::OutsideKbRoot,
                format!(
                    "refusing symlinked CAS shard directory '{}'",
                    shard_dir.display()
                ),
            ));
        }
        let sharded = shard_dir.join(hex);
        if std::fs::symlink_metadata(&sharded).is_ok() {
            return verify_cas_candidate(canon_root, &sharded).map(Some);
        }
    }
    Ok(None)
}

fn resolve_cas_hash(root_dir: &Path, sha256: &str) -> Result<Option<PathBuf>, FesError> {
    let hex = normalize_sha256_hex(sha256)?;
    let canon_root = open_cas_root(root_dir)?;
    resolve_cas_in_root(&canon_root, &hex)
}

fn verify_cas_candidate(canon_root: &Path, candidate: &Path) -> Result<PathBuf, FesError> {
    let meta = std::fs::symlink_metadata(candidate)
        .map_err(|err| FesError::new(archive_io_error_code(err.kind()), err.to_string()))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!(
                "refusing symlinked or non-regular CAS blob '{}'",
                candidate.display()
            ),
        ));
    }
    let canon = std::fs::canonicalize(candidate)
        .map_err(|_| FesError::new(ErrorCode::OutsideKbRoot, "CAS blob escapes archive root"))?;
    if !canon.starts_with(canon_root) {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            "CAS blob resolves outside archive root",
        ));
    }
    Ok(canon)
}

fn verify_cas_blob(root_dir: &Path, sha256: &str) -> Result<BlobVerification, FesError> {
    let hex = normalize_sha256_hex(sha256)?;
    let canon_root = open_cas_root(root_dir)?;
    let path = match resolve_cas_in_root(&canon_root, &hex) {
        Ok(Some(p)) => p,
        Ok(None) => {
            return Ok(blob_result(
                hex,
                None,
                None,
                None,
                BlobVerifyStatus::MissingFile,
            ));
        }
        Err(err) if err.code == ErrorCode::NotFound => {
            return Ok(blob_result(
                hex,
                None,
                None,
                None,
                BlobVerifyStatus::MissingFile,
            ));
        }
        Err(err) => {
            return Ok(blob_result(
                hex,
                None,
                None,
                None,
                BlobVerifyStatus::UnsafePath {
                    reason: err.message,
                },
            ));
        }
    };
    let stored_name = path.file_name().and_then(|s| s.to_str()).map(str::to_owned);
    Ok(open_and_hash_blob(path, stored_name, hex, None))
}
