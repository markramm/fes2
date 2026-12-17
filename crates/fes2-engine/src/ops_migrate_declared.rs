//! ADR-0055 move-only-declared KB preparation for `fes migrate`.
//!
//! Default `fes migrate` moves ONLY fields and sub-keys explicitly declared in `kb.yaml`
//! `meta_fields:`. A KB with no `meta_fields:` moves zero frontmatter fields, keeps `version:`
//! unchanged (`1` stays `1`), and leaves untouched entry bytes identical.

use crate::ops_migrate::{DiscoveredKb, PreparedKb};
use crate::ops_migrate_extract::{extract_declared_meta_from_markdown, DeclaredExtractResult};
use crate::ops_migrate_io::{filter_unencodable_meta_entries, resolve_contained_dest_dir};
use crate::ops_migrate_schema_synth::{
    raw_yaml_declares_meta_fields, raw_yaml_has_explicit_version, synthesize_or_augment_kb_yaml,
    DeclaredSchemaObservation,
};
use crate::ops_migrate_transform::{value_as_trimmed_string, TransformedEntry};
use crate::ops_migrate_types::{
    collect_markdown_files, load_kb_migrate_config, patch_type_byte_preserving, TypeNormalizer,
};
use crate::ops_migrate_yaml::{parse_yaml_frontmatter_jcs, split_frontmatter_bytes};
use fes2_model::{ErrorCode, FesError, KbSchema, MigrateOutcome, MigrateRequest};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Prepares a single KB under the ADR-0055 move-only-declared migration policy.
pub(crate) fn prepare_kb_declared(
    req: &MigrateRequest,
    kb: &DiscoveredKb,
    normalizer: &TypeNormalizer,
    outcome: &mut MigrateOutcome,
    migrated_ids: &mut BTreeSet<(String, String)>,
) -> Result<PreparedKb, FesError> {
    let cfg = load_kb_migrate_config(&kb.source_dir)?;
    let existing_raw = cfg.raw_yaml;
    let existing_schema =
        load_declared_existing_schema(&kb.name, existing_raw.as_deref(), normalizer)?;

    let ignore_globs = cfg.ignore_globs;
    let schema_types: BTreeSet<String> = existing_schema
        .as_ref()
        .map(|s| s.types.keys().cloned().collect())
        .unwrap_or_default();

    let mut md_files = Vec::new();
    collect_markdown_files(&kb.source_dir, &kb.source_dir, &ignore_globs, &mut md_files)?;
    md_files.sort();
    if let Some(limit) = req.max_entries.filter(|&n| n > 0) {
        if md_files.len() > limit {
            let excluded = md_files.split_off(limit);
            for rel in excluded {
                outcome
                    .skipped
                    .push(format!("{}:{}", kb.name, rel.display()));
                outcome.warnings.push(format!(
                    "skipped '{}:{}': excluded by --max-entries={limit}",
                    kb.name,
                    rel.display()
                ));
            }
        }
    }

    let mut entries = Vec::with_capacity(md_files.len());
    let mut observations = Vec::with_capacity(md_files.len());
    let mut skipped_paths = Vec::new();
    let mut kb_moved: BTreeMap<String, usize> = BTreeMap::new();
    let mut had_meta_records = false;

    for rel_path in md_files {
        process_declared_file(
            &DeclaredFileCtx {
                kb,
                existing_schema: existing_schema.as_ref(),
                normalizer,
                schema_types: &schema_types,
            },
            rel_path,
            (&mut entries, &mut observations, &mut skipped_paths),
            (&mut kb_moved, &mut had_meta_records, outcome, migrated_ids),
        );
    }

    if !kb_moved.is_empty() {
        outcome
            .per_kb_moved_fields
            .insert(kb.name.clone(), kb_moved);
    }

    let synth = synthesize_or_augment_kb_yaml(
        &kb.name,
        existing_schema.as_ref(),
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

    let dest_dir = match &req.out {
        Some(out_root) => resolve_contained_dest_dir(out_root, &kb.rel_dir, &kb.name)?,
        None => kb.source_dir.clone(),
    };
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
    normalizer: &TypeNormalizer,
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
            // Preserve valid existing kb.yaml unless --normalize-types is normalizing a versionless legacy v1 schema.
            if normalizer.is_active() && !raw_yaml_has_explicit_version(raw) {
                Ok(None)
            } else {
                Ok(Some(parsed))
            }
        }
        Err(err) if err.message.contains("meta_fields") || raw_yaml_declares_meta_fields(raw) => {
            Err(err)
        }
        Err(_) => Ok(None),
    }
}

struct DeclaredFileCtx<'a> {
    kb: &'a DiscoveredKb,
    existing_schema: Option<&'a KbSchema>,
    normalizer: &'a TypeNormalizer,
    schema_types: &'a BTreeSet<String>,
}

type DeclaredOutputs<'a> = (
    &'a mut Vec<(std::path::PathBuf, TransformedEntry)>,
    &'a mut Vec<DeclaredSchemaObservation>,
    &'a mut Vec<std::path::PathBuf>,
);

type DeclaredMetrics<'a> = (
    &'a mut BTreeMap<String, usize>,
    &'a mut bool,
    &'a mut MigrateOutcome,
    &'a mut BTreeSet<(String, String)>,
);

fn process_declared_file(
    ctx: &DeclaredFileCtx<'_>,
    rel_path: std::path::PathBuf,
    (entries, observations, skipped_paths): DeclaredOutputs<'_>,
    (kb_moved, had_meta_records, outcome, migrated_ids): DeclaredMetrics<'_>,
) {
    outcome.files_scanned += 1;
    let full_path = ctx.kb.source_dir.join(&rel_path);
    let raw = match std::fs::read(&full_path) {
        Ok(bytes) => bytes,
        Err(e) => {
            outcome
                .skipped
                .push(format!("{}:{}", ctx.kb.name, rel_path.display()));
            outcome.warnings.push(format!(
                "skipped '{}:{}': read error: {e}",
                ctx.kb.name,
                rel_path.display()
            ));
            return;
        }
    };
    match extract_declared_for_file(
        &rel_path,
        &raw,
        ctx.existing_schema,
        ctx.normalizer,
        ctx.schema_types,
    ) {
        Ok(res) => {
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
            migrated_ids.insert((ctx.kb.name.clone(), res.id.clone()));
            observations.push(DeclaredSchemaObservation {
                entry_type: res.entry_type.clone(),
                fields: res.clean_fields.clone(),
            });
            entries.push((
                rel_path,
                TransformedEntry {
                    id: res.id,
                    entry_type: res.entry_type,
                    clean_fields: res.clean_fields,
                    emitted_relations: BTreeSet::new(),
                    raw_bytes: raw,
                    cleaned_bytes: res.cleaned_bytes,
                    fm_bytes_before: res.fm_bytes_before,
                    fm_bytes_after: res.fm_bytes_after,
                    meta_records: res.meta_records,
                    tier3_downgrades: 0,
                    yaml_aliases_resolved: 0,
                    relations_normalized: 0,
                    link_targets: Vec::new(),
                    type_normalized: res.type_normalized,
                },
            ));
        }
        Err(err) => {
            outcome
                .skipped
                .push(format!("{}:{}", ctx.kb.name, rel_path.display()));
            outcome.warnings.push(format!(
                "skipped '{}:{}': {}",
                ctx.kb.name,
                rel_path.display(),
                err.message
            ));
            skipped_paths.push(rel_path);
        }
    }
}

fn extract_declared_for_file(
    rel_path: &Path,
    raw: &[u8],
    schema: Option<&KbSchema>,
    normalizer: &TypeNormalizer,
    schema_types: &BTreeSet<String>,
) -> Result<DeclaredExtractResult, FesError> {
    let raw_str = std::str::from_utf8(raw).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("non-UTF-8 entry bytes in '{}': {e}", rel_path.display()),
        )
    })?;
    let (fm_inner, _, _, fm_bytes_before) = split_frontmatter_bytes(raw);
    let fm_str = std::str::from_utf8(fm_inner).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("non-UTF-8 frontmatter in '{}': {e}", rel_path.display()),
        )
    })?;
    let mut fm_map = parse_yaml_frontmatter_jcs(fm_str, rel_path)?;
    let stem = rel_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("entry");
    let eid = fm_map
        .get("id")
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| stem.to_owned());
    let raw_etype = fm_map
        .get("type")
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "note".to_owned());
    let etype = normalizer.resolve(&raw_etype, schema_types)?;
    let type_normalized = normalizer.is_active() && etype != raw_etype;

    let (working_str, did_norm_type) = if type_normalized {
        let (patched, ch) = patch_type_byte_preserving(raw_str, &etype)?;
        fm_map.insert("type".to_owned(), Value::String(etype.clone()));
        (patched, ch)
    } else {
        (raw_str.to_owned(), false)
    };

    let declared = schema
        .map(|s| s.effective_meta_fields(Some(&etype)))
        .unwrap_or_default();
    if declared.is_empty() {
        let cleaned_bytes = working_str.into_bytes();
        let fm_bytes_after = split_frontmatter_bytes(&cleaned_bytes).3;
        return Ok(DeclaredExtractResult {
            id: eid,
            entry_type: etype,
            clean_fields: fm_map,
            cleaned_bytes,
            fm_bytes_before,
            fm_bytes_after,
            meta_records: Vec::new(),
            moved_counts: BTreeMap::new(),
            warnings: Vec::new(),
            type_normalized: did_norm_type,
        });
    }

    let mut extracted =
        extract_declared_meta_from_markdown(&eid, &etype, &working_str, &fm_map, &declared)?;
    extracted.fm_bytes_before = fm_bytes_before;
    extracted.type_normalized = did_norm_type;
    Ok(extracted)
}
