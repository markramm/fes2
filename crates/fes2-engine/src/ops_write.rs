use crate::library::{KbHandle, LibraryContext};
use crate::ops_read::{locate_entry, read_meta_with_status};
use crate::validate::{
    coerce_fields_for_type, prepare_new_entry, validate_entry_fields, validate_state_transition,
};
use chrono::Utc;
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    render_init_kb_yaml, CreateRequest, DeleteRequest, EntryId, EpistemicState, ErrorCode,
    FeedbackOutcome, FeedbackRequest, FesError, InitOutcome, InitRequest, KbSchema,
    MetaAnchorTarget, MetaAppendRequest, MetaKind, MetaOutcome, MetaRecord, MoveRequest, PatchOp,
    PatchRequest, VerificationStatus, WriteOutcome,
};
use fes2_patch::{
    apply_patch_ops, compute_blake3_hex, compute_target_hash, create_entry_markdown,
    encode_meta_jsonl_line, parse_entry, render_unified_diff, NewEntrySpec,
};
use fs2::FileExt;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;

struct KbWriteLock {
    file: File,
}

impl KbWriteLock {
    fn acquire(handle: &KbHandle) -> Result<Self, FesError> {
        let kb_meta_dir = handle.root_dir().join(".kb");
        std::fs::create_dir_all(&kb_meta_dir).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed creating '{}': {e}", kb_meta_dir.display()),
            )
        })?;
        let lock_path = kb_meta_dir.join(".write.lock");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed opening lockfile '{}': {e}", lock_path.display()),
                )
            })?;
        file.lock_exclusive().map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed acquiring KB write lock: {e}"),
            )
        })?;
        Ok(Self { file })
    }
}

impl Drop for KbWriteLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn atomic_write_str(dest: &Path, content: &str) -> Result<(), FesError> {
    let Some(parent) = dest.parent() else {
        return Err(FesError::new(
            ErrorCode::IoError,
            "invalid file destination",
        ));
    };
    std::fs::create_dir_all(parent).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed creating directory '{}': {e}", parent.display()),
        )
    })?;
    let fname = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("entry.md");
    let tmp_path = parent.join(format!(".{fname}.fes2-tmp-{}", std::process::id()));
    {
        let mut tmp_file = File::create(&tmp_path).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed creating temp file '{}': {e}", tmp_path.display()),
            )
        })?;
        tmp_file
            .write_all(content.as_bytes())
            .and_then(|()| tmp_file.sync_all())
            .map_err(|e| {
                FesError::new(ErrorCode::IoError, format!("failed writing temp file: {e}"))
            })?;
    }
    std::fs::rename(&tmp_path, dest).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        FesError::new(
            ErrorCode::IoError,
            format!("failed renaming temp file into '{}': {e}", dest.display()),
        )
    })
}

pub fn exec_init(req: &InitRequest) -> Result<InitOutcome, FesError> {
    std::fs::create_dir_all(&req.dir).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed creating '{}': {e}", req.dir.display()),
        )
    })?;
    let kb_yaml_path = req.dir.join("kb.yaml");
    if kb_yaml_path.exists() {
        return Err(FesError::new(
            ErrorCode::DuplicateId,
            format!("'{}' already exists", kb_yaml_path.display()),
        ));
    }
    let inferred_name = req.name.clone().unwrap_or_else(|| {
        req.dir
            .file_name()
            .and_then(|n| n.to_str())
            .map(EntryId::slugify)
            .unwrap_or_else(|| "kb".to_owned())
    });
    let yaml = render_init_kb_yaml(&inferred_name, req.template);
    let schema = KbSchema::parse_yaml(&yaml)?;
    atomic_write_str(&kb_yaml_path, &yaml)?;
    std::fs::create_dir_all(req.dir.join(".kb").join("meta"))
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    Ok(InitOutcome {
        library: format!("local-{inferred_name}"),
        kb: inferred_name,
        path: kb_yaml_path.to_string_lossy().into_owned(),
        template: req.template,
        types: schema.types.keys().cloned().collect(),
    })
}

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

    let before_parsed = parse_entry(&current_raw)?;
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
            other => other.clone(),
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
    let eid = EntryId::parse(clean_id)?;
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
    if req.new_rel_path.contains("..") || !req.new_rel_path.ends_with(".md") {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "destination path must be a relative '.md' path inside the KB",
        ));
    }
    let old_abs = handle.root_dir().join(&old_rel);
    let new_abs = handle.root_dir().join(&req.new_rel_path);
    if new_abs.exists() {
        return Err(FesError::new(
            ErrorCode::DuplicateId,
            format!("destination '{}' already exists", req.new_rel_path),
        ));
    }
    if let Some(parent) = new_abs.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    }
    std::fs::rename(&old_abs, &new_abs)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let raw = std::fs::read_to_string(&new_abs)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let content_hash = compute_blake3_hex(raw.as_bytes());
    index.sync_kb(&handle.as_disk_source())?;
    let ep = compute_epistemic_summary(index, handle.name(), &clean_id)?;

    Ok(WriteOutcome {
        library: ctx.library_name.clone(),
        entry_ref: format!("{}:{clean_id}", handle.name()),
        kb: handle.name().to_owned(),
        id: clean_id,
        path: req.new_rel_path.clone(),
        content_hash,
        dry_run: false,
        changed: true,
        diff: None,
        epistemic_state: ep.state,
    })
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
    let eid = EntryId::parse(&clean_id)?;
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
    let parsed = parse_entry(&raw)?;
    let eid = EntryId::parse(&clean_id)?;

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
    let rec_id = format!("m-{}", now.timestamp_millis());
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

pub fn exec_feedback(req: &FeedbackRequest) -> Result<FeedbackOutcome, FesError> {
    std::fs::create_dir_all(&req.dir)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let slug = EntryId::slugify(&req.slug);
    let date_prefix = Utc::now().format("%Y-%m-%d").to_string();
    let filename = format!("{date_prefix}-{slug}.md");
    let path = req.dir.join(&filename);
    let worked = req.worked_well.as_deref().unwrap_or("(none recorded)");
    let md = format!(
        "---\ndate: \"{date_prefix}\"\nslug: {slug}\npersona: {}\n---\n\n# Usability Feedback: {slug}\n\n## Command / Task Context\n\n{}\n\n## Friction Observed\n\n{}\n\n## What Worked Well\n\n{worked}\n",
        req.persona, req.command_context, req.friction
    );
    atomic_write_str(&path, &md)?;
    Ok(FeedbackOutcome {
        path: path.to_string_lossy().into_owned(),
        slug,
    })
}
