//! `fes migrate`: moves the fields declared under `meta_fields:` from entry frontmatter into
//! `.kb/meta/` ledgers, or back again with `--inline`, for one KB or for every KB of a library.
//!
//! See ADR-0055.

pub(crate) mod config;
pub(crate) mod copies;
pub(crate) mod declared;
pub(crate) mod extract;
pub(crate) mod frontmatter;
pub(crate) mod io;
pub(crate) mod merge;
pub(crate) mod records;
pub(crate) mod schema_synth;
pub(crate) mod walk;

use crate::files::copy::copy_non_entry_files;
use crate::migrate::io::{
    append_moved_records, check_ancestors_contained, check_git_worktree_state,
    copy_existing_meta_files, copy_skipped_entries_to_out, infer_single_kb_name,
    resolve_contained_source_dir, write_library_toml_entries, GitWorktreeState, ReplacedLedgers,
};
use crate::migrate::walk::diff_label;
use crate::undo_log::UndoLog;
use fes2_model::{EntryKey, ErrorCode, FesError, MetaRecord, MigrateOutcome, MigrateRequest};
use fes2_patch::render_unified_diff;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub(crate) struct DiscoveredKb {
    pub(crate) name: String,
    pub(crate) rel_dir: PathBuf,
    pub(crate) source_dir: PathBuf,
}

pub(crate) struct PreparedEntry {
    pub(crate) id: String,
    pub(crate) raw_bytes: Vec<u8>,
    pub(crate) cleaned_bytes: Vec<u8>,
    pub(crate) fm_bytes_before: usize,
    pub(crate) fm_bytes_after: usize,
    pub(crate) meta_records: Vec<MetaRecord>,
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
    pub(crate) entries: Vec<(PathBuf, PreparedEntry)>,
    pub(crate) skipped_paths: Vec<PathBuf>,
}

pub fn exec_migrate(req: &MigrateRequest) -> Result<MigrateOutcome, FesError> {
    validate_migrate_request(req)?;
    let kbs = discover_source_kbs(req)?;
    if kbs.is_empty() {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!("no knowledge bases found under '{}'", req.source.display()),
        ));
    }
    let multi_kb = kbs.len() > 1 || req.source.join(".fes2-library.toml").is_file();
    if req.inline {
        return crate::meta::inline::exec_migrate_inline(req, &kbs, multi_kb);
    }

    let mut outcome = MigrateOutcome {
        source: req.source.to_string_lossy().into_owned(),
        output_dir: req.out.as_ref().map(|p| p.to_string_lossy().into_owned()),
        dry_run: req.dry_run,
        in_place: req.in_place,
        ..MigrateOutcome::default()
    };

    let mut prepared = Vec::with_capacity(kbs.len());
    let mut migrated_ids: BTreeSet<EntryKey> = BTreeSet::new();

    for kb in &kbs {
        let prep = crate::migrate::declared::prepare_kb_declared(
            req,
            kb,
            &mut outcome,
            &mut migrated_ids,
        )?;
        outcome.kbs_migrated.push(kb.name.clone());
        prepared.push(prep);
    }

    for prep in &prepared {
        record_migrate_entry_metrics(req, multi_kb, prep, &mut outcome);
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
        crate::files::copy::validate_out_not_nested_in_source(&req.source, out_dir)?;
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
    let canon_source = std::fs::canonicalize(&req.source).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed resolving '{}': {e}", req.source.display()),
        )
    })?;
    let mut child_dirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let fname = entry.file_name();
            let name = fname.to_string_lossy();
            if !name.starts_with('.') && path.join("kb.yaml").is_file() {
                check_ancestors_contained(
                    &req.source,
                    &canon_source,
                    &path,
                    &format!("discovered KB directory '{name}'"),
                )?;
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
                .as_str()
                .or_else(|| entry.get("path").and_then(toml::Value::as_str))
                .unwrap_or(kb_key.as_str());
            let (rel_dir, source_dir) = resolve_contained_source_dir(source_root, rel, kb_key)?;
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

fn record_migrate_entry_metrics(
    req: &MigrateRequest,
    multi_kb: bool,
    prep: &PreparedKb,
    outcome: &mut MigrateOutcome,
) {
    for (rel_path, entry) in &prep.entries {
        let entry_changed = entry.cleaned_bytes != entry.raw_bytes;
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
    let mut undo = UndoLog::new();
    match write_migrated_kbs_tracked(req, multi_kb, prepared, outcome, &mut undo) {
        Ok(()) => {
            undo.commit();
            Ok(())
        }
        Err(err) => Err(undo.attach_rollback_to_error(err)),
    }
}

fn write_migrated_kbs_tracked(
    req: &MigrateRequest,
    multi_kb: bool,
    prepared: &[PreparedKb],
    outcome: &mut MigrateOutcome,
    undo: &mut UndoLog,
) -> Result<(), FesError> {
    if let Some(out_root) = &req.out {
        undo.create_dir_all_tracked(out_root)?;
    }
    let mut written_meta_total = 0usize;
    for prep in prepared {
        let mut replaced = ReplacedLedgers::new();
        if !req.in_place {
            undo.create_dir_all_tracked(&prep.dest_dir)?;
            let canon_root =
                std::fs::canonicalize(&prep.source_dir).unwrap_or_else(|_| prep.source_dir.clone());
            copy_non_entry_files(
                &canon_root,
                &prep.source_dir,
                &prep.dest_dir,
                &prep.ignore_globs,
                Some(undo),
            )?;
            replaced = copy_existing_meta_files(&prep.source_dir, &prep.dest_dir, undo)?;
            copy_skipped_entries_to_out(
                &prep.source_dir,
                &prep.dest_dir,
                &prep.skipped_paths,
                undo,
            )?;
        }
        if prep.entries.iter().any(|(_, e)| !e.meta_records.is_empty()) {
            undo.create_dir_all_tracked(&prep.dest_dir.join(".kb").join("meta"))?;
        }
        for (rel_path, entry) in &prep.entries {
            if !entry.meta_records.is_empty() {
                written_meta_total += append_moved_records(prep, entry, &replaced, outcome, undo)?;
            }
            let dest_md = prep.dest_dir.join(rel_path);
            if !req.in_place || entry.cleaned_bytes != entry.raw_bytes {
                undo.write_file_atomic(&dest_md, &entry.cleaned_bytes)?;
            }
        }
        if !req.in_place || !prep.kb_yaml_unchanged {
            undo.write_file_atomic(&prep.dest_dir.join("kb.yaml"), prep.kb_yaml.as_bytes())?;
        }
    }
    outcome.meta_records_written = written_meta_total;

    if multi_kb {
        if let Some(out_root) = &req.out {
            let refs: Vec<(&str, &Path)> = prepared
                .iter()
                .map(|p| (p.name.as_str(), p.rel_dir.as_path()))
                .collect();
            write_library_toml_entries(&req.source, out_root, &refs, undo)?;
        }
    }
    Ok(())
}
