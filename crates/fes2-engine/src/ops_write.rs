use crate::fs_lock::{atomic_write_str, KbWriteLock};
use crate::library::{KbHandle, LibraryContext};
use crate::ops_read::{locate_entry, read_meta_with_status};
use crate::validate::{
    coerce_fields_for_type, prepare_new_entry, validate_entry_fields, validate_state_transition,
};
use chrono::Utc;
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    CreateRequest, DeleteRequest, EntryId, EpistemicState, ErrorCode, FesError, MetaAnchorTarget,
    MetaAppendRequest, MetaKind, MetaOutcome, MetaRecord, MoveRequest, PatchOp, PatchRequest,
    VerificationStatus, WriteOutcome,
};
use fes2_patch::{
    apply_patch_ops, compute_blake3_hex, compute_target_hash, create_entry_markdown,
    encode_meta_jsonl_line, parse_entry, parse_entry_lenient, render_unified_diff, NewEntrySpec,
};
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

static META_REC_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn exec_create(
    ctx: &LibraryContext,
    index: &mut SqliteIndex,
    req: &CreateRequest,
) -> Result<WriteOutcome, FesError> {
    let handle = ctx.resolve_kb(req.kb.as_deref())?;
    let _guard = KbWriteLock::acquire(handle)?;
    index.sync_kb(&handle.as_disk_source())?;

    let (eid, rel_path, prepared_fields) = prepare_new_entry(
        handle,
        index,
        &req.entry_type,
        req.id.as_deref(),
        &req.title,
        &req.fields,
    )?;

    let md = create_entry_markdown(&NewEntrySpec {
        id: eid.as_str(),
        title: &req.title,
        entry_type: &req.entry_type,
        summary: req.summary.as_deref(),
        tags: &req.tags,
        fields: &prepared_fields,
        body: &req.body,
    });
    let parsed = parse_entry(&md)?;
    validate_entry_fields(handle, &req.entry_type, &parsed.fields)?;

    let abs_path = handle.root_dir().join(&rel_path);
    if abs_path.exists() {
        return Err(FesError::new(
            ErrorCode::DuplicateId,
            format!("file '{rel_path}' already exists in KB '{}'", handle.name()),
        ));
    }

    let content_hash = compute_blake3_hex(md.as_bytes());
    let entry_ref = format!("{}:{eid}", handle.name());
    if req.dry_run {
        let diff = render_unified_diff(&rel_path, "", &md);
        return Ok(WriteOutcome {
            library: ctx.library_name.clone(),
            entry_ref,
            kb: handle.name().to_owned(),
            id: eid.to_string(),
            path: rel_path,
            content_hash,
            dry_run: true,
            changed: true,
            diff: Some(diff),
            epistemic_state: EpistemicState::Unverified,
        });
    }

    atomic_write_str(&abs_path, &md)?;
    index.sync_kb(&handle.as_disk_source())?;
    let ep = compute_epistemic_summary(index, handle.name(), eid.as_str())?;

    Ok(WriteOutcome {
        library: ctx.library_name.clone(),
        entry_ref,
        kb: handle.name().to_owned(),
        id: eid.to_string(),
        path: rel_path,
        content_hash,
        dry_run: false,
        changed: true,
        diff: None,
        epistemic_state: ep.state,
    })
}

pub fn exec_patch(
    ctx: &LibraryContext,
    index: &mut SqliteIndex,
    req: &PatchRequest,
) -> Result<WriteOutcome, FesError> {
    let (handle, clean_id, rel_path) = locate_entry(ctx, index, req.kb.as_deref(), &req.id)?;
    let _guard = KbWriteLock::acquire(handle)?;

    let abs_path = handle.root_dir().join(&rel_path);
    let current_raw = std::fs::read_to_string(&abs_path)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let current_hash = compute_blake3_hex(current_raw.as_bytes());

    if let Some(expected) = &req.expect_hash {
        if expected == "truncated" {
            return Err(FesError::new(
                ErrorCode::TruncatedReadWriteRefused,
                "write refused: expect_hash came from a truncated read",
            ));
        }
        if expected != &current_hash {
            return Err(FesError::new(
                ErrorCode::Conflict,
                format!("CAS conflict on '{clean_id}': expected {expected}, found {current_hash}"),
            )
            .with_retryable(true)
            .with_suggestion("Re-read the entry with 'fes2 get' and re-apply your patch."));
        }
    }

    let before_parsed = parse_entry_lenient(&current_raw, &clean_id)?;
    let before_type = before_parsed
        .fields
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("note");
    let coerced_ops = coerce_patch_ops(handle, before_type, &req.ops);
    let patched = apply_patch_ops(&current_raw, &coerced_ops)?;
    let entry_type = patched
        .parsed
        .fields
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("note");

    validate_entry_fields(handle, entry_type, &patched.parsed.fields)?;
    if let Some(tspec) = handle.schema().types.get(entry_type) {
        validate_state_transition(
            tspec,
            &before_parsed.fields,
            &patched.parsed.fields,
            req.reason.as_deref(),
        )?;
    }

    let new_hash = compute_blake3_hex(patched.content.as_bytes());
    let entry_ref = format!("{}:{clean_id}", handle.name());
    if req.dry_run {
        let diff = patched
            .changed
            .then(|| render_unified_diff(&rel_path, &current_raw, &patched.content));
        let sim_ep = simulate_dry_run_epistemic(handle, index, &clean_id, &patched.parsed)?;
        return Ok(WriteOutcome {
            library: ctx.library_name.clone(),
            entry_ref,
            kb: handle.name().to_owned(),
            id: clean_id,
            path: rel_path,
            content_hash: new_hash,
            dry_run: true,
            changed: patched.changed,
            diff,
            epistemic_state: sim_ep,
        });
    }

    if patched.changed {
        atomic_write_str(&abs_path, &patched.content)?;
        index.sync_kb(&handle.as_disk_source())?;
    }
    let ep = compute_epistemic_summary(index, handle.name(), &clean_id)?;

    Ok(WriteOutcome {
        library: ctx.library_name.clone(),
        entry_ref,
        kb: handle.name().to_owned(),
        id: clean_id,
        path: rel_path,
        content_hash: new_hash,
        dry_run: false,
        changed: patched.changed,
        diff: None,
        epistemic_state: ep.state,
    })
}

fn coerce_patch_ops(handle: &KbHandle, entry_type: &str, ops: &[PatchOp]) -> Vec<PatchOp> {
    let Some(tspec) = handle.schema().types.get(entry_type) else {
        return ops.to_vec();
    };
    ops.iter()
        .map(|op| match op {
            PatchOp::Set { field, value } => {
                let mut tmp = std::collections::BTreeMap::new();
                tmp.insert(field.clone(), value.clone());
                let mut coerced = coerce_fields_for_type(tspec, &tmp);
                PatchOp::Set {
                    field: field.clone(),
                    value: coerced.remove(field).unwrap_or_else(|| value.clone()),
                }
            }
            other @ (PatchOp::Append { .. }
            | PatchOp::Remove { .. }
            | PatchOp::Unset { .. }
            | PatchOp::ReplaceSection { .. }
            | PatchOp::AppendSection { .. }
            | PatchOp::ReplaceBlock { .. }) => other.clone(),
        })
        .collect()
}

fn simulate_dry_run_epistemic(
    handle: &KbHandle,
    index: &SqliteIndex,
    clean_id: &str,
    patched_doc: &fes2_patch::ParsedEntry,
) -> Result<EpistemicState, FesError> {
    if patched_doc
        .fields
        .get("status")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| {
            matches!(
                s.to_ascii_lowercase().as_str(),
                "refuted" | "retracted" | "rejected"
            )
        })
    {
        return Ok(EpistemicState::Refuted);
    }
    let eid = EntryId::parse_lenient(clean_id)?;
    let meta = read_meta_with_status(handle, &eid, patched_doc)?;
    if meta.iter().any(|m| {
        matches!(
            m.verification_status,
            Some(VerificationStatus::Stale { .. })
        )
    }) {
        return Ok(EpistemicState::Stale);
    }
    Ok(compute_epistemic_summary(index, handle.name(), clean_id)?.state)
}

pub fn exec_move(
    ctx: &LibraryContext,
    index: &mut SqliteIndex,
    req: &MoveRequest,
) -> Result<WriteOutcome, FesError> {
    let (handle, clean_id, old_rel) = locate_entry(ctx, index, req.kb.as_deref(), &req.id)?;
    let _guard = KbWriteLock::acquire(handle)?;
    let old_abs = handle.root_dir().join(&old_rel);
    let source_raw = std::fs::read_to_string(&old_abs)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let new_abs = validate_move_destination(handle, &clean_id, &source_raw, &req.new_rel_path)?;
    if new_abs.exists() {
        return Err(FesError::new(
            ErrorCode::DuplicateId,
            format!("destination '{}' already exists", req.new_rel_path),
        ));
    }
    if let Some(parent) = new_abs.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
        let canon_root = std::fs::canonicalize(handle.root_dir())
            .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
        let canon_parent = std::fs::canonicalize(parent)
            .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
        if !canon_parent.starts_with(&canon_root) {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "destination path resolves outside KB root",
            ));
        }
    }
    std::fs::rename(&old_abs, &new_abs)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let content_hash = compute_blake3_hex(source_raw.as_bytes());
    index.sync_kb(&handle.as_disk_source())?;
    let ep = compute_epistemic_summary(index, handle.name(), &clean_id)?;

    Ok(WriteOutcome {
        library: ctx.library_name.clone(),
        entry_ref: format!("{}:{clean_id}", handle.name()),
        kb: handle.name().to_owned(),
        id: clean_id,
        path: req.new_rel_path.replace('\\', "/"),
        content_hash,
        dry_run: false,
        changed: true,
        diff: None,
        epistemic_state: ep.state,
    })
}

fn validate_move_destination(
    handle: &KbHandle,
    clean_id: &str,
    source_raw: &str,
    raw_dest: &str,
) -> Result<std::path::PathBuf, FesError> {
    use std::path::{Component, Path};

    let rel_path = Path::new(raw_dest);
    if rel_path.is_absolute()
        || !raw_dest.ends_with(".md")
        || !rel_path
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "destination path must be a relative '.md' path inside the KB",
        ));
    }

    let canon_root = std::fs::canonicalize(handle.root_dir())
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let joined = handle.root_dir().join(rel_path);
    let mut existing_ancestor = joined.parent();
    while let Some(anc) = existing_ancestor {
        if anc.exists() {
            let canon_anc = std::fs::canonicalize(anc)
                .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
            if !canon_anc.starts_with(&canon_root) {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    "destination path escapes KB root via symlink",
                ));
            }
            break;
        }
        existing_ancestor = anc.parent();
    }

    if let Ok(parsed) = parse_entry_lenient(source_raw, clean_id) {
        let entry_type = parsed
            .fields
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("note");
        if let Some(tspec) = handle.schema().types.get(entry_type) {
            if tspec.enforce_path {
                if let Some(def_path) = &tspec.default_path {
                    let expected_prefix = def_path.split('{').next().unwrap_or("");
                    let normalized_dest = raw_dest.replace('\\', "/");
                    if !expected_prefix.is_empty() && !normalized_dest.starts_with(expected_prefix)
                    {
                        return Err(FesError::new(
                            ErrorCode::SchemaMismatch,
                            format!(
                                "cannot move '{clean_id}' (type '{entry_type}', enforce_path=true) outside '{expected_prefix}'"
                            ),
                        ));
                    }
                }
            }
        }
    }
    Ok(joined)
}

pub fn exec_delete(
    ctx: &LibraryContext,
    index: &mut SqliteIndex,
    req: &DeleteRequest,
) -> Result<WriteOutcome, FesError> {
    let (handle, clean_id, rel_path) = locate_entry(ctx, index, req.kb.as_deref(), &req.id)?;
    let _guard = KbWriteLock::acquire(handle)?;
    let abs_path = handle.root_dir().join(&rel_path);
    let raw = std::fs::read_to_string(&abs_path)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let current_hash = compute_blake3_hex(raw.as_bytes());
    if let Some(expected) = &req.expect_hash {
        if expected != &current_hash {
            return Err(FesError::new(
                ErrorCode::Conflict,
                format!(
                    "CAS conflict deleting '{clean_id}': expected {expected}, found {current_hash}"
                ),
            ));
        }
    }
    std::fs::remove_file(&abs_path)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let eid = EntryId::parse_lenient(&clean_id)?;
    let meta_path = handle
        .root_dir()
        .join(".kb")
        .join("meta")
        .join(eid.encoded_meta_filename());
    if meta_path.exists() {
        let _ = std::fs::remove_file(meta_path);
    }
    index.sync_kb(&handle.as_disk_source())?;
    Ok(WriteOutcome {
        library: ctx.library_name.clone(),
        entry_ref: format!("{}:{clean_id}", handle.name()),
        kb: handle.name().to_owned(),
        id: clean_id,
        path: rel_path,
        content_hash: current_hash,
        dry_run: false,
        changed: true,
        diff: None,
        epistemic_state: EpistemicState::Unverified,
    })
}

pub fn exec_meta_append(
    ctx: &LibraryContext,
    index: &mut SqliteIndex,
    req: &MetaAppendRequest,
) -> Result<MetaOutcome, FesError> {
    let (handle, clean_id, rel_path) = locate_entry(ctx, index, req.kb.as_deref(), &req.id)?;
    let _guard = KbWriteLock::acquire(handle)?;
    let raw = std::fs::read_to_string(handle.root_dir().join(&rel_path))
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let parsed = parse_entry_lenient(&raw, &clean_id)?;
    let eid = EntryId::parse_lenient(&clean_id)?;

    let parsed_target = MetaAnchorTarget::parse(&req.target)?;
    let value_hash = if req.kind == MetaKind::Verification {
        Some(compute_target_hash(
            &parsed,
            &parsed_target,
            req.quote.as_deref(),
        )?)
    } else if parsed_target != MetaAnchorTarget::Entry {
        compute_target_hash(&parsed, &parsed_target, req.quote.as_deref()).ok()
    } else {
        None
    };

    let now = Utc::now();
    let seq = META_REC_SEQ.fetch_add(1, Ordering::Relaxed);
    let rec_id = format!("m-{}-{seq}", now.timestamp_millis());
    let record = MetaRecord {
        id: rec_id,
        ts: now,
        author: req.author.clone(),
        kind: req.kind,
        target: parsed_target.to_compact_string(),
        quote: req.quote.clone(),
        value_hash,
        source_ref: req.source_ref.clone(),
        scope: req.scope.clone(),
        verdict: req.verdict.clone(),
        resolved: req.resolved,
        supersedes: None,
        data: std::collections::BTreeMap::new(),
        note: req.note.clone(),
    };

    let meta_dir = handle.root_dir().join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let meta_path = meta_dir.join(eid.encoded_meta_filename());
    let line = encode_meta_jsonl_line(&record)?;
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&meta_path)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    f.write_all(line.as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;

    index.sync_kb(&handle.as_disk_source())?;
    let all_records = crate::ops_read::read_meta_with_status(handle, &eid, &parsed)?;
    let epistemic = compute_epistemic_summary(index, handle.name(), &clean_id)?;

    Ok(MetaOutcome {
        library: ctx.library_name.clone(),
        kb: handle.name().to_owned(),
        id: clean_id,
        records: all_records,
        epistemic,
    })
}
