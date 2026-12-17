use crate::library::{find_ancestor_file, load_from_library_toml};
use crate::library_cache::load_user_config;
use crate::ops_migrate::PreparedKb;
use crate::ops_migrate_pin::{diff_label, PreparedPinKb};
use crate::ops_migrate_types::{collect_markdown_files, load_kb_migrate_config};
use fes2_model::{
    EntryId, ErrorCode, FesError, MetaAnchorTarget, MetaKind, MetaRecord, MigrateOutcome,
    MigrateRequest, QualifiedLinkDetail,
};
use fes2_patch::{
    compute_target_hash, encode_meta_jsonl_line, parse_entry_lenient, parse_meta_jsonl,
    qualify_bare_wikilinks, render_unified_diff, WikilinkResolution,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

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

    fn contains_rel_path(&self, rel_path: &Path) -> bool {
        let rel_str = rel_path.to_string_lossy().replace('\\', "/");
        self.rel_path_to_id.contains_key(&rel_str)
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
    loaded_dirs: BTreeSet<PathBuf>,
}

impl LibraryEntryCatalog {
    fn canon_dir(dir: &Path) -> PathBuf {
        std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
    }

    fn record_dir(&mut self, dir: &Path) {
        self.loaded_dirs.insert(Self::canon_dir(dir));
    }

    fn has_dir(&self, dir: &Path) -> bool {
        self.loaded_dirs.contains(&Self::canon_dir(dir))
    }

    fn add_entry(&mut self, kb_name: &str, rel_path: &Path, entry_id: &str) {
        self.kbs
            .entry(kb_name.to_owned())
            .or_default()
            .insert(rel_path, entry_id);
    }

    fn populate_kb_entries_from_disk(
        &mut self,
        kb_name: &str,
        root_dir: &Path,
        ignore_globs: &[String],
        outcome: &mut MigrateOutcome,
    ) {
        let mut md_files = Vec::new();
        if let Err(err) = collect_markdown_files(root_dir, root_dir, ignore_globs, &mut md_files) {
            outcome.warnings.push(format!(
                "cross-KB link qualification failed scanning KB '{kb_name}': {}",
                err.message
            ));
            return;
        }
        for rel_path in md_files {
            if self
                .kbs
                .get(kb_name)
                .is_some_and(|idx| idx.contains_rel_path(&rel_path))
            {
                continue;
            }
            let abs = root_dir.join(&rel_path);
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
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&fallback_id);
            self.add_entry(kb_name, &rel_path, id_str);
        }
    }

    fn extend_from_active_library(
        &mut self,
        source_root: &Path,
        outcome: &mut MigrateOutcome,
    ) -> Result<(), FesError> {
        let canonical_cwd = Self::canon_dir(source_root);
        let Some(lib_toml_path) = find_ancestor_file(&canonical_cwd, ".fes2-library.toml") else {
            return Ok(());
        };
        let user_cfg = load_user_config()?;
        let lib_ctx = match load_from_library_toml(&lib_toml_path, &user_cfg, None) {
            Ok(ctx) => ctx,
            Err(err) if err.code == ErrorCode::LibraryTrustViolation => return Err(err),
            Err(err) if err.code == ErrorCode::SchemaMismatch => return Ok(()),
            Err(err) => {
                outcome.warnings.push(format!(
                    "cross-KB link qualification skipped active library '{}': {}",
                    lib_toml_path.display(),
                    err.message
                ));
                return Ok(());
            }
        };

        if !lib_ctx.unreadable_kbs().is_empty() {
            let names: Vec<String> = lib_ctx
                .unreadable_kbs()
                .iter()
                .map(|u| format!("{} ({})", u.kb, u.error_code.as_str()))
                .collect();
            outcome.warnings.push(format!(
                "cross-KB link qualification excluded unreadable sibling KB(s): {}",
                names.join(", ")
            ));
        }

        for handle in lib_ctx.handles() {
            if self.kbs.contains_key(handle.name()) || self.has_dir(handle.root_dir()) {
                continue;
            }
            self.record_dir(handle.root_dir());
            self.populate_kb_entries_from_disk(
                handle.name(),
                handle.root_dir(),
                &handle.schema().ignore_globs,
                outcome,
            );
        }
        Ok(())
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
        catalog.record_dir(&prep.source_dir);
        for (rel_path, entry) in &prep.entries {
            catalog.add_entry(&prep.name, rel_path, &entry.id);
        }
        if req.max_entries.is_some() {
            catalog.populate_kb_entries_from_disk(
                &prep.name,
                &prep.source_dir,
                &prep.ignore_globs,
                outcome,
            );
        }
    }
    catalog.extend_from_active_library(&req.source, outcome)?;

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
                if !entry.meta_records.is_empty() {
                    refresh_meta_slice(&mut entry.meta_records, &entry.id, &entry.cleaned_bytes)?;
                } else if let Some(updated) = load_and_refresh_existing_meta(
                    &prep.source_dir,
                    &entry.id,
                    &entry.cleaned_bytes,
                )? {
                    outcome.meta_records_written += updated.len();
                    entry.meta_records = updated;
                }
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
            catalog.record_dir(&prep.source_dir);
            for entry in &prep.entries {
                catalog.add_entry(&prep.name, &entry.rel_path, &entry.id);
            }
            if req.max_entries.is_some() {
                let cfg = load_kb_migrate_config(&prep.source_dir)?;
                catalog.populate_kb_entries_from_disk(
                    &prep.name,
                    &prep.source_dir,
                    &cfg.ignore_globs,
                    outcome,
                );
            }
        }
        catalog.extend_from_active_library(&req.source, outcome)?;
    }

    for prep in prepared.iter_mut() {
        for entry in &mut prep.entries {
            let mut meta_file_update: Option<(PathBuf, Vec<u8>)> = None;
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
                    if let Some(updated) = load_and_refresh_existing_meta(
                        &prep.source_dir,
                        &entry.id,
                        &entry.current_bytes,
                    )? {
                        meta_file_update = encode_refreshed_meta(&entry.id, &updated, outcome)?;
                    }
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
            if let Some(meta_pair) = meta_file_update {
                prep.changed_files.push(meta_pair);
            }
        }
    }
    Ok(())
}

fn encode_refreshed_meta(
    entry_id: &str,
    records: &[MetaRecord],
    outcome: &mut MigrateOutcome,
) -> Result<Option<(PathBuf, Vec<u8>)>, FesError> {
    let Ok(eid) = EntryId::parse_lenient(entry_id) else {
        return Ok(None);
    };
    let mut buf = String::new();
    for rec in records {
        buf.push_str(&encode_meta_jsonl_line(rec)?);
    }
    outcome.meta_records_written += records.len();
    Ok(Some((
        PathBuf::from(".kb")
            .join("meta")
            .join(eid.encoded_meta_filename()),
        buf.into_bytes(),
    )))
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

fn load_and_refresh_existing_meta(
    source_dir: &Path,
    entry_id: &str,
    new_bytes: &[u8],
) -> Result<Option<Vec<MetaRecord>>, FesError> {
    let Ok(eid) = EntryId::parse_lenient(entry_id) else {
        return Ok(None);
    };
    let meta_path = source_dir
        .join(".kb")
        .join("meta")
        .join(eid.encoded_meta_filename());
    if !meta_path.is_file() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&meta_path).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {err}", meta_path.display()),
        )
    })?;
    let mut records = parse_meta_jsonl(&raw)?;
    if refresh_meta_slice(&mut records, entry_id, new_bytes)? {
        Ok(Some(records))
    } else {
        Ok(None)
    }
}

fn refresh_meta_slice(
    records: &mut [MetaRecord],
    entry_id: &str,
    new_bytes: &[u8],
) -> Result<bool, FesError> {
    if !records.iter().any(|r| r.kind == MetaKind::Verification) {
        return Ok(false);
    }
    let lossy = String::from_utf8_lossy(new_bytes);
    let parsed = parse_entry_lenient(&lossy, entry_id)?;
    let mut changed = false;
    for rec in records
        .iter_mut()
        .filter(|r| r.kind == MetaKind::Verification)
    {
        if let Ok(target) = MetaAnchorTarget::parse(&rec.target) {
            if let Ok(hash) = compute_target_hash(&parsed, &target, rec.quote.as_deref()) {
                if rec.value_hash.as_ref() != Some(&hash) {
                    rec.value_hash = Some(hash);
                    changed = true;
                }
            }
        }
    }
    Ok(changed)
}
