//! `fes meta inline` and `fes migrate --inline`: write the fields stored in `.kb/meta/` ledgers
//! back into entry frontmatter.
//!
//! This is the inverse of the extract that `fes migrate` does. Extract followed by inline gives
//! frontmatter that parses to the same YAML value as before. See ADR-0055.

use crate::authz::ScopedLibrary;
use crate::files::copy::copy_non_entry_files;
use crate::files::lock::KbWriteLock;
use crate::library::KbHandle;
use crate::meta::inline_ledger::{
    ledger_with, settle_values_already_back, settle_values_back, Change,
};
use crate::meta::require_supported_meta_format_for_write;
use crate::migrate::declared::{files_sharing_ledger, scan_duplicate_id_groups};
use crate::migrate::io::{
    copy_existing_meta_files, resolve_contained_dest_dir, write_library_toml_entries,
};
use crate::migrate::walk::{collect_markdown_files, diff_label};
use crate::migrate::DiscoveredKb;
use crate::read::locate_entry;
use crate::undo_log::UndoLog;
use crate::write::paths::{
    read_meta_file_bytes_safe, resolve_contained_md_path, resolve_meta_file_for_write,
};
use fes2_index::SqliteIndex;
use fes2_model::{
    compute_field_value_hash, live_meta_records, parse_meta_jsonl_bytes_tolerant,
    rebuild_meta_fields, Capability, EntryId, ErrorCode, FesError, KbSchema, MetaFieldDecl,
    MetaInlineOutcome, MetaInlineRequest, MetaRebuildDiagnostic, MetaRecord, MigrateOutcome,
    MigrateRequest, PatchOp,
};
use fes2_patch::{apply_patch_ops, parse_entry_lenient, render_unified_diff};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Result of inlining declared meta fields back into a single Markdown document.
pub struct InlineEntryResult {
    pub content: String,
    pub changed: bool,
    pub inlined_fields: Vec<String>,
    /// Records to append to the ledger, after `content` is written (ADR-0055 3.2, rules 2 and 4).
    pub ledger_records: Vec<MetaRecord>,
    /// Records that are stale or orphaned once `content` and `ledger_records` are written.
    pub stale_records: Vec<MetaRebuildDiagnostic>,
    pub orphaned_records: Vec<MetaRebuildDiagnostic>,
}

/// Pure core helper: rebuilds declared `meta_fields` from `records` and patches them back into
/// `raw_str` frontmatter byte-preservingly.
pub fn inline_entry_markdown(
    entry_id: &str,
    raw_str: &str,
    records: &[MetaRecord],
    declared: &[MetaFieldDecl],
) -> Result<InlineEntryResult, FesError> {
    let mut res = InlineEntryResult {
        content: raw_str.to_owned(),
        changed: false,
        inlined_fields: Vec::new(),
        ledger_records: Vec::new(),
        stale_records: Vec::new(),
        orphaned_records: Vec::new(),
    };
    if declared.is_empty() || records.is_empty() {
        return Ok(res);
    }
    let mut file = parse_entry_lenient(raw_str, entry_id)?.fields;
    let mut ledger = records.to_vec();
    let mut inlined_fields = BTreeSet::new();
    // A value written back can give a mapping the hash of another record, which then attaches. Each
    // pass but the last retires a record, so there are never more passes than records.
    for _ in 0..=records.len() {
        let already_back = settle_values_already_back(&file, &ledger, declared);
        ledger.extend(already_back);
        let mut base = file.clone();
        restore_mappings_removed_by_migrate(&mut base, &ledger, declared)?;
        let mut ops = Vec::new();
        for (field, val) in rebuild_meta_fields(&base, &ledger, declared).fields {
            if base.get(&field) != Some(&val) {
                inlined_fields.insert(field.clone());
                ops.push(PatchOp::Set { field, value: val });
            }
        }
        if ops.is_empty() {
            break;
        }
        let patched = apply_patch_ops(&res.content, &ops)?;
        res.changed |= patched.changed;
        res.content = patched.content;
        file = parse_entry_lenient(&res.content, entry_id)?.fields;
        let settled = settle_values_back(&base, &file, Change::Ahead, &ledger, declared);
        ledger.extend(settled);
    }
    res.inlined_fields = inlined_fields.into_iter().collect();
    let left = rebuild_meta_fields(&file, &ledger, declared);
    res.stale_records = left.stale_records;
    res.orphaned_records = left.orphaned_records;
    res.ledger_records = ledger.split_off(records.len());
    Ok(res)
}

/// The files of each entry id that more than one file has.
type SharedIds = BTreeMap<String, Vec<String>>;

/// Undoes `res` and returns a warning when another file has the same entry id. Both files read one
/// ledger, so marking its records for one file would take the values from the other.
fn leave_shared_entry_alone(
    res: &mut InlineEntryResult,
    raw: &str,
    shared: &SharedIds,
    (kb, eid, rel): (&str, &str, &str),
) -> Option<String> {
    if !res.changed && res.ledger_records.is_empty() {
        return None;
    }
    let others = files_sharing_ledger(shared, eid, rel)?;
    raw.clone_into(&mut res.content);
    res.changed = false;
    res.inlined_fields.clear();
    res.ledger_records.clear();
    Some(format!(
        "skipped '{kb}:{rel}': duplicate entry id '{eid}' shared with {others}; refusing to inline from a shared ledger"
    ))
}

fn markdown_files(handle: &KbHandle) -> Result<Vec<PathBuf>, FesError> {
    let root = handle.root_dir();
    let mut files = Vec::new();
    collect_markdown_files(root, root, &handle.schema().ignore_globs, &mut files)?;
    files.sort();
    Ok(files)
}

/// Adds an empty mapping for each one an earlier `fes migrate` removed after moving out every key.
/// Its records hold the hash of `{}`. Reads call them stale because the mapping is absent, but
/// inline must still be able to undo that move.
fn restore_mappings_removed_by_migrate(
    fields: &mut BTreeMap<String, Value>,
    records: &[MetaRecord],
    declared: &[MetaFieldDecl],
) -> Result<(), FesError> {
    let empty = Value::Object(Map::new());
    for decl in declared {
        let MetaFieldDecl::SubKey { field, .. } = decl else {
            continue;
        };
        let under_metadata = fields
            .get("metadata")
            .is_some_and(|m| m.get(field).is_some());
        if fields.contains_key(field) || under_metadata {
            continue;
        }
        let empty_hash = compute_field_value_hash(field, &empty)?;
        let removed = live_meta_records(records).iter().any(|r| {
            r.author == "fes-migrate"
                && r.target.strip_prefix("field:") == Some(field.as_str())
                && r.value_hash.as_deref() == Some(empty_hash.as_str())
        });
        if removed {
            fields.insert(field.clone(), empty.clone());
        }
    }
    Ok(())
}

/// Executes `Request::MetaInline` (`fes meta inline`) across a single entry, a KB, or the library.
pub fn exec_meta_inline(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &MetaInlineRequest,
) -> Result<MetaInlineOutcome, FesError> {
    let mut outcome = MetaInlineOutcome {
        library: scoped.library_name().to_owned(),
        dry_run: req.dry_run,
        ..MetaInlineOutcome::default()
    };

    if let Some(raw_id) = req.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let (handle, clean_id, rel_path) =
            locate_entry(scoped, index, req.kb.as_deref(), raw_id, Capability::Write)?;
        let _guard = (!req.dry_run)
            .then(|| KbWriteLock::acquire(handle))
            .transpose()?;
        require_supported_meta_format_for_write(handle)?;
        outcome.kbs_processed.push(handle.name().to_owned());
        let shared = scan_duplicate_id_groups(handle.root_dir(), &markdown_files(handle)?);
        let at = (clean_id.as_str(), rel_path.as_str());
        inline_single_entry(handle, at, &shared, req.dry_run, &mut outcome)?;
        if !req.dry_run && outcome.meta_records_written + outcome.entries_updated > 0 {
            index.sync_kb(&handle.as_disk_source())?;
        }
        return Ok(outcome);
    }

    let handles: Vec<&KbHandle> = match req.kb.as_deref() {
        Some(kb) => vec![scoped.resolve_kb_for(Some(kb), Capability::Write)?],
        None => scoped.authorized_handles(Capability::Write),
    };

    for handle in handles {
        if handle.schema().has_unsupported_meta_format() {
            if let Some(msg) = handle
                .schema()
                .unsupported_meta_format_warning(handle.name())
            {
                outcome.warnings.push(msg);
            }
            continue;
        }
        let _guard = (!req.dry_run)
            .then(|| KbWriteLock::acquire(handle))
            .transpose()?;
        outcome.kbs_processed.push(handle.name().to_owned());
        let md_files = markdown_files(handle)?;
        let shared = scan_duplicate_id_groups(handle.root_dir(), &md_files);
        let written_before = outcome.meta_records_written + outcome.entries_updated;
        for rel_pb in md_files {
            let rel_str = rel_pb.to_string_lossy().replace('\\', "/");
            let raw = handle.read_entry_raw(&rel_str)?;
            let fallback_id = fes2_model::EntryId::from_rel_path(&rel_str);
            let parsed = parse_entry_lenient(&raw, &fallback_id)?;
            let eid_str = parsed
                .fields
                .get("id")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&fallback_id)
                .to_owned();
            inline_single_entry(
                handle,
                (&eid_str, &rel_str),
                &shared,
                req.dry_run,
                &mut outcome,
            )?;
        }
        if !req.dry_run && outcome.meta_records_written + outcome.entries_updated > written_before {
            index.sync_kb(&handle.as_disk_source())?;
        }
    }
    Ok(outcome)
}

fn inline_single_entry(
    handle: &KbHandle,
    (clean_id, rel_path): (&str, &str),
    shared: &SharedIds,
    dry_run: bool,
    outcome: &mut MetaInlineOutcome,
) -> Result<(), FesError> {
    outcome.entries_scanned += 1;
    let raw = handle.read_entry_raw(rel_path)?;
    let parsed = parse_entry_lenient(&raw, clean_id)?;
    let entry_type = parsed
        .fields
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("note");
    let declared = handle.schema().effective_meta_fields(Some(entry_type));
    if declared.is_empty() {
        return Ok(());
    }
    let eid = EntryId::parse_lenient(clean_id)?;
    let ledger = handle.read_meta_ledger(&eid)?;
    if ledger.all_records.is_empty() && ledger.skipped_lines.is_empty() {
        return Ok(());
    }
    for skipped in ledger.skipped_lines {
        outcome.warnings.push(format!(
            "{}:{}: skipped malformed meta JSONL line {}: {}",
            handle.name(),
            clean_id,
            skipped.line_number,
            skipped.error
        ));
    }
    let mut res = inline_entry_markdown(clean_id, &raw, &ledger.active_records, &declared)?;
    let at = (handle.name(), clean_id, rel_path);
    if let Some(warning) = leave_shared_entry_alone(&mut res, &raw, shared, at) {
        outcome.warnings.push(warning);
        return Ok(());
    }
    outcome.stale_records.append(&mut res.stale_records);
    outcome.orphaned_records.append(&mut res.orphaned_records);
    outcome.meta_records_written += res.ledger_records.len();
    if res.changed {
        outcome.entries_updated += 1;
        for field in &res.inlined_fields {
            *outcome.inlined_fields.entry(field.clone()).or_insert(0) += 1;
        }
        if dry_run {
            outcome
                .diffs
                .push(render_unified_diff(rel_path, &raw, &res.content));
        }
    }
    if dry_run || (!res.changed && res.ledger_records.is_empty()) {
        return Ok(());
    }
    let mut undo = UndoLog::new();
    match write_inlined_entry(handle, &eid, rel_path, &res, &mut undo) {
        Ok(()) => {
            undo.commit();
            Ok(())
        }
        Err(err) => Err(undo.attach_rollback_to_error(err)),
    }
}

/// Writes the entry file first: if the run stops there, the next inline finds the values in the
/// file and marks their records. The other order could retire a value the file never got.
fn write_inlined_entry(
    handle: &KbHandle,
    eid: &EntryId,
    rel_path: &str,
    res: &InlineEntryResult,
    undo: &mut UndoLog,
) -> Result<(), FesError> {
    let ledger = if res.ledger_records.is_empty() {
        None
    } else {
        let path = resolve_meta_file_for_write(handle, eid)?;
        let raw = read_meta_file_bytes_safe(handle, eid)?.unwrap_or_default();
        Some((path, ledger_with(&raw, &res.ledger_records)?))
    };
    if res.changed {
        let abs = resolve_contained_md_path(handle, rel_path, "inline")?;
        undo.write_file_atomic(&abs, res.content.as_bytes())?;
    }
    if let Some((path, bytes)) = ledger {
        undo.write_file_atomic(&path, &bytes)?;
    }
    Ok(())
}

/// Executes `fes migrate --inline` on discovered KB directories (reusing `inline_entry_markdown`).
pub(crate) fn exec_migrate_inline(
    req: &MigrateRequest,
    kbs: &[DiscoveredKb],
    multi_kb: bool,
) -> Result<MigrateOutcome, FesError> {
    let mut outcome = MigrateOutcome {
        source: req.source.to_string_lossy().into_owned(),
        output_dir: req.out.as_ref().map(|p| p.to_string_lossy().into_owned()),
        dry_run: req.dry_run,
        in_place: req.in_place,
        ..MigrateOutcome::default()
    };

    let mut undo = UndoLog::new();
    let res = exec_migrate_inline_tracked(req, kbs, multi_kb, &mut outcome, &mut undo);
    match res {
        Ok(()) => {
            undo.commit();
            Ok(outcome)
        }
        Err(err) => Err(undo.attach_rollback_to_error(err)),
    }
}

fn exec_migrate_inline_tracked(
    req: &MigrateRequest,
    kbs: &[DiscoveredKb],
    multi_kb: bool,
    outcome: &mut MigrateOutcome,
    undo: &mut UndoLog,
) -> Result<(), FesError> {
    if !req.dry_run {
        if let Some(out_root) = &req.out {
            undo.create_dir_all_tracked(out_root)?;
        }
    }
    let mut written_kbs: Vec<(String, std::path::PathBuf)> = Vec::new();
    for kb in kbs {
        if inline_one_migrate_kb(req, kb, multi_kb, outcome, undo)? {
            written_kbs.push((kb.name.clone(), kb.rel_dir.clone()));
        }
    }

    if !req.dry_run && multi_kb {
        if let Some(out_root) = &req.out {
            let refs: Vec<(&str, &Path)> = written_kbs
                .iter()
                .map(|(n, p)| (n.as_str(), p.as_path()))
                .collect();
            write_library_toml_entries(&req.source, out_root, &refs, undo)?;
        }
    }
    Ok(())
}

fn inline_one_migrate_kb(
    req: &MigrateRequest,
    kb: &DiscoveredKb,
    multi_kb: bool,
    outcome: &mut MigrateOutcome,
    undo: &mut UndoLog,
) -> Result<bool, FesError> {
    let kb_yaml_path = kb.source_dir.join("kb.yaml");
    let schema = if kb_yaml_path.is_file() {
        let raw = std::fs::read_to_string(&kb_yaml_path).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed reading '{}': {e}", kb_yaml_path.display()),
            )
        })?;
        KbSchema::parse_yaml(&raw)?
    } else {
        KbSchema::schemaless(&kb.name)
    };
    if let Some(msg) = schema.unsupported_meta_format_warning(&kb.name) {
        outcome.warnings.push(msg);
        return Ok(false);
    }
    let dest_dir = match &req.out {
        Some(out_root) => resolve_contained_dest_dir(out_root, &kb.rel_dir, &kb.name)?,
        None => kb.source_dir.clone(),
    };
    let mut md_files = Vec::new();
    collect_markdown_files(
        &kb.source_dir,
        &kb.source_dir,
        &schema.ignore_globs,
        &mut md_files,
    )?;
    md_files.sort();
    if !req.dry_run && !req.in_place {
        undo.create_dir_all_tracked(&dest_dir)?;
        let canon = std::fs::canonicalize(&kb.source_dir).unwrap_or_else(|_| kb.source_dir.clone());
        copy_non_entry_files(
            &canon,
            &kb.source_dir,
            &dest_dir,
            &schema.ignore_globs,
            Some(undo),
        )?;
        copy_existing_meta_files(&kb.source_dir, &dest_dir, undo)?;
        if kb_yaml_path.is_file() {
            let raw_yaml = std::fs::read(&kb_yaml_path)
                .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
            undo.write_file_atomic(&dest_dir.join("kb.yaml"), &raw_yaml)?;
        }
    }
    let shared = scan_duplicate_id_groups(&kb.source_dir, &md_files);
    let mut kb_inlined: BTreeMap<String, usize> = BTreeMap::new();
    for rel_pb in md_files {
        inline_one_migrate_entry(
            req,
            kb,
            &schema,
            &dest_dir,
            (&rel_pb, multi_kb, &shared),
            (&mut kb_inlined, outcome, undo),
        )?;
    }
    if !kb_inlined.is_empty() {
        outcome
            .per_kb_moved_fields
            .insert(kb.name.clone(), kb_inlined);
    }
    outcome.kbs_migrated.push(kb.name.clone());
    Ok(true)
}

fn inline_one_migrate_entry(
    req: &MigrateRequest,
    kb: &DiscoveredKb,
    schema: &KbSchema,
    dest_dir: &Path,
    (rel_pb, multi_kb, shared): (&Path, bool, &SharedIds),
    (kb_inlined, outcome, undo): (
        &mut BTreeMap<String, usize>,
        &mut MigrateOutcome,
        &mut UndoLog,
    ),
) -> Result<(), FesError> {
    outcome.files_scanned += 1;
    let full = kb.source_dir.join(rel_pb);
    let raw = std::fs::read_to_string(&full).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {e}", full.display()),
        )
    })?;
    let rel_str = rel_pb.to_string_lossy().replace('\\', "/");
    let fallback_id = fes2_model::EntryId::from_rel_path(&rel_str);
    let parsed = parse_entry_lenient(&raw, &fallback_id)?;
    let eid_str = parsed
        .fields
        .get("id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&fallback_id)
        .to_owned();
    let entry_type = parsed
        .fields
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("note");
    let declared = schema.effective_meta_fields(Some(entry_type));
    let ledger = read_meta_ledger_for_dir(&kb.source_dir, &eid_str)?;
    for skipped in &ledger.skipped_lines {
        outcome.warnings.push(format!(
            "{}:{}: skipped malformed meta line {}: {}",
            kb.name, eid_str, skipped.line_number, skipped.error
        ));
    }
    let mut res = inline_entry_markdown(&eid_str, &raw, &ledger.active_records, &declared)?;
    let at = (kb.name.as_str(), eid_str.as_str(), rel_str.as_str());
    let skipped = leave_shared_entry_alone(&mut res, &raw, shared, at);
    outcome.warnings.extend(skipped);
    for st in res.stale_records {
        outcome.warnings.push(format!(
            "{}:{}: stale meta record '{}' on '{}': {}",
            kb.name, eid_str, st.record_id, st.field, st.reason
        ));
    }
    for orph in res.orphaned_records {
        outcome.warnings.push(format!(
            "{}:{}: orphaned meta record '{}' on '{}': {}",
            kb.name, eid_str, orph.record_id, orph.field, orph.reason
        ));
    }
    if res.changed {
        outcome.entries_migrated += 1;
        for field in res.inlined_fields {
            *outcome.moved_fields.entry(field.clone()).or_insert(0) += 1;
            *kb_inlined.entry(field).or_insert(0) += 1;
        }
        if req.dry_run {
            let label = diff_label(&kb.name, rel_pb, multi_kb);
            outcome
                .diffs
                .push(render_unified_diff(&label, &raw, &res.content));
        }
    }
    if !req.dry_run && (!req.in_place || res.changed) {
        undo.write_file_atomic(&dest_dir.join(rel_pb), res.content.as_bytes())?;
    }
    outcome.meta_records_written += res.ledger_records.len();
    if !req.dry_run && !res.ledger_records.is_empty() {
        let filename = EntryId::parse_lenient(&eid_str)?.encoded_meta_filename();
        let path = dest_dir.join(".kb").join("meta").join(filename);
        crate::write::paths::refuse_case_variant_record(&path)?;
        let ledger = std::fs::read(&path).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed reading '{}': {e}", path.display()),
            )
        })?;
        undo.write_file_atomic(&path, &ledger_with(&ledger, &res.ledger_records)?)?;
    }
    Ok(())
}

/// Reads the ledger of the entry `eid_str` in the KB at `kb_dir`; empty when there is none.
pub(crate) fn read_meta_ledger_for_dir(
    kb_dir: &Path,
    eid_str: &str,
) -> Result<fes2_model::ParsedMetaLedger, FesError> {
    let Ok(eid) = EntryId::parse_lenient(eid_str) else {
        return Ok(fes2_model::ParsedMetaLedger::default());
    };
    let meta_path = kb_dir
        .join(".kb")
        .join("meta")
        .join(eid.encoded_meta_filename());
    if fes2_index::stored_case_variant(&meta_path).is_some() {
        return Ok(fes2_model::ParsedMetaLedger::default());
    }
    match std::fs::read(&meta_path) {
        Ok(raw) => Ok(parse_meta_jsonl_bytes_tolerant(&raw)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok(fes2_model::ParsedMetaLedger::default())
        }
        Err(err) => Err(FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {err}", meta_path.display()),
        )),
    }
}
