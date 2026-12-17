use crate::authz::ScopedLibrary;
use crate::fs_lock::{atomic_write_str, sync_dir, KbWriteLock};
use crate::library::KbHandle;
use crate::ops_delete_journal::{execute_durable_delete, reconcile_pending_deletes_locked};
use crate::ops_read::{locate_entry, read_meta_with_status};
use crate::ops_write_cas::{
    compute_changed_layers, compute_entry_hashes, verify_delete_cas, verify_move_cas,
    verify_patch_cas, EntryLayerHashes,
};
use crate::ops_write_paths::{
    archive_stale_meta_ledger, ensure_contained_parent_dir, resolve_contained_md_path,
    validate_move_destination,
};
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
    apply_patch_ops, create_entry_markdown, parse_entry, parse_entry_lenient, render_unified_diff,
    verify_untouched_frontmatter_keys, NewEntrySpec,
};

pub fn exec_create(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &CreateRequest,
) -> Result<WriteOutcome, FesError> {
    let handle = scoped.resolve_kb_for(req.kb.as_deref(), Capability::Write)?;
    let _guard = KbWriteLock::acquire(handle)?;
    reconcile_pending_deletes_locked(handle)?;
    index.sync_kb(&handle.as_disk_source())?;

    let canonical_type = handle
        .schema()
        .resolve_type_name(&req.entry_type)
        .unwrap_or(&req.entry_type);
    let (eid, rel_path, prepared_fields) = prepare_new_entry(
        handle,
        index,
        canonical_type,
        req.id.as_deref(),
        &req.title,
        &req.fields,
    )?;

    let md = create_entry_markdown(&NewEntrySpec {
        id: eid.as_str(),
        title: &req.title,
        entry_type: canonical_type,
        summary: req.summary.as_deref(),
        tags: &req.tags,
        fields: &prepared_fields,
        body: &req.body,
    });
    let parsed = parse_entry(&md)?;
    validate_entry_fields(handle, canonical_type, &parsed.fields)?;
    check_unique_while_open(handle, index, canonical_type, eid.as_str(), &parsed.fields)?;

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

    let hashes = compute_entry_hashes(&md);
    let entry_ref = format!("{}:{eid}", handle.name());
    let created_layers = vec!["frontmatter".to_owned(), "body".to_owned()];
    if req.dry_run {
        let diff = render_unified_diff(&rel_path, "", &md);
        return Ok(WriteOutcome {
            library: scoped.library_name().to_owned(),
            entry_ref,
            kb: handle.name().to_owned(),
            id: eid.to_string(),
            path: rel_path,
            content_hash: hashes.content_hash,
            frontmatter_hash: hashes.frontmatter_hash,
            body_hash: hashes.body_hash,
            changed_layers: created_layers,
            dry_run: true,
            changed: true,
            diff: Some(diff),
            epistemic_state: EpistemicState::Unverified,
        });
    }

    ensure_contained_parent_dir(handle, &abs_path, "create")?;
    let archived_meta = archive_stale_meta_ledger(handle, &eid)?;
    if let Err(err) = atomic_write_str(&abs_path, &md) {
        if let Some((orig_meta, archived_path)) = archived_meta {
            let _ = std::fs::rename(archived_path, orig_meta);
        }
        return Err(err);
    }
    index.sync_kb(&handle.as_disk_source())?;
    let scope = scoped.read_scope();
    let ep = compute_epistemic_summary(index, handle.name(), eid.as_str(), &scope)?;

    Ok(WriteOutcome {
        library: scoped.library_name().to_owned(),
        entry_ref,
        kb: handle.name().to_owned(),
        id: eid.to_string(),
        path: rel_path,
        content_hash: hashes.content_hash,
        frontmatter_hash: hashes.frontmatter_hash,
        body_hash: hashes.body_hash,
        changed_layers: created_layers,
        dry_run: false,
        changed: true,
        diff: None,
        epistemic_state: ep.state,
    })
}

pub(crate) struct LockedPatchTarget<'a> {
    pub handle: &'a KbHandle,
    pub clean_id: &'a str,
    pub rel_path: &'a str,
}

pub fn exec_patch(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &PatchRequest,
) -> Result<WriteOutcome, FesError> {
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Write)?;
    let guard = KbWriteLock::acquire(handle)?;
    exec_patch_locked(
        scoped,
        index,
        &LockedPatchTarget {
            handle,
            clean_id: &clean_id,
            rel_path: &rel_path,
        },
        req,
        &guard,
    )
}

pub(crate) fn exec_patch_locked(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    target: &LockedPatchTarget<'_>,
    req: &PatchRequest,
    _guard: &KbWriteLock,
) -> Result<WriteOutcome, FesError> {
    let handle = target.handle;
    let clean_id = target.clean_id;
    let rel_path = target.rel_path;
    reconcile_pending_deletes_locked(handle)?;

    let abs_path = resolve_contained_md_path(handle, rel_path, "patch")?;
    let current_raw = handle.read_entry_raw(rel_path)?;
    let before_hashes = compute_entry_hashes(&current_raw);
    verify_patch_cas(clean_id, &before_hashes, req)?;

    let before_parsed = parse_entry_lenient(&current_raw, clean_id)?;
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
            clean_id,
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
            clean_id,
            rel_path,
            abs_path: &abs_path,
            current_raw: &current_raw,
            before_hashes: &before_hashes,
            ops: &coerced_ops,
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
    before_hashes: &'a EntryLayerHashes,
    ops: &'a [PatchOp],
    dry_run: bool,
}

fn finalize_patch_outcome(
    ctx: &PatchFinalizeCtx<'_>,
    index: &mut SqliteIndex,
    patched: &fes2_patch::PatchedDocument,
) -> Result<WriteOutcome, FesError> {
    let after_hashes = compute_entry_hashes(&patched.content);
    let changed_layers = compute_changed_layers(ctx.before_hashes, &after_hashes);
    let entry_ref = format!("{}:{}", ctx.handle.name(), ctx.clean_id);
    if ctx.dry_run {
        let diff = patched
            .changed
            .then(|| render_unified_diff(ctx.rel_path, ctx.current_raw, &patched.content));
        let sim_ep = simulate_dry_run_epistemic(
            ctx.scoped,
            ctx.handle,
            index,
            ctx.clean_id,
            &patched.parsed,
        )?;
        return Ok(WriteOutcome {
            library: ctx.scoped.library_name().to_owned(),
            entry_ref,
            kb: ctx.handle.name().to_owned(),
            id: ctx.clean_id.to_owned(),
            path: ctx.rel_path.to_owned(),
            content_hash: after_hashes.content_hash,
            frontmatter_hash: after_hashes.frontmatter_hash,
            body_hash: after_hashes.body_hash,
            changed_layers,
            dry_run: true,
            changed: patched.changed,
            diff,
            epistemic_state: sim_ep,
        });
    }

    if patched.changed {
        // Post-merge semantic oracle: re-parse before & after documents and assert every
        // untouched frontmatter key compares semantically equal before touching disk.
        let before_strict = parse_entry(ctx.current_raw)?;
        let merged_parsed = parse_entry(&patched.content)?;
        verify_untouched_frontmatter_keys(&before_strict.fields, &merged_parsed.fields, ctx.ops)?;
        atomic_write_str(ctx.abs_path, &patched.content)?;
        index.sync_kb(&ctx.handle.as_disk_source())?;
    }
    let scope = ctx.scoped.read_scope();
    let ep = compute_epistemic_summary(index, ctx.handle.name(), ctx.clean_id, &scope)?;

    Ok(WriteOutcome {
        library: ctx.scoped.library_name().to_owned(),
        entry_ref,
        kb: ctx.handle.name().to_owned(),
        id: ctx.clean_id.to_owned(),
        path: ctx.rel_path.to_owned(),
        content_hash: after_hashes.content_hash,
        frontmatter_hash: after_hashes.frontmatter_hash,
        body_hash: after_hashes.body_hash,
        changed_layers,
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
    if let Some(tspec) = ctx.handle.schema().get_type_spec(ctx.entry_type) {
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
    before_val != Some(after_val) && tspec.is_status_settled(after_val)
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
            | PatchOp::ReplaceBlock { .. }
            | PatchOp::ReplaceBody { .. } => None,
        })
        .unwrap_or(before_type)
}

fn coerce_patch_ops(handle: &KbHandle, entry_type: &str, ops: &[PatchOp]) -> Vec<PatchOp> {
    let tspec_opt = handle.schema().get_type_spec(entry_type);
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
            | PatchOp::ReplaceBlock { .. }
            | PatchOp::ReplaceBody { .. }) => other.clone(),
        })
        .collect()
}

fn simulate_dry_run_epistemic(
    scoped: &ScopedLibrary<'_>,
    handle: &KbHandle,
    index: &SqliteIndex,
    clean_id: &str,
    patched_doc: &fes2_patch::ParsedEntry,
) -> Result<EpistemicState, FesError> {
    let scope = scoped.read_scope();
    let current = compute_epistemic_summary(index, handle.name(), clean_id, &scope)?;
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
    let policy = &handle.schema().epistemic;
    let known_kbs = scoped.all_library_kb_names();
    let meta = read_meta_with_status(handle, &eid, patched_doc, &known_kbs)?;
    if meta.iter().any(|m| {
        fes2_index::epistemic::is_promoting_verification_with_kbs(
            &m.record,
            policy,
            Some(&known_kbs),
        ) && matches!(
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
    reconcile_pending_deletes_locked(handle)?;
    let old_abs = resolve_contained_md_path(handle, &old_rel, "source")?;
    let source_raw = handle.read_entry_raw(&old_rel)?;
    let hashes = compute_entry_hashes(&source_raw);
    verify_move_cas(&clean_id, &hashes, req.expect_hash.as_deref(), req.force)?;
    let new_abs = validate_move_destination(handle, &clean_id, &source_raw, &req.new_rel_path)?;
    if std::fs::symlink_metadata(&new_abs).is_ok() {
        return Err(FesError::new(
            ErrorCode::DuplicateId,
            format!("destination '{}' already exists", req.new_rel_path),
        ));
    }
    let normalized_dest = req.new_rel_path.replace('\\', "/");
    if req.dry_run {
        let scope = scoped.read_scope();
        let ep = compute_epistemic_summary(index, handle.name(), &clean_id, &scope)?;
        let diff = format!("--- a/{old_rel}\n+++ b/{normalized_dest}\n");
        let changed = old_rel != normalized_dest;
        return Ok(WriteOutcome {
            library: scoped.library_name().to_owned(),
            entry_ref: format!("{}:{clean_id}", handle.name()),
            kb: handle.name().to_owned(),
            id: clean_id,
            path: normalized_dest,
            content_hash: hashes.content_hash,
            frontmatter_hash: hashes.frontmatter_hash,
            body_hash: hashes.body_hash,
            changed_layers: Vec::new(),
            dry_run: true,
            changed,
            diff: Some(diff),
            epistemic_state: ep.state,
        });
    }
    ensure_contained_parent_dir(handle, &new_abs, "destination")?;
    std::fs::rename(&old_abs, &new_abs)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    if let Some(new_parent) = new_abs.parent() {
        sync_dir(new_parent)?;
    }
    if let Some(old_parent) = old_abs.parent() {
        if Some(old_parent) != new_abs.parent() {
            sync_dir(old_parent)?;
        }
    }
    index.sync_kb(&handle.as_disk_source())?;
    let scope = scoped.read_scope();
    let ep = compute_epistemic_summary(index, handle.name(), &clean_id, &scope)?;

    Ok(WriteOutcome {
        library: scoped.library_name().to_owned(),
        entry_ref: format!("{}:{clean_id}", handle.name()),
        kb: handle.name().to_owned(),
        id: clean_id,
        path: normalized_dest,
        content_hash: hashes.content_hash,
        frontmatter_hash: hashes.frontmatter_hash,
        body_hash: hashes.body_hash,
        changed_layers: Vec::new(),
        dry_run: false,
        changed: true,
        diff: None,
        epistemic_state: ep.state,
    })
}

pub fn exec_delete(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &DeleteRequest,
) -> Result<WriteOutcome, FesError> {
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Admin)?;
    let _guard = KbWriteLock::acquire(handle)?;
    reconcile_pending_deletes_locked(handle)?;
    if req.purge_meta {
        crate::ops_meta::require_supported_meta_format_for_write(handle)?;
    }
    let raw = handle.read_entry_raw(&rel_path)?;
    let hashes = compute_entry_hashes(&raw);
    verify_delete_cas(&clean_id, &hashes, req.expect_hash.as_deref(), req.force)?;
    if req.dry_run {
        let scope = scoped.read_scope();
        let ep_state = compute_epistemic_summary(index, handle.name(), &clean_id, &scope)
            .map_or(EpistemicState::Unverified, |ep| ep.state);
        return Ok(WriteOutcome {
            library: scoped.library_name().to_owned(),
            entry_ref: format!("{}:{clean_id}", handle.name()),
            kb: handle.name().to_owned(),
            id: clean_id,
            path: rel_path.clone(),
            content_hash: hashes.content_hash,
            frontmatter_hash: hashes.frontmatter_hash,
            body_hash: hashes.body_hash,
            changed_layers: Vec::new(),
            dry_run: true,
            changed: true,
            diff: Some(render_unified_diff(&rel_path, &raw, "")),
            epistemic_state: ep_state,
        });
    }
    let tombstone =
        (!req.purge_meta && !handle.schema().has_unsupported_meta_format()).then(|| {
            let (now, rec_id) = crate::ops_meta::next_meta_record_id();
            let mut data = std::collections::BTreeMap::new();
            data.insert("event".to_owned(), serde_json::json!("deleted"));
            data.insert("tombstone".to_owned(), serde_json::json!(true));
            data.insert("deleted_path".to_owned(), serde_json::json!(&rel_path));
            data.insert(
                "deleted_hash".to_owned(),
                serde_json::json!(&hashes.content_hash),
            );
            let mut rec = fes2_model::MetaRecord::simple(
                rec_id,
                now,
                scoped.principal().actor.clone(),
                fes2_model::MetaKind::WorkLog,
                format!("Deleted entry '{clean_id}' (was '{rel_path}')"),
            );
            rec.verdict = Some("deleted".to_owned());
            rec.data = data;
            rec
        });
    execute_durable_delete(handle, &clean_id, &rel_path, req.purge_meta, tombstone)?;
    index.sync_kb(&handle.as_disk_source())?;
    Ok(WriteOutcome {
        library: scoped.library_name().to_owned(),
        entry_ref: format!("{}:{clean_id}", handle.name()),
        kb: handle.name().to_owned(),
        id: clean_id,
        path: rel_path,
        content_hash: hashes.content_hash,
        frontmatter_hash: hashes.frontmatter_hash,
        body_hash: hashes.body_hash,
        changed_layers: Vec::new(),
        dry_run: false,
        changed: true,
        diff: None,
        epistemic_state: EpistemicState::Unverified,
    })
}
