use crate::fs_lock::{atomic_write_bytes, atomic_write_str};
use crate::ops_migrate::PreparedKb;
use crate::ops_migrate_transform::TransformedEntry;
use fes2_model::{EntryId, ErrorCode, FesError, MetaRecord, MigrateOutcome};
use fes2_patch::{encode_meta_jsonl_line, parse_meta_jsonl};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

pub(crate) enum GitWorktreeState {
    Clean,
    Dirty,
    NotAGitRepo(String),
}

pub(crate) fn check_git_worktree_state(dir: &Path) -> GitWorktreeState {
    let inside = match Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
    {
        Ok(out) => out,
        Err(err) => {
            return GitWorktreeState::NotAGitRepo(format!("git unavailable: {err}"));
        }
    };
    if !inside.status.success() || String::from_utf8_lossy(&inside.stdout).trim() != "true" {
        return GitWorktreeState::NotAGitRepo("directory is not inside a git work tree".to_owned());
    }
    if let Ok(ignored) = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["check-ignore", "-q", "."])
        .output()
    {
        if ignored.status.code() == Some(0) {
            return GitWorktreeState::NotAGitRepo(
                "directory is gitignored inside parent git repository".to_owned(),
            );
        }
    }
    let status = match Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["status", "--porcelain"])
        .output()
    {
        Ok(out) => out,
        Err(err) => {
            return GitWorktreeState::NotAGitRepo(format!("git status failed: {err}"));
        }
    };
    if !status.status.success() {
        return GitWorktreeState::NotAGitRepo("git status returned non-zero".to_owned());
    }
    if String::from_utf8_lossy(&status.stdout).trim().is_empty() {
        GitWorktreeState::Clean
    } else {
        GitWorktreeState::Dirty
    }
}

pub(crate) fn copy_existing_meta_files(source_dir: &Path, dest_dir: &Path) -> Result<(), FesError> {
    let src_meta_dir = source_dir.join(".kb").join("meta");
    if !src_meta_dir.is_dir() {
        return Ok(());
    }
    let dst_meta_dir = dest_dir.join(".kb").join("meta");
    std::fs::create_dir_all(&dst_meta_dir).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed creating '{}': {e}", dst_meta_dir.display()),
        )
    })?;
    let rd = std::fs::read_dir(&src_meta_dir).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {e}", src_meta_dir.display()),
        )
    })?;
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    files.sort();
    for path in files {
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !fname.ends_with(".jsonl") || !path.is_file() {
            continue;
        }
        let target = dst_meta_dir.join(fname);
        if !target.exists() {
            std::fs::copy(&path, &target).map_err(|e| {
                FesError::new(
                    ErrorCode::IoError,
                    format!(
                        "failed copying '{}' to '{}': {e}",
                        path.display(),
                        target.display()
                    ),
                )
            })?;
        } else {
            merge_meta_file_paths(&path, &target)?;
        }
    }
    Ok(())
}

fn merge_meta_file_paths(src_path: &Path, dst_path: &Path) -> Result<(), FesError> {
    let src_raw = std::fs::read_to_string(src_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {e}", src_path.display()),
        )
    })?;
    let dst_raw = std::fs::read_to_string(dst_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {e}", dst_path.display()),
        )
    })?;
    let src_recs = parse_meta_jsonl(&src_raw).map_err(|err| {
        FesError::new(
            err.code,
            format!(
                "failed parsing source meta ledger '{}': {}",
                src_path.display(),
                err.message
            ),
        )
    })?;
    let mut dst_recs = parse_meta_jsonl(&dst_raw).map_err(|err| {
        FesError::new(
            err.code,
            format!(
                "failed parsing destination meta ledger '{}': {}",
                dst_path.display(),
                err.message
            ),
        )
    })?;
    let (added, updated) = merge_meta_records(&mut dst_recs, &src_recs);
    if added == 0 && !updated {
        return Ok(());
    }
    let mut buf = String::new();
    for rec in &dst_recs {
        buf.push_str(&encode_meta_jsonl_line(rec)?);
    }
    if buf != dst_raw {
        atomic_write_bytes(dst_path, buf.as_bytes())?;
    }
    Ok(())
}

pub(crate) fn copy_skipped_entries_to_out(
    source_dir: &Path,
    dest_dir: &Path,
    skipped_rel_paths: &[PathBuf],
) -> Result<(), FesError> {
    for rel in skipped_rel_paths {
        let src = source_dir.join(rel);
        if !src.is_file() {
            continue;
        }
        let dst = dest_dir.join(rel);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed creating '{}': {e}", parent.display()),
                )
            })?;
        }
        std::fs::copy(&src, &dst).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!(
                    "failed copying skipped file '{}' to '{}': {e}",
                    src.display(),
                    dst.display()
                ),
            )
        })?;
    }
    Ok(())
}

/// Deterministically merges migrated `MetaRecord`s into `.kb/meta/<encoded-id>.jsonl`,
/// preserving all existing records (including hand-added records) and avoiding duplicates.
pub(crate) fn write_meta_file_merged(
    prep: &PreparedKb,
    entry: &TransformedEntry,
    outcome: &mut MigrateOutcome,
) -> Result<usize, FesError> {
    let eid = EntryId::parse_lenient(&entry.id).map_err(|e| {
        FesError::new(
            e.code,
            format!(
                "refusing to write stripped entry without meta ledger for '{}:{}': {}",
                prep.name, entry.id, e.message
            ),
        )
    })?;
    let filename = eid.encoded_meta_filename();
    let dest_meta_path = prep.dest_dir.join(".kb").join("meta").join(&filename);
    let src_meta_path = prep.source_dir.join(".kb").join("meta").join(&filename);

    let mut src_added = 0usize;
    let mut src_updated = false;
    let (existing_raw, mut merged) = if dest_meta_path.is_file() {
        let (raw, mut recs) =
            load_existing_meta_records(&dest_meta_path, prep, &entry.id, outcome)?;
        if prep.source_dir != prep.dest_dir && src_meta_path.is_file() {
            let (_, src_recs) =
                load_existing_meta_records(&src_meta_path, prep, &entry.id, outcome)?;
            let (sa, su) = merge_meta_records(&mut recs, &src_recs);
            src_added = sa;
            src_updated = su;
        }
        (raw, recs)
    } else if prep.source_dir != prep.dest_dir && src_meta_path.is_file() {
        load_existing_meta_records(&src_meta_path, prep, &entry.id, outcome)?
    } else {
        (None, Vec::new())
    };

    let (added, updated) = merge_meta_records(&mut merged, &entry.meta_records);
    let total_added = src_added + added;
    let any_updated = src_updated || updated;
    if existing_raw.is_some() && total_added == 0 && !any_updated && dest_meta_path.is_file() {
        return Ok(0);
    }

    let mut buf = String::new();
    for rec in &merged {
        buf.push_str(&encode_meta_jsonl_line(rec)?);
    }
    if existing_raw.as_deref() == Some(buf.as_str()) && dest_meta_path.is_file() {
        return Ok(0);
    }
    atomic_write_bytes(&dest_meta_path, buf.as_bytes())?;
    Ok(total_added)
}

fn load_existing_meta_records(
    path: &Path,
    prep: &PreparedKb,
    entry_id: &str,
    outcome: &mut MigrateOutcome,
) -> Result<(Option<String>, Vec<MetaRecord>), FesError> {
    let raw = std::fs::read_to_string(path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {e}", path.display()),
        )
    })?;
    match parse_meta_jsonl(&raw) {
        Ok(records) => Ok((Some(raw), records)),
        Err(err) => {
            outcome.warnings.push(format!(
                "existing meta ledger '{}:{}' had invalid JSONL ({}); preserving valid lines",
                prep.name, entry_id, err.message
            ));
            let mut valid = Vec::new();
            for line in raw.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(rec) = serde_json::from_str::<MetaRecord>(trimmed) {
                    valid.push(rec);
                }
            }
            Ok((Some(raw), valid))
        }
    }
}

fn merge_meta_records(existing: &mut Vec<MetaRecord>, incoming: &[MetaRecord]) -> (usize, bool) {
    let mut id_index: BTreeMap<String, usize> = BTreeMap::new();
    let mut fp_index: BTreeMap<String, usize> = BTreeMap::new();
    for (idx, rec) in existing.iter().enumerate() {
        id_index.insert(rec.id.clone(), idx);
        if rec.author == "fes-migrate" {
            fp_index.insert(migrated_record_fingerprint(rec), idx);
        }
    }

    let mut added = 0usize;
    let mut updated = false;
    for rec in incoming {
        let fp = migrated_record_fingerprint(rec);
        let found = id_index.get(&rec.id).copied().or_else(|| {
            (rec.author == "fes-migrate")
                .then(|| fp_index.get(&fp).copied())
                .flatten()
        });

        if let Some(pos) = found {
            if existing[pos].value_hash != rec.value_hash && rec.value_hash.is_some() {
                existing[pos].value_hash = rec.value_hash.clone();
                updated = true;
            }
            continue;
        }

        let new_idx = existing.len();
        id_index.insert(rec.id.clone(), new_idx);
        if rec.author == "fes-migrate" {
            fp_index.insert(fp, new_idx);
        }
        existing.push(rec.clone());
        added += 1;
    }
    (added, updated)
}

fn migrated_record_fingerprint(rec: &MetaRecord) -> String {
    let payload = serde_json::json!({
        "author": rec.author,
        "kind": rec.kind,
        "target": rec.target,
        "quote": rec.quote,
        "source_ref": rec.source_ref,
        "scope": rec.scope,
        "verdict": rec.verdict,
        "resolved": rec.resolved,
        "supersedes": rec.supersedes,
        "data": rec.data,
        "note": rec.note,
    });
    blake3::hash(payload.to_string().as_bytes())
        .to_hex()
        .to_string()
}

pub(crate) fn infer_single_kb_name(kb_dir: &Path, override_name: Option<&str>) -> String {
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

pub(crate) fn validate_contained_rel_dir(raw: &str, label: &str) -> Result<PathBuf, FesError> {
    let has_drive =
        raw.len() >= 2 && raw.as_bytes()[0].is_ascii_alphabetic() && raw.as_bytes()[1] == b':';
    if raw.contains('\0')
        || raw.contains('\\')
        || raw.chars().any(char::is_control)
        || raw == "~"
        || raw.starts_with("~/")
        || has_drive
        || raw.starts_with('/')
        || Path::new(raw).is_absolute()
    {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("{label} must be a relative path contained within the root"),
        ));
    }
    let mut clean = PathBuf::new();
    for comp in Path::new(raw).components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => clean.push(seg),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("{label} escapes root via forbidden path component"),
                ));
            }
        }
    }
    Ok(clean)
}

pub(crate) fn check_ancestors_contained(
    root: &Path,
    canon_root: &Path,
    target: &Path,
    label: &str,
) -> Result<(), FesError> {
    let mut cur = Some(target);
    while let Some(path) = cur {
        if std::fs::symlink_metadata(path).is_ok() {
            let canon = std::fs::canonicalize(path).map_err(|e| {
                FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!(
                        "{label} resolves to broken or escaping symlink '{}': {e}",
                        path.display()
                    ),
                )
            })?;
            if !canon.starts_with(canon_root) {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!(
                        "{label} escapes root '{}' via '{}'",
                        canon_root.display(),
                        path.display()
                    ),
                ));
            }
            break;
        }
        if path == root {
            break;
        }
        cur = path.parent();
    }
    Ok(())
}

pub(crate) fn resolve_contained_source_dir(
    source_root: &Path,
    raw_rel: &str,
    kb_key: &str,
) -> Result<(PathBuf, PathBuf), FesError> {
    let label = format!("KB '{kb_key}' path '{raw_rel}' in .fes2-library.toml");
    let clean_rel = validate_contained_rel_dir(raw_rel, &label)?;
    let canon_root = std::fs::canonicalize(source_root).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!(
                "failed resolving source root '{}': {e}",
                source_root.display()
            ),
        )
    })?;
    let source_dir = if clean_rel.as_os_str().is_empty() {
        source_root.to_path_buf()
    } else {
        source_root.join(&clean_rel)
    };
    check_ancestors_contained(source_root, &canon_root, &source_dir, &label)?;
    Ok((clean_rel, source_dir))
}

pub(crate) fn resolve_contained_dest_dir(
    out_root: &Path,
    rel_dir: &Path,
    kb_name: &str,
) -> Result<PathBuf, FesError> {
    let label = format!("migration destination for KB '{kb_name}'");
    let rel_str = rel_dir.to_str().ok_or_else(|| {
        FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("{label} contains non-UTF-8 path"),
        )
    })?;
    let clean_rel = validate_contained_rel_dir(rel_str, &label)?;
    let dest_dir = if clean_rel.as_os_str().is_empty() {
        out_root.to_path_buf()
    } else {
        out_root.join(&clean_rel)
    };
    if std::fs::symlink_metadata(out_root).is_ok() {
        let canon_out = std::fs::canonicalize(out_root).map_err(|e| {
            FesError::new(
                ErrorCode::OutsideKbRoot,
                format!("failed resolving output root '{}': {e}", out_root.display()),
            )
        })?;
        check_ancestors_contained(out_root, &canon_out, &dest_dir, &label)?;
    }
    Ok(dest_dir)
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
    let mut root = toml::map::Map::new();
    root.insert("library".to_owned(), toml::Value::String(lib_name));
    let mut kbs_tbl = toml::map::Map::new();
    for (name, rel_dir) in kbs {
        let rel = if rel_dir.as_os_str().is_empty() {
            (*name).to_owned()
        } else {
            rel_dir.to_string_lossy().replace('\\', "/")
        };
        let mut entry = toml::map::Map::new();
        entry.insert("path".to_owned(), toml::Value::String(rel));
        kbs_tbl.insert((*name).to_owned(), toml::Value::Table(entry));
    }
    root.insert("kbs".to_owned(), toml::Value::Table(kbs_tbl));
    let out = toml::to_string_pretty(&toml::Value::Table(root)).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed serializing .fes2-library.toml: {e}"),
        )
    })?;
    atomic_write_str(&out_root.join(".fes2-library.toml"), &out)
}

pub(crate) fn filter_unencodable_meta_entries(
    kb_name: &str,
    entries: &mut Vec<(PathBuf, TransformedEntry)>,
    skipped_paths: &mut Vec<PathBuf>,
    outcome: &mut MigrateOutcome,
    migrated_ids: &mut BTreeSet<(String, String)>,
) {
    let mut kept = Vec::with_capacity(entries.len());
    for (rel_path, entry) in entries.drain(..) {
        if !entry.meta_records.is_empty() {
            if let Err(err) = EntryId::parse_lenient(&entry.id) {
                outcome
                    .skipped
                    .push(format!("{kb_name}:{}", rel_path.display()));
                outcome.warnings.push(format!(
                    "skipped '{kb_name}:{}': cannot encode meta ledger for id '{}': {}",
                    rel_path.display(),
                    entry.id,
                    err.message
                ));
                outcome.frontmatter_bytes_before = outcome
                    .frontmatter_bytes_before
                    .saturating_sub(entry.fm_bytes_before);
                outcome.frontmatter_bytes_after = outcome
                    .frontmatter_bytes_after
                    .saturating_sub(entry.fm_bytes_after);
                outcome.meta_records_written = outcome
                    .meta_records_written
                    .saturating_sub(entry.meta_records.len());
                outcome.tier3_downgrades = outcome
                    .tier3_downgrades
                    .saturating_sub(entry.tier3_downgrades);
                outcome.yaml_aliases_resolved = outcome
                    .yaml_aliases_resolved
                    .saturating_sub(entry.yaml_aliases_resolved);
                outcome.relations_normalized = outcome
                    .relations_normalized
                    .saturating_sub(entry.relations_normalized);
                migrated_ids.remove(&(kb_name.to_owned(), entry.id));
                skipped_paths.push(rel_path);
                continue;
            }
        }
        kept.push((rel_path, entry));
    }
    *entries = kept;
}
