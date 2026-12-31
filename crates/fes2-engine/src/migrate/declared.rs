//! Prepares one KB for `fes migrate`: for each entry, moves the frontmatter fields that `kb.yaml`
//! declares under `meta_fields:` into meta records.
//!
//! Only declared fields and sub-keys move. A KB with no `meta_fields:` moves nothing, keeps its
//! `version:` (`1` stays `1`), and keeps the bytes of every entry. See ADR-0055.

use crate::meta::inline::read_meta_ledger_for_dir;
use crate::migrate::config::load_kb_migrate_config;
use crate::migrate::extract::{extract_declared_meta_beside_ledger, DeclaredExtractResult};
use crate::migrate::frontmatter::{
    parse_yaml_frontmatter_jcs, split_frontmatter_bytes, value_as_trimmed_string,
};
use crate::migrate::io::{filter_unencodable_meta_entries, resolve_contained_dest_dir};
use crate::migrate::merge::merge_ledger_copies;
use crate::migrate::schema_synth::{
    existing_or_synthesized_kb_yaml, raw_yaml_declares_meta_fields, DeclaredSchemaObservation,
};
use crate::migrate::walk::{collect_markdown_files, rel_display};
use crate::migrate::{DiscoveredKb, PreparedEntry, PreparedKb};
use fes2_model::{
    EntryKey, ErrorCode, FesError, KbSchema, MetaRecord, MigrateOutcome, MigrateRequest,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Prepares a single KB for migration, moving only the fields declared under `meta_fields:`.
pub(crate) fn prepare_kb_declared(
    req: &MigrateRequest,
    kb: &DiscoveredKb,
    outcome: &mut MigrateOutcome,
    migrated_ids: &mut BTreeSet<EntryKey>,
) -> Result<PreparedKb, FesError> {
    let cfg = load_kb_migrate_config(&kb.source_dir)?;
    let existing_raw = cfg.raw_yaml;
    let existing_schema = load_declared_existing_schema(&kb.name, existing_raw.as_deref())?;
    let ignore_globs = cfg.ignore_globs;
    let dest_dir = match &req.out {
        Some(out_root) => resolve_contained_dest_dir(out_root, &kb.rel_dir, &kb.name)?,
        None => kb.source_dir.clone(),
    };

    let mut md_files = Vec::new();
    collect_markdown_files(&kb.source_dir, &kb.source_dir, &ignore_globs, &mut md_files)?;
    md_files.sort();
    if let Some(limit) = req.max_entries.filter(|&n| n > 0) {
        if md_files.len() > limit {
            let excluded = md_files.split_off(limit);
            for rel in excluded {
                outcome
                    .skipped
                    .push(format!("{}:{}", kb.name, rel_display(&rel)));
                outcome.warnings.push(format!(
                    "skipped '{}:{}': excluded by --max-entries={limit}",
                    kb.name,
                    rel_display(&rel)
                ));
            }
        }
    }

    let dup_id_groups = if existing_schema
        .as_ref()
        .is_some_and(KbSchema::has_declared_meta_fields)
    {
        scan_duplicate_id_groups(&kb.source_dir, &md_files)
    } else {
        BTreeMap::new()
    };

    let mut entries = Vec::with_capacity(md_files.len());
    let mut observations = Vec::with_capacity(md_files.len());
    let mut skipped_paths = Vec::new();
    let mut kb_moved: BTreeMap<String, usize> = BTreeMap::new();
    let mut had_meta_records = false;

    for rel_path in md_files {
        process_declared_file(
            (kb, &dest_dir),
            existing_schema.as_ref(),
            &dup_id_groups,
            rel_path,
            (&mut entries, &mut observations, &mut skipped_paths),
            (&mut kb_moved, &mut had_meta_records, outcome, migrated_ids),
        )?;
    }

    if !kb_moved.is_empty() {
        outcome
            .per_kb_moved_fields
            .insert(kb.name.clone(), kb_moved);
    }

    let synth = existing_or_synthesized_kb_yaml(
        &kb.name,
        existing_raw.as_deref(),
        &ignore_globs,
        &observations,
        had_meta_records,
    )?;
    outcome.rare_fields.extend(synth.rare_fields);
    outcome.warnings.extend(synth.warnings);

    filter_unencodable_meta_entries(
        &kb.name,
        &mut entries,
        &mut skipped_paths,
        outcome,
        migrated_ids,
    );

    let is_valid_v2 = existing_schema.is_some() && synth.unchanged;
    Ok(PreparedKb {
        name: kb.name.clone(),
        rel_dir: kb.rel_dir.clone(),
        source_dir: kb.source_dir.clone(),
        dest_dir,
        ignore_globs,
        kb_yaml: synth.yaml,
        kb_yaml_unchanged: synth.unchanged,
        is_valid_v2,
        entries,
        skipped_paths,
    })
}

fn load_declared_existing_schema(
    kb_name: &str,
    existing_raw: Option<&str>,
) -> Result<Option<KbSchema>, FesError> {
    let Some(raw) = existing_raw else {
        return Ok(None);
    };
    match KbSchema::parse_yaml(raw) {
        Ok(parsed) => {
            if let Some(msg) = parsed.unsupported_meta_format_warning(kb_name) {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!("{msg}; refusing migration that writes .kb/meta/"),
                ));
            }
            Ok(Some(parsed))
        }
        Err(err) if err.message.contains("meta_fields") || raw_yaml_declares_meta_fields(raw) => {
            Err(err)
        }
        Err(_) => Ok(None),
    }
}

type DeclaredOutputs<'a> = (
    &'a mut Vec<(PathBuf, PreparedEntry)>,
    &'a mut Vec<DeclaredSchemaObservation>,
    &'a mut Vec<PathBuf>,
);

type DeclaredMetrics<'a> = (
    &'a mut BTreeMap<String, usize>,
    &'a mut bool,
    &'a mut MigrateOutcome,
    &'a mut BTreeSet<EntryKey>,
);

fn ledger_collision_key(eid: &str) -> String {
    fes2_model::ledger_casefold_key(eid)
}

/// Pre-scans all Markdown files in the KB to find IDs (or case-folded ledger filenames)
/// shared by more than one file, so migrate refuses to write two files' meta into one ledger.
pub(crate) fn scan_duplicate_id_groups(
    source_dir: &Path,
    md_files: &[PathBuf],
) -> BTreeMap<String, Vec<String>> {
    let mut by_key: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for rel_path in md_files {
        let Ok(raw) = std::fs::read(source_dir.join(rel_path)) else {
            continue;
        };
        let (fm_inner, _, _, _) = split_frontmatter_bytes(&raw);
        let Ok(fm_str) = std::str::from_utf8(fm_inner) else {
            continue;
        };
        let eid = match fes2_model::parse_yaml12_frontmatter(fm_str) {
            Ok(fields) => fields
                .get("id")
                .and_then(value_as_trimmed_string)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| fes2_model::EntryId::from_rel_path(&rel_display(rel_path))),
            Err(_) => continue,
        };
        by_key
            .entry(ledger_collision_key(&eid))
            .or_default()
            .push(rel_display(rel_path));
    }
    by_key.retain(|_, paths| paths.len() > 1);
    by_key
}

/// Names the other files that share the ledger of the entry `eid` at `rel`, if there are any.
pub(crate) fn files_sharing_ledger(
    groups: &BTreeMap<String, Vec<String>>,
    eid: &str,
    rel: &str,
) -> Option<String> {
    let others: Vec<&str> = groups
        .get(&ledger_collision_key(eid))?
        .iter()
        .map(String::as_str)
        .filter(|p| *p != rel)
        .collect();
    (!others.is_empty()).then(|| others.join(", "))
}

fn process_declared_file(
    (kb, dest_dir): (&DiscoveredKb, &Path),
    existing_schema: Option<&KbSchema>,
    dup_id_groups: &BTreeMap<String, Vec<String>>,
    rel_path: PathBuf,
    (entries, observations, skipped_paths): DeclaredOutputs<'_>,
    (kb_moved, had_meta_records, outcome, migrated_ids): DeclaredMetrics<'_>,
) -> Result<(), FesError> {
    outcome.files_scanned += 1;
    let full_path = kb.source_dir.join(&rel_path);
    let raw = match std::fs::read(&full_path) {
        Ok(bytes) => bytes,
        Err(e) => {
            outcome
                .skipped
                .push(format!("{}:{}", kb.name, rel_display(&rel_path)));
            outcome.warnings.push(format!(
                "skipped '{}:{}': read error: {e}",
                kb.name,
                rel_display(&rel_path)
            ));
            return Ok(());
        }
    };
    let read_ledger = |eid: &str| {
        // Nothing moves into a ledger that two files share, so it is not read either.
        if files_sharing_ledger(dup_id_groups, eid, &rel_display(&rel_path)).is_some() {
            return Ok(Vec::new());
        }
        ledger_before_move((&kb.source_dir, dest_dir), eid)
    };
    let extracted = extract_declared_for_file(&rel_path, &raw, existing_schema, &read_ledger);
    match extracted {
        Ok(res) => {
            let cur_rel = rel_display(&rel_path);
            if let Some(others) = files_sharing_ledger(dup_id_groups, &res.id, &cur_rel) {
                if !res.meta_records.is_empty() || res.cleaned_bytes != raw {
                    outcome.skipped.push(format!("{}:{cur_rel}", kb.name));
                    outcome.warnings.push(format!(
                        "skipped '{}:{cur_rel}': duplicate entry id '{}' shared with {}; refusing to move meta to a shared ledger",
                        kb.name,
                        res.id,
                        others
                    ));
                    skipped_paths.push(rel_path);
                    return Ok(());
                }
            }
            outcome.frontmatter_bytes_before += res.fm_bytes_before;
            outcome.frontmatter_bytes_after += res.fm_bytes_after;
            outcome.meta_records_written += res.meta_records.len();
            if !res.meta_records.is_empty() {
                *had_meta_records = true;
            }
            for (field, count) in res.moved_counts {
                *outcome.moved_fields.entry(field.clone()).or_insert(0) += count;
                *kb_moved.entry(field).or_insert(0) += count;
            }
            outcome.warnings.extend(res.warnings);
            migrated_ids.insert(EntryKey::new(kb.name.clone(), res.id.clone()));
            observations.push(DeclaredSchemaObservation {
                entry_type: res.entry_type,
                fields: res.clean_fields,
            });
            entries.push((
                rel_path,
                PreparedEntry {
                    id: res.id,
                    raw_bytes: raw,
                    cleaned_bytes: res.cleaned_bytes,
                    fm_bytes_before: res.fm_bytes_before,
                    fm_bytes_after: res.fm_bytes_after,
                    meta_records: res.meta_records,
                },
            ));
        }
        // Only reading the ledger gives this code. A ledger that cannot be read stops the run, as it
        // does when the records are written.
        Err(err) if err.code == ErrorCode::IoError => return Err(err),
        Err(err) => {
            outcome
                .skipped
                .push(format!("{}:{}", kb.name, rel_display(&rel_path)));
            outcome.warnings.push(format!(
                "skipped '{}:{}': {}",
                kb.name,
                rel_display(&rel_path),
                err.message
            ));
            skipped_paths.push(rel_path);
        }
    }
    Ok(())
}

fn extract_declared_for_file(
    rel_path: &Path,
    raw: &[u8],
    schema: Option<&KbSchema>,
    read_ledger: &dyn Fn(&str) -> Result<Vec<MetaRecord>, FesError>,
) -> Result<DeclaredExtractResult, FesError> {
    let raw_str = std::str::from_utf8(raw).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("non-UTF-8 entry bytes in '{}': {e}", rel_display(rel_path)),
        )
    })?;
    let (fm_inner, _, _, fm_bytes_before) = split_frontmatter_bytes(raw);
    let fm_str = std::str::from_utf8(fm_inner).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("non-UTF-8 frontmatter in '{}': {e}", rel_display(rel_path)),
        )
    })?;
    let fm_map = parse_yaml_frontmatter_jcs(fm_str, rel_path)?;
    let eid = fm_map
        .get("id")
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fes2_model::EntryId::from_rel_path(&rel_path.to_string_lossy()));
    let etype = fm_map
        .get("type")
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "note".to_owned());

    let declared = schema
        .map(|s| s.effective_meta_fields(Some(&etype)))
        .unwrap_or_default();
    if declared.is_empty() {
        return Ok(DeclaredExtractResult {
            id: eid,
            entry_type: etype,
            clean_fields: fm_map,
            cleaned_bytes: raw.to_vec(),
            fm_bytes_before,
            fm_bytes_after: fm_bytes_before,
            meta_records: Vec::new(),
            moved_counts: BTreeMap::new(),
            warnings: Vec::new(),
        });
    }

    let mut extracted =
        extract_declared_meta_beside_ledger((&eid, &etype), raw_str, &fm_map, &declared, &|| {
            read_ledger(&eid)
        })?;
    extracted.fm_bytes_before = fm_bytes_before;
    Ok(extracted)
}

/// The records the moved ones will be added to: those of the KB at `source`, merged into those an
/// earlier run left at `dest`.
fn ledger_before_move(
    (source, dest): (&Path, &Path),
    eid: &str,
) -> Result<Vec<MetaRecord>, FesError> {
    let from_source = read_meta_ledger_for_dir(source, eid)?.all_records;
    if source == dest {
        return Ok(from_source);
    }
    let mut records = read_meta_ledger_for_dir(dest, eid)?.all_records;
    if records.is_empty() {
        return Ok(from_source);
    }
    merge_ledger_copies(&mut records, &from_source);
    Ok(records)
}
