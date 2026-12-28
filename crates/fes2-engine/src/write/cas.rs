//! Hash checks before a write: the caller's expected hash of the whole file, the frontmatter or
//! the body must match the file on disk.
//!
//! A hash that came from a truncated read is refused. So is a body replacement that carries
//! no hash, unless it is forced.

use fes2_model::{ErrorCode, FesError, PatchOp, PatchRequest};
use fes2_patch::{compute_blake3_hex, compute_layer_hashes};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EntryLayerHashes {
    pub(crate) content_hash: String,
    pub(crate) frontmatter_hash: String,
    pub(crate) body_hash: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PatchLayerTouch {
    pub(crate) frontmatter: bool,
    pub(crate) body: bool,
}

pub(crate) fn compute_entry_hashes(raw: &str) -> EntryLayerHashes {
    let content_hash = compute_blake3_hex(raw.as_bytes());
    let (frontmatter_hash, body_hash) = compute_layer_hashes(raw);
    EntryLayerHashes {
        content_hash,
        frontmatter_hash,
        body_hash,
    }
}

pub(crate) fn compute_changed_layers(
    before: &EntryLayerHashes,
    after: &EntryLayerHashes,
) -> Vec<String> {
    let mut layers = Vec::new();
    if before.frontmatter_hash != after.frontmatter_hash {
        layers.push("frontmatter".to_owned());
    }
    if before.body_hash != after.body_hash {
        layers.push("body".to_owned());
    }
    layers
}

pub(crate) fn classify_patch_layers(ops: &[PatchOp]) -> PatchLayerTouch {
    let mut touch = PatchLayerTouch::default();
    for op in ops {
        match op {
            PatchOp::Set { .. }
            | PatchOp::Append { .. }
            | PatchOp::Remove { .. }
            | PatchOp::Unset { .. } => {
                touch.frontmatter = true;
            }
            PatchOp::ReplaceSection { .. }
            | PatchOp::AppendSection { .. }
            | PatchOp::ReplaceBlock { .. }
            | PatchOp::ReplaceBody { .. } => {
                touch.body = true;
            }
        }
    }
    touch
}

fn has_non_empty_hash(opt: Option<&str>) -> bool {
    opt.is_some_and(|s| !s.trim().is_empty())
}

fn destructive_patch_verb(ops: &[PatchOp]) -> Option<&'static str> {
    for op in ops {
        match op {
            PatchOp::ReplaceBody { .. } => return Some("replace-body"),
            PatchOp::ReplaceSection { .. } => return Some("replace-section"),
            PatchOp::Set { .. }
            | PatchOp::Append { .. }
            | PatchOp::Remove { .. }
            | PatchOp::Unset { .. }
            | PatchOp::AppendSection { .. }
            | PatchOp::ReplaceBlock { .. } => {}
        }
    }
    None
}

fn is_truncated_cas_token(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed == "truncated" || trimmed.starts_with("truncated:")
}

fn strip_truncated_cas_prefix(raw: &str) -> Option<&str> {
    raw.trim()
        .strip_prefix("truncated:")
        .map(str::trim)
        .filter(|rest| rest.starts_with("blake3:") && rest.len() > "blake3:".len())
}

#[derive(Clone, Copy)]
enum TruncatedRefusalKind<'a> {
    Patch,
    WholeEntry(&'a str),
}

fn truncated_read_write_refused_error(
    kb: &str,
    clean_id: &str,
    label: &str,
    kind: TruncatedRefusalKind<'_>,
) -> FesError {
    let entry_ref = format!("{kb}:{clean_id}");
    let suggestion = match kind {
        TruncatedRefusalKind::Patch => format!(
            "Re-read the full entry with 'fes get {entry_ref}' (without --max-lines) to obtain an untruncated content_hash/body_hash before mutating the body, or pass --expect-frontmatter-hash for frontmatter-only patches."
        ),
        TruncatedRefusalKind::WholeEntry(verb) => format!(
            "Re-read the full entry with 'fes get {entry_ref}' (without --max-lines) to obtain an untruncated content_hash before running '{verb}'."
        ),
    };
    FesError::new(
        ErrorCode::TruncatedReadWriteRefused,
        format!("write refused on '{entry_ref}': {label} came from a truncated read"),
    )
    .with_suggestion(suggestion)
}

fn validate_patch_cas_args(kb: &str, clean_id: &str, req: &PatchRequest) -> Result<(), FesError> {
    let touches = classify_patch_layers(&req.ops);
    for (label, hash_opt) in [
        ("expect_hash", req.expect_hash.as_deref()),
        ("expect_body_hash", req.expect_body_hash.as_deref()),
        (
            "expect_frontmatter_hash",
            req.expect_frontmatter_hash.as_deref(),
        ),
    ] {
        if let Some(raw) = hash_opt {
            if raw.trim().is_empty() {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("{label} must not be empty"),
                ));
            }
            if is_truncated_cas_token(raw) {
                let allow_fm_only_content_hash = label == "expect_hash"
                    && !touches.body
                    && strip_truncated_cas_prefix(raw).is_some();
                if !allow_fm_only_content_hash {
                    return Err(truncated_read_write_refused_error(
                        kb,
                        clean_id,
                        label,
                        TruncatedRefusalKind::Patch,
                    ));
                }
            }
        }
    }

    if let Some(verb) = destructive_patch_verb(&req.ops) {
        if !req.force
            && !has_non_empty_hash(req.expect_hash.as_deref())
            && !has_non_empty_hash(req.expect_body_hash.as_deref())
        {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "destructive patch '{verb}' on '{clean_id}' requires expect_hash \
                     (or expect_body_hash) CAS precondition"
                ),
            )
            .with_suggestion(format!(
                "Read the full entry with 'fes get {kb}:{clean_id}' (without --max-lines; or 'fes orient' when body_truncated is false) \
                 to obtain content_hash and pass --expect-hash <hash> (or --expect-body-hash <body_hash>), \
                 or pass --force on the CLI."
            )));
        }
    }

    if req.expect_body_hash.is_some()
        && touches.frontmatter
        && req.expect_frontmatter_hash.is_none()
        && req.expect_hash.is_none()
    {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "patch on '{clean_id}' mutates frontmatter with only expect_body_hash; \
                 provide expect_frontmatter_hash or expect_hash to guard frontmatter mutations"
            ),
        )
        .with_suggestion(
            "Pass --expect-frontmatter-hash (or --expect-hash) alongside --expect-body-hash when mutating both layers.",
        ));
    }
    if req.expect_frontmatter_hash.is_some()
        && touches.body
        && req.expect_body_hash.is_none()
        && req.expect_hash.is_none()
    {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "patch on '{clean_id}' mutates body with only expect_frontmatter_hash; \
                 provide expect_body_hash or expect_hash to guard body mutations"
            ),
        )
        .with_suggestion(
            "Pass --expect-body-hash (or --expect-hash) alongside --expect-frontmatter-hash when mutating both layers.",
        ));
    }
    Ok(())
}

/// Verifies whole-file and disjoint-layer CAS preconditions for `PatchRequest`.
///
/// - `expect_hash` enforces whole-file match.
/// - `expect_body_hash` enforces body-layer match and refuses unguarded frontmatter mutations.
/// - `expect_frontmatter_hash` enforces frontmatter-layer match and refuses unguarded body mutations.
/// - Destructive body verbs (`replace-body`, `replace-section`) require `expect_hash` or
///   `expect_body_hash` unless `force` is explicitly set (CLI only).
/// - Any CAS mismatch attaches structured `current_hash`, `current_body_hash`, and
///   `current_frontmatter_hash` metadata in `FesError` details for single-round-trip diffing.
pub(crate) fn verify_patch_cas(
    kb: &str,
    clean_id: &str,
    current: &EntryLayerHashes,
    req: &PatchRequest,
) -> Result<(), FesError> {
    validate_patch_cas_args(kb, clean_id, req)?;

    if let Some(expected_raw) = req.expect_hash.as_deref() {
        let expected = strip_truncated_cas_prefix(expected_raw).unwrap_or(expected_raw);
        if expected != current.content_hash {
            return Err(build_cas_conflict(
                format!(
                    "CAS conflict on '{clean_id}': expected {expected}, found {}",
                    current.content_hash
                ),
                current,
            ));
        }
    }
    if let Some(expected) = req.expect_body_hash.as_deref() {
        if expected != current.body_hash {
            return Err(build_cas_conflict(
                format!(
                    "CAS body conflict on '{clean_id}': expected {expected}, found {}",
                    current.body_hash
                ),
                current,
            ));
        }
    }
    if let Some(expected) = req.expect_frontmatter_hash.as_deref() {
        if expected != current.frontmatter_hash {
            return Err(build_cas_conflict(
                format!(
                    "CAS frontmatter conflict on '{clean_id}': expected {expected}, found {}",
                    current.frontmatter_hash
                ),
                current,
            ));
        }
    }
    Ok(())
}

pub(crate) fn verify_move_cas(
    kb: &str,
    clean_id: &str,
    current: &EntryLayerHashes,
    expect_hash: Option<&str>,
    force: bool,
) -> Result<(), FesError> {
    verify_destructive_whole_file_cas("move", kb, clean_id, current, expect_hash, force)
}

pub(crate) fn verify_delete_cas(
    kb: &str,
    clean_id: &str,
    current: &EntryLayerHashes,
    expect_hash: Option<&str>,
    force: bool,
) -> Result<(), FesError> {
    verify_destructive_whole_file_cas("delete", kb, clean_id, current, expect_hash, force)
}

fn verify_destructive_whole_file_cas(
    verb: &str,
    kb: &str,
    clean_id: &str,
    current: &EntryLayerHashes,
    expect_hash: Option<&str>,
    force: bool,
) -> Result<(), FesError> {
    if let Some(raw) = expect_hash {
        if raw.trim().is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "expect_hash must not be empty",
            ));
        }
    }
    if !force && !has_non_empty_hash(expect_hash) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "destructive op '{verb}' on '{clean_id}' requires expect_hash CAS precondition"
            ),
        )
        .with_suggestion(format!(
            "Read the full entry with 'fes get {kb}:{clean_id}' (without --max-lines; or 'fes orient' when body_truncated is false) \
             to obtain content_hash and pass --expect-hash <hash> (or --force on the CLI)."
        )));
    }
    if let Some(expected) = expect_hash {
        if is_truncated_cas_token(expected) {
            return Err(truncated_read_write_refused_error(
                kb,
                clean_id,
                "expect_hash",
                TruncatedRefusalKind::WholeEntry(verb),
            ));
        }
        if expected != current.content_hash {
            return Err(build_cas_conflict(
                format!(
                    "CAS conflict on {verb} '{clean_id}': expected {expected}, found {}",
                    current.content_hash
                ),
                current,
            ));
        }
    }
    Ok(())
}

fn build_cas_conflict(message: String, current: &EntryLayerHashes) -> FesError {
    FesError::new(ErrorCode::Conflict, message)
        .with_retryable(true)
        .with_suggestion("Re-read the entry with 'fes2 get' and re-apply your patch.")
        .with_conflict_hashes(
            &current.content_hash,
            &current.body_hash,
            &current.frontmatter_hash,
        )
}
