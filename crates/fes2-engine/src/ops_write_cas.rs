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

/// Verifies whole-file and disjoint-layer CAS preconditions for `PatchRequest`.
///
/// - `expect_hash` enforces whole-file match.
/// - `expect_body_hash` enforces body-layer match and refuses unguarded frontmatter mutations.
/// - `expect_frontmatter_hash` enforces frontmatter-layer match and refuses unguarded body mutations.
/// - Any CAS mismatch attaches structured `current_hash`, `current_body_hash`, and
///   `current_frontmatter_hash` metadata in `FesError` details for single-round-trip diffing.
pub(crate) fn verify_patch_cas(
    clean_id: &str,
    current: &EntryLayerHashes,
    req: &PatchRequest,
) -> Result<(), FesError> {
    for hash_opt in [
        req.expect_hash.as_deref(),
        req.expect_body_hash.as_deref(),
        req.expect_frontmatter_hash.as_deref(),
    ] {
        if hash_opt == Some("truncated") {
            return Err(FesError::new(
                ErrorCode::TruncatedReadWriteRefused,
                "write refused: expect_hash came from a truncated read",
            ));
        }
    }

    let touches = classify_patch_layers(&req.ops);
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

    if let Some(expected) = req.expect_hash.as_deref() {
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

pub(crate) fn verify_delete_cas(
    clean_id: &str,
    current: &EntryLayerHashes,
    expect_hash: Option<&str>,
) -> Result<(), FesError> {
    if let Some(expected) = expect_hash {
        if expected == "truncated" {
            return Err(FesError::new(
                ErrorCode::TruncatedReadWriteRefused,
                "write refused: expect_hash came from a truncated read",
            ));
        }
        if expected != current.content_hash {
            return Err(build_cas_conflict(
                format!(
                    "CAS conflict deleting '{clean_id}': expected {expected}, found {}",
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
