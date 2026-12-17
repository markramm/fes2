use crate::fs_lock::{
    atomic_write_bytes, atomic_write_str, copy_non_entry_files, ensure_gitignore_entry,
};
use crate::ops_migrate_io::{
    check_git_worktree_state, copy_existing_meta_files, copy_skipped_entries_to_out,
    write_meta_file_merged, GitWorktreeState,
};
use crate::ops_migrate_pin::diff_label;
use crate::ops_migrate_schema::{build_v2_kb_yaml, SchemaEntryInput};
use crate::ops_migrate_transform::{
    count_out_of_scope_links, transform_markdown_bytes, TransformedEntry,
};
use crate::ops_migrate_types::{
    coerce_mixed_scalars_for_schema, collect_markdown_files, load_kb_migrate_config, TypeNormalizer,
};
use fes2_model::{EntryId, ErrorCode, FesError, MigrateOutcome, MigrateRequest};
use fes2_patch::render_unified_diff;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub(crate) struct DiscoveredKb {
    pub(crate) name: String,
    pub(crate) rel_dir: PathBuf,
    pub(crate) source_dir: PathBuf,
}

pub(crate) struct PreparedKb {
    pub(crate) name: String,
    pub(crate) rel_dir: PathBuf,
    pub(crate) source_dir: PathBuf,
    pub(crate) dest_dir: PathBuf,
    pub(crate) ignore_globs: Vec<String>,
    pub(crate) kb_yaml: String,
    pub(crate) kb_yaml_unchanged: bool,
    pub(crate) is_valid_v2: bool,
    pub(crate) entries: Vec<(PathBuf, TransformedEntry)>,
    pub(crate) skipped_paths: Vec<PathBuf>,
}

struct PrepareKbCtx<'a> {
    req: &'a MigrateRequest,
    kb: &'a DiscoveredKb,
    normalizer: &'a TypeNormalizer,
}

pub fn exec_migrate(req: &MigrateRequest) -> Result<MigrateOutcome, FesError> {
    validate_migrate_request(req)?;
    let normalizer = TypeNormalizer::from_request(req)?;
    let kbs = discover_source_kbs(req)?;
    if kbs.is_empty() {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!("no knowledge bases found under '{}'", req.source.display()),
        ));
    }
    let multi_kb = kbs.len() > 1 || req.source.join(".fes2-library.toml").is_file();
    if req.pin_ids {
        return crate::ops_migrate_pin::exec_migrate_pin_ids(req, &kbs, multi_kb, &normalizer);
    }

    let mut outcome = MigrateOutcome {
        source: req.source.to_string_lossy().into_owned(),
        output_dir: req.out.as_ref().map(|p| p.to_string_lossy().into_owned()),
        dry_run: req.dry_run,
        in_place: req.in_place,
        qualify_cross_kb_links: req.qualify_cross_kb_links,
        ..MigrateOutcome::default()
    };

    let mut prepared = Vec::with_capacity(kbs.len());
    let mut migrated_ids: BTreeSet<(String, String)> = BTreeSet::new();

    for kb in &kbs {
        let ctx = PrepareKbCtx {
            req,
            kb,
            normalizer: &normalizer,
        };
        let prep = prepare_kb(&ctx, &mut outcome, &mut migrated_ids)?;
        outcome.kbs_migrated.push(kb.name.clone());
        prepared.push(prep);
    }

    if req.qualify_cross_kb_links {
        crate::ops_migrate_links::qualify_prepared_kbs(req, &mut prepared, &mut outcome)?;
    }

    for prep in &prepared {
        record_migrate_entry_metrics(req, multi_kb, prep, &mut outcome);
        for (_, entry) in &prep.entries {
            outcome.out_of_scope_links +=
                count_out_of_scope_links(&entry.link_targets, &prep.name, &migrated_ids);
        }
    }

    if !req.dry_run {
        write_migrated_kbs(req, multi_kb, &prepared, &mut outcome)?;
    }

    Ok(outcome)
}

fn validate_migrate_request(req: &MigrateRequest) -> Result<(), FesError> {
    if !req.source.exists() {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!("migration source '{}' does not exist", req.source.display()),
        ));
    }
    if !req.source.is_dir() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "migration source '{}' is not a directory",
                req.source.display()
            ),
        ));
    }
    if req.in_place && req.out.is_some() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "--in-place and --out cannot be used together",
        ));
    }
    if !req.dry_run && !req.in_place && req.out.is_none() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "migrate requires --dry-run, --out <DIR>, or --in-place",
        )
        .with_suggestion("Pass --dry-run to preview or --out <dir> for a non-destructive copy."));
    }
    if req.in_place && !req.dry_run && !req.force {
        match check_git_worktree_state(&req.source) {
            GitWorktreeState::Clean => {}
            GitWorktreeState::Dirty => {
                return Err(FesError::new(
                    ErrorCode::Conflict,
                    format!(
                        "refusing --in-place migration on dirty git working tree '{}'",
                        req.source.display()
                    ),
                )
                .with_suggestion(
                    "Commit/stash changes first, or use --dry-run, --out <dir>, or --force.",
                ));
            }
            GitWorktreeState::NotAGitRepo(reason) => {
                return Err(FesError::new(
                    ErrorCode::Conflict,
                    format!(
                        "refusing --in-place migration on non-git directory '{}' ({reason}); --in-place requires a clean git worktree or --force",
                        req.source.display()
                    ),
                )
                .with_suggestion(
                    "Initialize a git repo and commit a clean baseline, use --out <dir> for a non-destructive copy, or pass --force to override.",
                ));
            }
        }
    }
    if let Some(out_dir) = &req.out {
        crate::fs_lock::validate_out_not_nested_in_source(&req.source, out_dir)?;
        if !req.dry_run && !req.force && dir_is_non_empty(out_dir)? {
            return Err(FesError::new(
                ErrorCode::Conflict,
                format!(
                    "destination directory '{}' already exists and is non-empty",
                    out_dir.display()
                ),
            )
            .with_suggestion("Choose an empty output path or pass --force to overwrite."));
        }
    }
    Ok(())
}

fn dir_is_non_empty(dir: &Path) -> Result<bool, FesError> {
    if !dir.exists() {
        return Ok(false);
    }
    let mut rd = std::fs::read_dir(dir).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {e}", dir.display()),
        )
    })?;
    Ok(rd.next().is_some())
}

fn discover_source_kbs(req: &MigrateRequest) -> Result<Vec<DiscoveredKb>, FesError> {
    let lib_toml = req.source.join(".fes2-library.toml");
    if lib_toml.is_file() {
        return discover_from_library_toml(&req.source, &lib_toml, req.kb_name.as_deref());
    }
    if req.source.join("kb.yaml").is_file() {
        let name = infer_single_kb_name(&req.source, req.kb_name.as_deref());
        return Ok(vec![DiscoveredKb {
            name,
            rel_dir: PathBuf::new(),
            source_dir: req.source.clone(),
        }]);
    }

    let mut sub_kbs = Vec::new();
    let entries = std::fs::read_dir(&req.source).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed listing '{}': {e}", req.source.display()),
        )
    })?;
    let mut child_dirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let fname = entry.file_name();
            let name = fname.to_string_lossy();
            if !name.starts_with('.') && path.join("kb.yaml").is_file() {
                child_dirs.push(path);
            }
        }
    }
    child_dirs.sort();
    for child in child_dirs {
        let dir_name = child
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("kb")
            .to_owned();
        let rel_dir = PathBuf::from(&dir_name);
        let name = infer_single_kb_name(&child, None);
        sub_kbs.push(DiscoveredKb {
            name,
            rel_dir,
            source_dir: child,
        });
    }
    if !sub_kbs.is_empty() {
        return Ok(sub_kbs);
    }

    let name = infer_single_kb_name(&req.source, req.kb_name.as_deref());
    Ok(vec![DiscoveredKb {
        name,
        rel_dir: PathBuf::new(),
        source_dir: req.source.clone(),
    }])
}

fn discover_from_library_toml(
    source_root: &Path,
    toml_path: &Path,
    override_name: Option<&str>,
) -> Result<Vec<DiscoveredKb>, FesError> {
    let raw = std::fs::read_to_string(toml_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {e}", toml_path.display()),
        )
    })?;
    let val: toml::Value = toml::from_str(&raw).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("invalid '{}': {e}", toml_path.display()),
        )
    })?;
    let mut out = Vec::new();
    if let Some(kbs_tbl) = val.get("kbs").and_then(toml::Value::as_table) {
        for (kb_key, entry) in kbs_tbl {
            let rel = entry
                .get("path")
                .and_then(toml::Value::as_str)
                .unwrap_or(kb_key.as_str());
            let rel_dir = PathBuf::from(rel);
            let source_dir = source_root.join(&rel_dir);
            if source_dir.is_dir() {
                let name = if kbs_tbl.len() == 1 {
                    override_name.unwrap_or(kb_key).to_owned()
                } else {
                    kb_key.clone()
                };
                out.push(DiscoveredKb {
                    name,
                    rel_dir,
                    source_dir,
                });
            }
        }
    }
    Ok(out)
}

fn infer_single_kb_name(kb_dir: &Path, override_name: Option<&str>) -> String {
    if let Some(explicit) = override_name.map(str::trim).filter(|s| !s.is_empty()) {
        return explicit.to_owned();
    }
    let kb_yaml_path = kb_dir.join("kb.yaml");
    if let Ok(raw) = std::fs::read_to_string(&kb_yaml_path) {
        if let Ok(val) = serde_yaml::from_str::<serde_yaml::Value>(&raw) {
            if let Some(name) = val
                .get("name")
                .and_then(serde_yaml::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return name.to_owned();
            }
        }
    }
    let canon = std::fs::canonicalize(kb_dir).unwrap_or_else(|_| kb_dir.to_path_buf());
    canon
        .file_name()
        .and_then(|s| s.to_str())
        .map(EntryId::slugify)
        .unwrap_or_else(|| "kb".to_owned())
}

fn prepare_kb(
    ctx: &PrepareKbCtx<'_>,
    outcome: &mut MigrateOutcome,
    migrated_ids: &mut BTreeSet<(String, String)>,
) -> Result<PreparedKb, FesError> {
    let req = ctx.req;
    let kb = ctx.kb;
    let kb_cfg = load_kb_migrate_config(&kb.source_dir)?;
    let mut md_files = Vec::new();
    collect_markdown_files(
        &kb.source_dir,
        &kb.source_dir,
        &kb_cfg.ignore_globs,
        &mut md_files,
    )?;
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

    let scanned = scan_migrate_entries(ctx, &kb_cfg.schema_types, md_files, outcome, migrated_ids);
    let mut entries = scanned.entries;
    let schema_inputs = scanned.schema_inputs;
    let skipped_paths = scanned.skipped_paths;

    let (kb_yaml, kb_yaml_unchanged) = if kb_cfg.is_valid_v2 {
        (kb_cfg.raw_yaml.unwrap_or_default(), true)
    } else {
        let synthesized = build_v2_kb_yaml(
            &kb.name,
            kb_cfg.raw_yaml.as_deref(),
            &kb_cfg.ignore_globs,
            &schema_inputs,
        )?;
        let fm_delta = coerce_mixed_scalars_for_schema(&mut entries, &synthesized.field_types)?;
        if fm_delta >= 0 {
            outcome.frontmatter_bytes_after += fm_delta as usize;
        } else {
            outcome.frontmatter_bytes_after = outcome
                .frontmatter_bytes_after
                .saturating_sub(fm_delta.unsigned_abs());
        }
        (synthesized.yaml, false)
    };

    let dest_dir = match &req.out {
        Some(out_root) => {
            if kb.rel_dir.as_os_str().is_empty() {
                out_root.clone()
            } else {
                out_root.join(&kb.rel_dir)
            }
        }
        None => kb.source_dir.clone(),
    };

    Ok(PreparedKb {
        name: kb.name.clone(),
        rel_dir: kb.rel_dir.clone(),
        source_dir: kb.source_dir.clone(),
        dest_dir,
        ignore_globs: kb_cfg.ignore_globs,
        kb_yaml,
        kb_yaml_unchanged,
        is_valid_v2: kb_cfg.is_valid_v2,
        entries,
        skipped_paths,
    })
}

struct ScannedKbEntries {
    entries: Vec<(PathBuf, TransformedEntry)>,
    schema_inputs: Vec<SchemaEntryInput>,
    skipped_paths: Vec<PathBuf>,
}

fn scan_migrate_entries(
    ctx: &PrepareKbCtx<'_>,
    schema_types: &BTreeSet<String>,
    md_files: Vec<PathBuf>,
    outcome: &mut MigrateOutcome,
    migrated_ids: &mut BTreeSet<(String, String)>,
) -> ScannedKbEntries {
    let kb = ctx.kb;
    let mut entries = Vec::with_capacity(md_files.len());
    let mut schema_inputs = Vec::new();
    let mut skipped_paths = Vec::new();
    for rel_path in md_files {
        outcome.files_scanned += 1;
        let full_path = kb.source_dir.join(&rel_path);
        let raw = match std::fs::read(&full_path) {
            Ok(bytes) => bytes,
            Err(e) => {
                outcome
                    .skipped
                    .push(format!("{}:{}", kb.name, rel_path.display()));
                outcome.warnings.push(format!(
                    "skipped '{}:{}': read error: {e}",
                    kb.name,
                    rel_path.display()
                ));
                continue;
            }
        };
        match transform_markdown_bytes(&kb.name, &rel_path, &raw, ctx.normalizer, schema_types) {
            Ok(tr) => {
                outcome.frontmatter_bytes_before += tr.fm_bytes_before;
                outcome.frontmatter_bytes_after += tr.fm_bytes_after;
                outcome.meta_records_written += tr.meta_records.len();
                outcome.tier3_downgrades += tr.tier3_downgrades;
                outcome.yaml_aliases_resolved += tr.yaml_aliases_resolved;
                outcome.relations_normalized += tr.relations_normalized;
                migrated_ids.insert((kb.name.clone(), tr.id.clone()));
                schema_inputs.push(SchemaEntryInput {
                    entry_type: tr.entry_type.clone(),
                    fields: tr.clean_fields.clone(),
                    emitted_relations: tr.emitted_relations.clone(),
                });
                entries.push((rel_path, tr));
            }
            Err(e) => {
                outcome
                    .skipped
                    .push(format!("{}:{}", kb.name, rel_path.display()));
                outcome.warnings.push(format!(
                    "skipped '{}:{}': {}",
                    kb.name,
                    rel_path.display(),
                    e.message
                ));
                skipped_paths.push(rel_path);
            }
        }
    }
    ScannedKbEntries {
        entries,
        schema_inputs,
        skipped_paths,
    }
}

fn record_migrate_entry_metrics(
    req: &MigrateRequest,
    multi_kb: bool,
    prep: &PreparedKb,
    outcome: &mut MigrateOutcome,
) {
    for (rel_path, entry) in &prep.entries {
        let entry_changed = entry.cleaned_bytes != entry.raw_bytes;
        if entry.type_normalized {
            outcome.types_normalized += 1;
        }
        if !prep.is_valid_v2 || req.out.is_some() || entry_changed || !entry.meta_records.is_empty()
        {
            outcome.entries_migrated += 1;
        }
        if req.dry_run && entry_changed {
            let label = diff_label(&prep.name, rel_path, multi_kb);
            let old_text = String::from_utf8_lossy(&entry.raw_bytes);
            let new_text = String::from_utf8_lossy(&entry.cleaned_bytes);
            outcome
                .diffs
                .push(render_unified_diff(&label, &old_text, &new_text));
        }
    }
}

fn write_migrated_kbs(
    req: &MigrateRequest,
    multi_kb: bool,
    prepared: &[PreparedKb],
    outcome: &mut MigrateOutcome,
) -> Result<(), FesError> {
    let mut written_meta_total = 0usize;
    for prep in prepared {
        if !req.in_place {
            let canon_root =
                std::fs::canonicalize(&prep.source_dir).unwrap_or_else(|_| prep.source_dir.clone());
            copy_non_entry_files(
                &canon_root,
                &prep.source_dir,
                &prep.dest_dir,
                &prep.ignore_globs,
            )?;
            copy_existing_meta_files(&prep.source_dir, &prep.dest_dir)?;
            copy_skipped_entries_to_out(&prep.source_dir, &prep.dest_dir, &prep.skipped_paths)?;
        }
        std::fs::create_dir_all(prep.dest_dir.join(".kb").join("meta")).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed creating '{}': {e}", prep.dest_dir.display()),
            )
        })?;
        for (rel_path, entry) in &prep.entries {
            let dest_md = prep.dest_dir.join(rel_path);
            if !req.in_place || entry.cleaned_bytes != entry.raw_bytes {
                atomic_write_bytes(&dest_md, &entry.cleaned_bytes)?;
            }
            if !entry.meta_records.is_empty() {
                written_meta_total += write_meta_file_merged(prep, entry, outcome)?;
            }
        }
        if !req.in_place || !prep.kb_yaml_unchanged {
            atomic_write_str(&prep.dest_dir.join("kb.yaml"), &prep.kb_yaml)?;
        }
        ensure_gitignore_entry(&prep.dest_dir, ".kb/.write.lock")?;
    }
    outcome.meta_records_written = written_meta_total;

    if multi_kb {
        if let Some(out_root) = &req.out {
            let refs: Vec<(&str, &Path)> = prepared
                .iter()
                .map(|p| (p.name.as_str(), p.rel_dir.as_path()))
                .collect();
            write_library_toml_entries(&req.source, out_root, &refs)?;
        }
    }
    Ok(())
}

fn resolve_migrated_library_name(source_root: &Path, out_root: &Path) -> String {
    let source_toml = source_root.join(".fes2-library.toml");
    if let Ok(raw) = std::fs::read_to_string(&source_toml) {
        if let Ok(parsed) = toml::from_str::<toml::Value>(&raw) {
            if let Some(name) = parsed
                .get("library")
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return name.to_owned();
            }
        }
    }
    out_root
        .file_name()
        .and_then(|s| s.to_str())
        .map(EntryId::slugify)
        .unwrap_or_else(|| "migrated".to_owned())
}

pub(crate) fn write_library_toml_entries(
    source_root: &Path,
    out_root: &Path,
    kbs: &[(&str, &Path)],
) -> Result<(), FesError> {
    let lib_name = resolve_migrated_library_name(source_root, out_root);
    let mut out = format!("library = \"{}\"\n", lib_name.replace('"', ""));
    for (name, rel_dir) in kbs {
        let rel = if rel_dir.as_os_str().is_empty() {
            *name
        } else {
            rel_dir.to_str().unwrap_or(*name)
        };
        out.push_str(&format!("\n[kbs.{name}]\npath = \"{rel}\"\n"));
    }
    atomic_write_str(&out_root.join(".fes2-library.toml"), &out)
}
