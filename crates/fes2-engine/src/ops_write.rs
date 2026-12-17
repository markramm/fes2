use crate::authz::ScopedLibrary;
use crate::fs_lock::{atomic_write_str, KbWriteLock};
use crate::library::KbHandle;
use crate::ops_read::{locate_entry, read_meta_with_status};
use crate::validate::{
    coerce_fields_for_type, prepare_new_entry, validate_entry_fields, validate_patch_fields,
    validate_state_transition, PatchValidationInput,
};
use crate::validate_state_rules::check_unique_while_open;
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    Capability, CreateRequest, DeleteRequest, EntryId, EpistemicState, ErrorCode, FesError,
    MoveRequest, PatchOp, PatchRequest, VerificationStatus, WriteOutcome,
};
use fes2_patch::{
    apply_patch_ops, compute_blake3_hex, create_entry_markdown, parse_entry, parse_entry_lenient,
    render_unified_diff, NewEntrySpec,
};

pub fn exec_create(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &CreateRequest,
) -> Result<WriteOutcome, FesError> {
    let handle = scoped.resolve_kb_for(req.kb.as_deref(), Capability::Write)?;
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
    check_unique_while_open(handle, index, &req.entry_type, eid.as_str(), &parsed.fields)?;

    if index.entry_exists(handle.name(), eid.as_str()) {
        return Err(FesError::new(
            ErrorCode::DuplicateId,
            format!("entry '{}' already exists in KB '{}'", eid, handle.name()),
        ));
    }

    let abs_path = resolve_contained_md_path(handle, &rel_path, "create")?;
    if std::fs::symlink_metadata(&abs_path).is_ok() {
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
            library: scoped.library_name().to_owned(),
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

    ensure_contained_parent_dir(handle, &abs_path, "create")?;
    atomic_write_str(&abs_path, &md)?;
    index.sync_kb(&handle.as_disk_source())?;
    let ep = compute_epistemic_summary(index, handle.name(), eid.as_str())?;

    Ok(WriteOutcome {
        library: scoped.library_name().to_owned(),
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
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &PatchRequest,
) -> Result<WriteOutcome, FesError> {
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Write)?;
    let _guard = KbWriteLock::acquire(handle)?;

    let abs_path = resolve_contained_md_path(handle, &rel_path, "patch")?;
    let current_raw = handle.read_entry_raw(&rel_path)?;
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
    let target_type = resolve_patch_target_type(before_type, &req.ops);
    let coerced_ops = coerce_patch_ops(handle, target_type, &req.ops);
    let patched = apply_patch_ops(&current_raw, &coerced_ops)?;
    let entry_type = patched
        .parsed
        .fields
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("note");

    validate_patch_fields(&PatchValidationInput {
        handle,
        before_type,
        entry_type,
        before_fields: &before_parsed.fields,
        after_fields: &patched.parsed.fields,
        ops: &coerced_ops,
    })?;
    enforce_patch_state_and_dedupe(
        &PatchStateCtx {
            scoped,
            handle,
            entry_type,
            clean_id: &clean_id,
            reason: req.reason.as_deref(),
        },
        index,
        &before_parsed.fields,
        &patched.parsed.fields,
    )?;

    finalize_patch_outcome(
        &PatchFinalizeCtx {
            scoped,
            handle,
            clean_id: &clean_id,
            rel_path: &rel_path,
            abs_path: &abs_path,
            current_raw: &current_raw,
            dry_run: req.dry_run,
        },
        index,
        &patched,
    )
}

struct PatchFinalizeCtx<'a> {
    scoped: &'a ScopedLibrary<'a>,
    handle: &'a KbHandle,
    clean_id: &'a str,
    rel_path: &'a str,
    abs_path: &'a std::path::Path,
    current_raw: &'a str,
    dry_run: bool,
}

fn finalize_patch_outcome(
    ctx: &PatchFinalizeCtx<'_>,
    index: &mut SqliteIndex,
    patched: &fes2_patch::PatchedDocument,
) -> Result<WriteOutcome, FesError> {
    let new_hash = compute_blake3_hex(patched.content.as_bytes());
    let entry_ref = format!("{}:{}", ctx.handle.name(), ctx.clean_id);
    if ctx.dry_run {
        let diff = patched
            .changed
            .then(|| render_unified_diff(ctx.rel_path, ctx.current_raw, &patched.content));
        let sim_ep = simulate_dry_run_epistemic(ctx.handle, index, ctx.clean_id, &patched.parsed)?;
        return Ok(WriteOutcome {
            library: ctx.scoped.library_name().to_owned(),
            entry_ref,
            kb: ctx.handle.name().to_owned(),
            id: ctx.clean_id.to_owned(),
            path: ctx.rel_path.to_owned(),
            content_hash: new_hash,
            dry_run: true,
            changed: patched.changed,
            diff,
            epistemic_state: sim_ep,
        });
    }

    if patched.changed {
        atomic_write_str(ctx.abs_path, &patched.content)?;
        index.sync_kb(&ctx.handle.as_disk_source())?;
    }
    let ep = compute_epistemic_summary(index, ctx.handle.name(), ctx.clean_id)?;

    Ok(WriteOutcome {
        library: ctx.scoped.library_name().to_owned(),
        entry_ref,
        kb: ctx.handle.name().to_owned(),
        id: ctx.clean_id.to_owned(),
        path: ctx.rel_path.to_owned(),
        content_hash: new_hash,
        dry_run: false,
        changed: patched.changed,
        diff: None,
        epistemic_state: ep.state,
    })
}

struct PatchStateCtx<'a> {
    scoped: &'a ScopedLibrary<'a>,
    handle: &'a KbHandle,
    entry_type: &'a str,
    clean_id: &'a str,
    reason: Option<&'a str>,
}

fn enforce_patch_state_and_dedupe(
    ctx: &PatchStateCtx<'_>,
    index: &mut SqliteIndex,
    before_fields: &std::collections::BTreeMap<String, serde_json::Value>,
    after_fields: &std::collections::BTreeMap<String, serde_json::Value>,
) -> Result<(), FesError> {
    if let Some(tspec) = ctx.handle.schema().types.get(ctx.entry_type) {
        if transitions_into_settled(tspec, before_fields, after_fields) {
            ctx.scoped
                .require_capability(ctx.handle.name(), Capability::TransitionApprove)?;
        }
        validate_state_transition(tspec, before_fields, after_fields, ctx.reason)?;
        if tspec.unique_while_open.is_some() {
            index.sync_kb(&ctx.handle.as_disk_source())?;
            check_unique_while_open(
                ctx.handle,
                index,
                ctx.entry_type,
                ctx.clean_id,
                after_fields,
            )?;
        }
    }
    Ok(())
}

fn transitions_into_settled(
    tspec: &fes2_model::TypeSpec,
    before: &std::collections::BTreeMap<String, serde_json::Value>,
    after: &std::collections::BTreeMap<String, serde_json::Value>,
) -> bool {
    let Some(sm) = &tspec.state_machine else {
        return false;
    };
    let before_val = before.get(&sm.field).and_then(serde_json::Value::as_str);
    let Some(after_val) = after.get(&sm.field).and_then(serde_json::Value::as_str) else {
        return false;
    };
    before_val != Some(after_val) && sm.settled.iter().any(|s| s == after_val)
}

fn resolve_patch_target_type<'a>(before_type: &'a str, ops: &'a [PatchOp]) -> &'a str {
    ops.iter()
        .rev()
        .find_map(|op| match op {
            PatchOp::Set { field, value } if field == "type" => value.as_str(),
            PatchOp::Set { .. }
            | PatchOp::Append { .. }
            | PatchOp::Remove { .. }
            | PatchOp::Unset { .. }
            | PatchOp::ReplaceSection { .. }
            | PatchOp::AppendSection { .. }
            | PatchOp::ReplaceBlock { .. } => None,
        })
        .unwrap_or(before_type)
}

fn coerce_patch_ops(handle: &KbHandle, entry_type: &str, ops: &[PatchOp]) -> Vec<PatchOp> {
    let tspec_opt = handle.schema().types.get(entry_type);
    ops.iter()
        .map(|op| match op {
            PatchOp::Set { field, value } => {
                let coerced_val = if let Some(tspec) = tspec_opt {
                    let mut tmp = std::collections::BTreeMap::new();
                    tmp.insert(field.clone(), value.clone());
                    let mut coerced = coerce_fields_for_type(tspec, &tmp);
                    coerced.remove(field).unwrap_or_else(|| value.clone())
                } else if matches!(field.as_str(), "tags" | "aliases")
                    && !value.is_array()
                    && !value.is_null()
                {
                    serde_json::Value::Array(vec![value.clone()])
                } else {
                    value.clone()
                };
                PatchOp::Set {
                    field: field.clone(),
                    value: coerced_val,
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
    let current = compute_epistemic_summary(index, handle.name(), clean_id)?;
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
    if current.open_challenges > 0 || !current.contradicted_by.is_empty() {
        return Ok(EpistemicState::Contested);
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
    Ok(current.state)
}

pub fn exec_move(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &MoveRequest,
) -> Result<WriteOutcome, FesError> {
    let (handle, clean_id, old_rel) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Write)?;
    let _guard = KbWriteLock::acquire(handle)?;
    let old_abs = handle.root_dir().join(&old_rel);
    let source_raw = handle.read_entry_raw(&old_rel)?;
    let new_abs = validate_move_destination(handle, &clean_id, &source_raw, &req.new_rel_path)?;
    if std::fs::symlink_metadata(&new_abs).is_ok() {
        return Err(FesError::new(
            ErrorCode::DuplicateId,
            format!("destination '{}' already exists", req.new_rel_path),
        ));
    }
    ensure_contained_parent_dir(handle, &new_abs, "destination")?;
    std::fs::rename(&old_abs, &new_abs)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let content_hash = compute_blake3_hex(source_raw.as_bytes());
    index.sync_kb(&handle.as_disk_source())?;
    let ep = compute_epistemic_summary(index, handle.name(), &clean_id)?;

    Ok(WriteOutcome {
        library: scoped.library_name().to_owned(),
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

fn resolve_contained_md_path(
    handle: &KbHandle,
    raw_rel: &str,
    label: &str,
) -> Result<std::path::PathBuf, FesError> {
    use std::path::{Component, Path};

    let has_drive = raw_rel.len() >= 2
        && raw_rel.as_bytes()[0].is_ascii_alphabetic()
        && raw_rel.as_bytes()[1] == b':';
    let rel_path = Path::new(raw_rel);
    if raw_rel.is_empty()
        || raw_rel.contains('\0')
        || raw_rel.contains('\\')
        || has_drive
        || rel_path.is_absolute()
        || !raw_rel.ends_with(".md")
        || raw_rel
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        || rel_path.components().next().is_none()
        || !rel_path
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("{label} path must be a relative '.md' path inside the KB"),
        ));
    }

    let canon_root = std::fs::canonicalize(handle.root_dir())
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let joined = handle.root_dir().join(rel_path);
    if let Ok(meta) = std::fs::symlink_metadata(&joined) {
        if meta.file_type().is_symlink() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("{label} path '{raw_rel}' escapes KB root via symlink"),
            ));
        }
    }
    let mut existing_ancestor = joined.parent();
    while let Some(anc) = existing_ancestor {
        if std::fs::symlink_metadata(anc).is_ok() {
            let canon_anc = std::fs::canonicalize(anc).map_err(|_| {
                FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("{label} path '{raw_rel}' escapes KB root via symlink"),
                )
            })?;
            if !canon_anc.starts_with(&canon_root) {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("{label} path '{raw_rel}' escapes KB root via symlink"),
                ));
            }
            break;
        }
        existing_ancestor = anc.parent();
    }
    Ok(joined)
}

fn ensure_contained_parent_dir(
    handle: &KbHandle,
    target_abs: &std::path::Path,
    label: &str,
) -> Result<(), FesError> {
    let Some(parent) = target_abs.parent() else {
        return Ok(());
    };
    std::fs::create_dir_all(parent)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let canon_root = std::fs::canonicalize(handle.root_dir())
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let canon_parent = std::fs::canonicalize(parent)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    if !canon_parent.starts_with(&canon_root) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("{label} path resolves outside KB root"),
        ));
    }
    Ok(())
}

fn validate_move_destination(
    handle: &KbHandle,
    clean_id: &str,
    source_raw: &str,
    raw_dest: &str,
) -> Result<std::path::PathBuf, FesError> {
    let joined = resolve_contained_md_path(handle, raw_dest, "destination")?;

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
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &DeleteRequest,
) -> Result<WriteOutcome, FesError> {
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Admin)?;
    let _guard = KbWriteLock::acquire(handle)?;
    let abs_path = handle.root_dir().join(&rel_path);
    let raw = handle.read_entry_raw(&rel_path)?;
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
    if req.dry_run {
        let ep_state = compute_epistemic_summary(index, handle.name(), &clean_id)
            .map_or(EpistemicState::Unverified, |ep| ep.state);
        return Ok(WriteOutcome {
            library: scoped.library_name().to_owned(),
            entry_ref: format!("{}:{clean_id}", handle.name()),
            kb: handle.name().to_owned(),
            id: clean_id,
            path: rel_path.clone(),
            content_hash: current_hash,
            dry_run: true,
            changed: true,
            diff: Some(render_unified_diff(&rel_path, &raw, "")),
            epistemic_state: ep_state,
        });
    }
    std::fs::remove_file(&abs_path)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let eid = EntryId::parse_lenient(&clean_id)?;
    let meta_path = handle
        .root_dir()
        .join(".kb")
        .join("meta")
        .join(eid.encoded_meta_filename());
    if req.purge_meta {
        if meta_path.symlink_metadata().is_ok() {
            std::fs::remove_file(&meta_path)
                .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
        }
    } else {
        let (now, rec_id) = crate::ops_meta::next_meta_record_id();
        let mut data = std::collections::BTreeMap::new();
        data.insert("event".to_owned(), serde_json::json!("deleted"));
        data.insert("tombstone".to_owned(), serde_json::json!(true));
        data.insert("deleted_path".to_owned(), serde_json::json!(&rel_path));
        data.insert("deleted_hash".to_owned(), serde_json::json!(&current_hash));
        let tombstone = fes2_model::MetaRecord {
            id: rec_id,
            ts: now,
            author: scoped.principal().actor.clone(),
            kind: fes2_model::MetaKind::WorkLog,
            target: "entry".to_owned(),
            quote: None,
            value_hash: None,
            source_ref: None,
            scope: None,
            verdict: Some("deleted".to_owned()),
            resolved: false,
            supersedes: None,
            data,
            note: format!("Deleted entry '{clean_id}' (was '{rel_path}')"),
        };
        crate::ops_meta::append_meta_record_line(handle, &eid, &tombstone)?;
    }
    index.sync_kb(&handle.as_disk_source())?;
    Ok(WriteOutcome {
        library: scoped.library_name().to_owned(),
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
