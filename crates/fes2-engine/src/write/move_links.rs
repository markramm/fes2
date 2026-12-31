//! Plans and applies byte-span link rewrites across the moved entry, its KB, and writable sibling
//! KBs during `fes move`, with CAS verification, deterministic KB lock ordering, and clear
//! partial-failure reporting.

use crate::files::atomic::{atomic_write_str, sync_dir};
use crate::files::lock::KbWriteLock;
use crate::library::KbHandle;
use crate::write::move_locks::kb_folder;
use crate::write::move_warnings::{kb_file_exists, move_warnings};
use crate::write::paths::{ensure_contained_parent_dir, resolve_contained_md_path};
use crate::ScopedLibrary;
use fes2_index::SqliteIndex;
use fes2_model::{Capability, EntryId, ErrorCode, FesError, LinkRewriteRecord};
use fes2_patch::{
    compute_blake3_hex, parse_entry_lenient, render_unified_diff, rewrite_links_for_moved_entry,
    MoveLinkSpec,
};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub(crate) struct MoveTargetCtx<'a> {
    pub(crate) handle: &'a KbHandle,
    pub(crate) old_id: &'a str,
    pub(crate) old_rel: &'a str,
    pub(crate) new_rel: &'a str,
    pub(crate) old_abs: &'a Path,
    pub(crate) new_abs: &'a Path,
    pub(crate) source_raw: &'a str,
    pub(crate) source_cas_hash: &'a str,
}

pub(crate) struct PlannedFileRewrite {
    pub(crate) kb: String,
    pub(crate) rel_path: String,
    pub(crate) abs_path: PathBuf,
    pub(crate) cas_hash: String,
    pub(crate) before_raw: String,
    pub(crate) after_raw: String,
}

pub(crate) struct MoveRewritePlan {
    pub(crate) new_id: String,
    pub(crate) moved_content: String,
    pub(crate) moved_content_changed: bool,
    pub(crate) linking_rewrites: Vec<PlannedFileRewrite>,
    pub(crate) link_records: Vec<LinkRewriteRecord>,
    pub(crate) warnings: Vec<String>,
}

#[derive(Default)]
struct ScanAcc {
    writes: Vec<PlannedFileRewrite>,
    records: Vec<LinkRewriteRecord>,
    warnings: Vec<String>,
    /// Files already looked at. A KB can lie inside another, and then both list its files.
    seen: BTreeSet<PathBuf>,
}

/// Computes the entry's post-move ID: unchanged when frontmatter explicitly declares `id:`, or
/// derived from `new_rel_path` (ADR-0042) when the file has no frontmatter `id:`.
pub(crate) fn compute_post_move_id(source_raw: &str, old_id: &str, new_rel_path: &str) -> String {
    let has_explicit_id = parse_entry_lenient(source_raw, old_id)
        .ok()
        .is_some_and(|parsed| {
            parsed.key_spans.iter().any(|k| k.key == "id")
                && parsed
                    .fields
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
        });
    if has_explicit_id {
        old_id.to_owned()
    } else {
        EntryId::from_rel_path(new_rel_path)
    }
}

fn strip_md_ext(path: &str) -> &str {
    if let Some((stem, ext)) = path.rsplit_once('.') {
        if !stem.is_empty() && matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown") {
            return stem;
        }
    }
    path
}

/// Scans the moved file, all other entries in `target.handle`, and readable sibling KBs to build
/// the complete link-rewrite plan without mutating disk.
pub(crate) fn plan_move_link_rewrites(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    target: &MoveTargetCtx<'_>,
) -> Result<MoveRewritePlan, FesError> {
    let kb_name = target.handle.name();
    let new_id = compute_post_move_id(target.source_raw, target.old_id, target.new_rel);
    if !new_id.eq_ignore_ascii_case(target.old_id) {
        if let Some(existing) = index.entry_exists_case_insensitive(kb_name, &new_id)? {
            return Err(FesError::new(
                ErrorCode::DuplicateId,
                format!(
                    "moving '{}' to '{}' would change its id to '{}', which collides with existing entry '{}'",
                    target.old_id, target.new_rel, new_id, existing
                ),
            ));
        }
    }

    // The rewriter asks yes or no, so a failed lookup is kept here and ends the move below, before
    // anything is written.
    let unread: RefCell<Option<FesError>> = RefCell::new(None);
    let resolves_to_moved = |link: &str| {
        resolves_to_moved_file(index, target, link).unwrap_or_else(|err| {
            unread.borrow_mut().get_or_insert(err);
            false
        })
    };
    let file_exists = |rel: &str| kb_file_exists(target.handle, rel);
    let spec = MoveLinkSpec {
        moved_kb: kb_name,
        old_id: target.old_id,
        new_id: &new_id,
        old_rel_path: target.old_rel,
        new_rel_path: target.new_rel,
        link_by_id_only: new_path_is_not_a_link(index, kb_name, &new_id, target.new_rel)?,
        resolves_to_moved: &resolves_to_moved,
        file_exists: &file_exists,
    };

    let moved_res =
        rewrite_links_for_moved_entry(target.source_raw, kb_name, target.old_rel, true, &spec);
    let mut acc = ScanAcc::default();
    acc.seen
        .insert(kb_folder(target.handle).join(target.old_rel));
    for rw in &moved_res.rewrites {
        acc.records.push(LinkRewriteRecord {
            kb: kb_name.to_owned(),
            path: target.new_rel.to_owned(),
            line: rw.line,
            from: rw.from.clone(),
            to: rw.to.clone(),
        });
    }

    scan_kb_for_rewrites(target.handle, index, &spec, true, &mut acc)?;

    let cross_kb_relevant = target.old_id != new_id
        || !strip_md_ext(target.old_rel).eq_ignore_ascii_case(strip_md_ext(target.new_rel));
    if cross_kb_relevant {
        let is_writable =
            |kb: &KbHandle| !kb.is_read_only() && scoped.permits(kb.name(), Capability::Write);
        let mut siblings = scoped.authorized_handles(Capability::Read);
        // Of two names for one folder, use the one that can be written.
        siblings.sort_by_key(|kb| !is_writable(kb));
        let mut scanned = BTreeSet::from([kb_folder(target.handle)]);
        for sib in siblings {
            if !scanned.insert(kb_folder(sib)) {
                continue;
            }
            let writable = is_writable(sib);
            scan_kb_for_rewrites(sib, index, &spec, writable, &mut acc)?;
        }
    }

    if let Some(err) = unread.take() {
        return Err(err);
    }

    acc.warnings
        .extend(move_warnings(scoped, index, target, &new_id)?);

    acc.records.sort_by(|a, b| {
        (&a.kb, &a.path, a.line, &a.from, &a.to).cmp(&(&b.kb, &b.path, b.line, &b.from, &b.to))
    });

    Ok(MoveRewritePlan {
        new_id,
        moved_content: moved_res.content,
        moved_content_changed: moved_res.changed,
        linking_rewrites: acc.writes,
        link_records: acc.records,
        warnings: acc.warnings,
    })
}

/// Whether `link` resolves to the file being moved, and not to another file with the same id.
pub(crate) fn resolves_to_moved_file(
    index: &SqliteIndex,
    target: &MoveTargetCtx<'_>,
    link: &str,
) -> Result<bool, FesError> {
    let kb = target.handle.name();
    Ok(
        index.resolve_link_target(kb, link)?.as_deref() == Some(target.old_id)
            && index.entry_rel_path(kb, target.old_id)?.as_deref() == Some(target.old_rel),
    )
}

/// Whether `[[new path]]` would not find the moved entry: an entry id wins over a path, and some
/// characters end the link target.
fn new_path_is_not_a_link(
    index: &SqliteIndex,
    kb: &str,
    new_id: &str,
    new_rel: &str,
) -> Result<bool, FesError> {
    let stem = strip_md_ext(new_rel);
    Ok(stem != new_id
        && (stem.contains([':', '#', '^', '|', '[', ']', '`']) || index.entry_exists(kb, stem)?))
}

fn scan_kb_for_rewrites(
    kb: &KbHandle,
    index: &SqliteIndex,
    spec: &MoveLinkSpec<'_>,
    writable: bool,
    acc: &mut ScanAcc,
) -> Result<(), FesError> {
    warn_of_links_in_unindexed_files(kb, index, spec, acc)?;
    let folder = kb_folder(kb);
    for rel_path in index.list_entry_files(kb.name())? {
        if !acc.seen.insert(folder.join(&rel_path)) {
            continue;
        }
        let read = resolve_contained_md_path(kb, &rel_path, "linking entry")
            .and_then(|abs| Ok((abs, kb.read_entry_raw(&rel_path)?)));
        let (abs_path, raw) = match read {
            Ok(found) => found,
            Err(err) => {
                acc.warnings.push(unread_file_warning(kb, &rel_path, &err));
                continue;
            }
        };
        if kb.name() != spec.moved_kb && !raw.contains(spec.moved_kb) {
            continue;
        }
        let res = rewrite_links_for_moved_entry(&raw, kb.name(), &rel_path, false, spec);
        if !res.changed {
            continue;
        }
        if !writable {
            let details: Vec<String> = res
                .rewrites
                .iter()
                .map(|r| format!("L{}: {} -> {}", r.line, r.from, r.to))
                .collect();
            acc.warnings.push(format!(
                "skipped {} link rewrite(s) in read-only or non-writable KB '{}:{}' ({})",
                res.rewrites.len(),
                kb.name(),
                rel_path,
                details.join(", ")
            ));
            continue;
        }
        for rw in &res.rewrites {
            acc.records.push(LinkRewriteRecord {
                kb: kb.name().to_owned(),
                path: rel_path.clone(),
                line: rw.line,
                from: rw.from.clone(),
                to: rw.to.clone(),
            });
        }
        let cas_hash = compute_blake3_hex(raw.as_bytes());
        acc.writes.push(PlannedFileRewrite {
            kb: kb.name().to_owned(),
            rel_path,
            abs_path,
            cas_hash,
            before_raw: raw,
            after_raw: res.content,
        });
    }
    Ok(())
}

fn unread_file_warning(kb: &KbHandle, rel_path: &str, err: &FesError) -> String {
    format!(
        "could not read '{}:{rel_path}', so any links in it to the moved entry are unchanged: {}",
        kb.name(),
        err.message
    )
}

/// READMEs, and files that sync could not index (not UTF-8, or broken frontmatter), are left alone; the ones
/// that link to the moved entry are reported.
fn warn_of_links_in_unindexed_files(
    kb: &KbHandle,
    index: &SqliteIndex,
    spec: &MoveLinkSpec<'_>,
    acc: &mut ScanAcc,
) -> Result<(), FesError> {
    let mut unindexed = index.list_corrupt_files(kb.name())?;
    let readmes = fes2_index::readme_files(kb.root_dir(), kb.schema())?;
    unindexed.extend(readmes.into_iter().map(|(rel_path, _)| rel_path));
    let folder = kb_folder(kb);
    for rel_path in unindexed {
        if !acc.seen.insert(folder.join(&rel_path)) {
            continue;
        }
        let read = resolve_contained_md_path(kb, &rel_path, "linking file").and_then(|abs| {
            std::fs::read(abs).map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))
        });
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(err) => {
                acc.warnings.push(unread_file_warning(kb, &rel_path, &err));
                continue;
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        let found = rewrite_links_for_moved_entry(&text, kb.name(), &rel_path, false, spec);
        if found.changed {
            acc.warnings.push(format!(
                "left {} link(s) to the moved entry unchanged in '{}:{rel_path}', which is not indexed as an entry",
                found.rewrites.len(),
                kb.name()
            ));
        }
    }
    Ok(())
}

/// Renders the `--dry-run` diff covering the rename plus every rewritten file.
pub(crate) fn render_move_dry_run_diff(
    target: &MoveTargetCtx<'_>,
    plan: &MoveRewritePlan,
) -> String {
    let mut diff = format!("--- a/{}\n+++ b/{}\n", target.old_rel, target.new_rel);
    if plan.moved_content_changed {
        let label = format!("{} (outgoing links)", target.new_rel);
        diff.push_str(&render_unified_diff(
            &label,
            target.source_raw,
            &plan.moved_content,
        ));
    }
    for rw in &plan.linking_rewrites {
        let label = format!("{}:{}", rw.kb, rw.rel_path);
        diff.push_str(&render_unified_diff(&label, &rw.before_raw, &rw.after_raw));
    }
    diff
}

/// Applies the move and all planned link rewrites with per-file CAS checks. `_guards` are the locks
/// of every KB the plan changes.
/// If any step fails partway, syncs already-touched KBs and returns an error naming every file
/// already changed on disk.
pub(crate) fn apply_move_with_rewrites(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    target: &MoveTargetCtx<'_>,
    _guards: &[KbWriteLock],
    plan: &MoveRewritePlan,
) -> Result<(), FesError> {
    let kb_name = target.handle.name();

    for rw in &plan.linking_rewrites {
        verify_linking_file_cas(rw, &[])?;
    }

    let mut applied: Vec<String> = Vec::new();
    let mut touched_kbs: BTreeSet<String> = BTreeSet::new();

    ensure_contained_parent_dir(target.handle, target.new_abs, "destination")?;
    std::fs::rename(target.old_abs, target.new_abs)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    applied.push(format!(
        "{kb_name}:{} -> {}",
        target.old_rel, target.new_rel
    ));
    touched_kbs.insert(kb_name.to_owned());

    if let Some(new_parent) = target.new_abs.parent() {
        if let Err(err) = sync_dir(new_parent) {
            sync_touched_kbs(scoped, index, &touched_kbs);
            return Err(partial_move_error(
                &format!("{kb_name}:{}", target.new_rel),
                err,
                &applied,
            ));
        }
    }
    if let Some(old_parent) = target.old_abs.parent() {
        if Some(old_parent) != target.new_abs.parent() {
            if let Err(err) = sync_dir(old_parent) {
                sync_touched_kbs(scoped, index, &touched_kbs);
                return Err(partial_move_error(
                    &format!("{kb_name}:{}", target.old_rel),
                    err,
                    &applied,
                ));
            }
        }
    }

    if plan.moved_content_changed {
        if let Err(err) = atomic_write_str(target.new_abs, &plan.moved_content) {
            sync_touched_kbs(scoped, index, &touched_kbs);
            return Err(partial_move_error(
                &format!("{kb_name}:{}", target.new_rel),
                err,
                &applied,
            ));
        }
    }

    for rw in &plan.linking_rewrites {
        if let Err(err) = verify_linking_file_cas(rw, &applied)
            .and_then(|()| atomic_write_str(&rw.abs_path, &rw.after_raw))
        {
            sync_touched_kbs(scoped, index, &touched_kbs);
            return Err(partial_move_error(
                &format!("{}:{}", rw.kb, rw.rel_path),
                err,
                &applied,
            ));
        }
        applied.push(format!("{}:{}", rw.kb, rw.rel_path));
        touched_kbs.insert(rw.kb.clone());
    }

    for kb in &touched_kbs {
        if let Ok(h) = scoped.resolve_kb_for(Some(kb), Capability::Write) {
            if let Err(err) = index.sync_kb(&h.as_disk_source()) {
                return Err(partial_move_error(kb, err, &applied));
            }
        }
    }
    if plan.new_id != target.old_id {
        index.discard_held_found_change(kb_name, target.old_id);
    }
    Ok(())
}

fn verify_linking_file_cas(rw: &PlannedFileRewrite, applied: &[String]) -> Result<(), FesError> {
    let disk_raw = std::fs::read_to_string(&rw.abs_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}:{}': {e}", rw.kb, rw.rel_path),
        )
    })?;
    let actual = compute_blake3_hex(disk_raw.as_bytes());
    if actual != rw.cas_hash {
        let mut msg = format!(
            "linking file '{}:{}' changed concurrently (expected {}, found {})",
            rw.kb, rw.rel_path, rw.cas_hash, actual
        );
        if !applied.is_empty() {
            msg.push_str(&format!("; files already changed: {}", applied.join(", ")));
        }
        return Err(FesError::new(ErrorCode::Conflict, msg));
    }
    Ok(())
}

fn partial_move_error(failed_target: &str, err: FesError, applied: &[String]) -> FesError {
    let base = err.message;
    let msg = if base.contains("files already changed:") {
        base
    } else {
        format!(
            "move failed partway while rewriting '{failed_target}': {base}; files already changed: {}",
            applied.join(", ")
        )
    };
    FesError::new(err.code, msg)
}

fn sync_touched_kbs(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    touched: &BTreeSet<String>,
) {
    for kb_name in touched {
        if let Ok(h) = scoped.resolve_kb_for(Some(kb_name), Capability::Write) {
            let _ = index.sync_kb(&h.as_disk_source());
        }
    }
}
