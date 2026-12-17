use crate::library::discover_library;
use crate::ops_migrate::PreparedKb;
use crate::ops_migrate_pin::{diff_label, PreparedPinKb};
use crate::ops_migrate_types::collect_markdown_files;
use fes2_model::{
    EntryId, ErrorCode, FesError, MetaAnchorTarget, MetaKind, MigrateOutcome, MigrateRequest,
    QualifiedLinkDetail,
};
use fes2_patch::{
    compute_target_hash, parse_entry_lenient, qualify_bare_wikilinks, render_unified_diff,
    WikilinkResolution,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Default)]
struct KbEntryIndex {
    ids: BTreeSet<String>,
    rel_path_to_id: BTreeMap<String, String>,
}

impl KbEntryIndex {
    fn insert(&mut self, rel_path: &Path, entry_id: &str) {
        let rel_str = rel_path.to_string_lossy().replace('\\', "/");
        self.ids.insert(entry_id.to_owned());
        self.rel_path_to_id.insert(rel_str, entry_id.to_owned());
    }

    fn resolve(&self, raw_id: &str) -> Option<String> {
        let clean = raw_id.strip_suffix(".md").unwrap_or(raw_id).trim();
        if clean.is_empty() {
            return None;
        }
        if self.ids.contains(clean) {
            return Some(clean.to_owned());
        }
        let rel_with_md = format!("{clean}.md");
        if let Some(found_id) = self
            .rel_path_to_id
            .get(&rel_with_md)
            .or_else(|| self.rel_path_to_id.get(clean))
        {
            return Some(found_id.clone());
        }
        if let Some((_, base)) = clean.rsplit_once('/') {
            if self.ids.contains(base) {
                return Some(base.to_owned());
            }
            let slug = EntryId::slugify(base);
            if slug != base && self.ids.contains(&slug) {
                return Some(slug);
            }
        }
        None
    }
}

#[derive(Default)]
pub(crate) struct LibraryEntryCatalog {
    kbs: BTreeMap<String, KbEntryIndex>,
}

impl LibraryEntryCatalog {
    fn add_entry(&mut self, kb_name: &str, rel_path: &Path, entry_id: &str) {
        self.kbs
            .entry(kb_name.to_owned())
            .or_default()
            .insert(rel_path, entry_id);
    }

    fn extend_from_active_library(&mut self, source_root: &Path) {
        let Ok(lib_ctx) = discover_library(source_root, None) else {
            return;
        };
        for handle in lib_ctx.handles() {
            if self.kbs.contains_key(handle.name()) {
                continue;
            }
            let mut md_files = Vec::new();
            if collect_markdown_files(
                handle.root_dir(),
                handle.root_dir(),
                &handle.schema().ignore_globs,
                &mut md_files,
            )
            .is_err()
            {
                continue;
            }
            for rel_path in md_files {
                let abs = handle.root_dir().join(&rel_path);
                let Ok(raw) = std::fs::read_to_string(&abs) else {
                    continue;
                };
                let stem = rel_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("entry");
                let fallback_id = EntryId::slugify(stem);
                let Ok(parsed) = parse_entry_lenient(&raw, &fallback_id) else {
                    continue;
                };
                let id_str = parsed
                    .fields
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(&fallback_id);
                self.add_entry(handle.name(), &rel_path, id_str);
            }
        }
    }

    fn resolve_bare_target(&self, source_kb: &str, raw_target: &str) -> WikilinkResolution {
        if let Some(src) = self.kbs.get(source_kb) {
            if src.resolve(raw_target).is_some() {
                return WikilinkResolution::KeepInScope;
            }
        }
        let mut matches: Vec<(String, String)> = Vec::new();
        for (kb_name, idx) in &self.kbs {
            if kb_name == source_kb {
                continue;
            }
            if let Some(resolved_id) = idx.resolve(raw_target) {
                matches.push((kb_name.clone(), resolved_id));
            }
        }
        match matches.as_slice() {
            [] => WikilinkResolution::Missing,
            [(target_kb, target_id)] => WikilinkResolution::Qualify {
                target_kb: target_kb.clone(),
                target_id: target_id.clone(),
            },
            _ => WikilinkResolution::Ambiguous,
        }
    }
}

pub(crate) fn qualify_prepared_kbs(
    req: &MigrateRequest,
    prepared: &mut [PreparedKb],
    outcome: &mut MigrateOutcome,
) -> Result<(), FesError> {
    let mut catalog = LibraryEntryCatalog::default();
    for prep in prepared.iter() {
        for (rel_path, entry) in &prep.entries {
            catalog.add_entry(&prep.name, rel_path, &entry.id);
        }
    }
    catalog.extend_from_active_library(&req.source);

    for prep in prepared.iter_mut() {
        for (rel_path, entry) in &mut prep.entries {
            let text = std::str::from_utf8(&entry.cleaned_bytes).map_err(|e| {
                FesError::new(
                    ErrorCode::ValidationFailed,
                    format!("non-UTF-8 content in '{}': {e}", rel_path.display()),
                )
            })?;
            let rewritten = qualify_bare_wikilinks(text, |raw_target| {
                catalog.resolve_bare_target(&prep.name, raw_target)
            });
            record_qualification_metrics(
                &prep.name,
                rel_path,
                &rewritten.rewrites,
                rewritten.ambiguous_skipped,
                rewritten.missing_skipped,
                outcome,
            );
            if rewritten.changed {
                entry.cleaned_bytes = rewritten.content.into_bytes();
                refresh_verification_hashes(entry)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn qualify_and_finalize_pin_kbs(
    req: &MigrateRequest,
    multi_kb: bool,
    prepared: &mut [PreparedPinKb],
    outcome: &mut MigrateOutcome,
) -> Result<(), FesError> {
    let mut catalog = LibraryEntryCatalog::default();
    if req.qualify_cross_kb_links {
        for prep in prepared.iter() {
            for entry in &prep.entries {
                catalog.add_entry(&prep.name, &entry.rel_path, &entry.id);
            }
        }
        catalog.extend_from_active_library(&req.source);
    }

    for prep in prepared.iter_mut() {
        for entry in &mut prep.entries {
            if req.qualify_cross_kb_links {
                let text = std::str::from_utf8(&entry.current_bytes).map_err(|e| {
                    FesError::new(
                        ErrorCode::ValidationFailed,
                        format!("non-UTF-8 content in '{}': {e}", entry.rel_path.display()),
                    )
                })?;
                let rewritten = qualify_bare_wikilinks(text, |raw_target| {
                    catalog.resolve_bare_target(&prep.name, raw_target)
                });
                record_qualification_metrics(
                    &prep.name,
                    &entry.rel_path,
                    &rewritten.rewrites,
                    rewritten.ambiguous_skipped,
                    rewritten.missing_skipped,
                    outcome,
                );
                if rewritten.changed {
                    entry.current_bytes = rewritten.content.into_bytes();
                }
            }

            if entry.current_bytes != entry.raw {
                outcome.entries_migrated += 1;
                if req.dry_run {
                    let label = diff_label(&prep.name, &entry.rel_path, multi_kb);
                    let old_text = String::from_utf8_lossy(&entry.raw);
                    let new_text = String::from_utf8_lossy(&entry.current_bytes);
                    outcome
                        .diffs
                        .push(render_unified_diff(&label, &old_text, &new_text));
                }
                prep.changed_files
                    .push((entry.rel_path.clone(), entry.current_bytes.clone()));
            }
        }
    }
    Ok(())
}

fn record_qualification_metrics(
    kb_name: &str,
    rel_path: &Path,
    rewrites: &[fes2_patch::WikilinkRewrite],
    ambiguous_skipped: usize,
    missing_skipped: usize,
    outcome: &mut MigrateOutcome,
) {
    let rel_str = rel_path.to_string_lossy().replace('\\', "/");
    outcome.links_qualified += rewrites.len();
    outcome.links_ambiguous_skipped += ambiguous_skipped;
    outcome.links_missing_skipped += missing_skipped;
    for rw in rewrites {
        outcome.qualified_links.push(QualifiedLinkDetail {
            kb: kb_name.to_owned(),
            path: rel_str.clone(),
            line: rw.line,
            from: rw.from.clone(),
            to: rw.to.clone(),
        });
    }
}

fn refresh_verification_hashes(
    entry: &mut crate::ops_migrate_transform::TransformedEntry,
) -> Result<(), FesError> {
    if !entry
        .meta_records
        .iter()
        .any(|r| r.kind == MetaKind::Verification)
    {
        return Ok(());
    }
    let lossy = String::from_utf8_lossy(&entry.cleaned_bytes);
    let parsed = parse_entry_lenient(&lossy, &entry.id)?;
    for rec in entry
        .meta_records
        .iter_mut()
        .filter(|r| r.kind == MetaKind::Verification)
    {
        if let Ok(target) = MetaAnchorTarget::parse(&rec.target) {
            if let Ok(hash) = compute_target_hash(&parsed, &target, rec.quote.as_deref()) {
                rec.value_hash = Some(hash);
            }
        }
    }
    Ok(())
}
