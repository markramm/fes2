use crate::fs_lock::atomic_write_bytes;
use crate::ops_migrate::PreparedKb;
use crate::ops_migrate_transform::TransformedEntry;
use fes2_model::{EntryId, ErrorCode, FesError, MetaRecord, MigrateOutcome};
use fes2_patch::{encode_meta_jsonl_line, parse_meta_jsonl};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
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
        }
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
    let eid = match EntryId::parse_lenient(&entry.id) {
        Ok(valid) => valid,
        Err(e) => {
            outcome.warnings.push(format!(
                "skipped meta ledger for '{}:{}': {}",
                prep.name, entry.id, e.message
            ));
            return Ok(0);
        }
    };
    let filename = eid.encoded_meta_filename();
    let dest_meta_path = prep.dest_dir.join(".kb").join("meta").join(&filename);
    let src_meta_path = prep.source_dir.join(".kb").join("meta").join(&filename);

    let (existing_raw, mut merged) = if dest_meta_path.is_file() {
        let (raw, mut recs) =
            load_existing_meta_records(&dest_meta_path, prep, &entry.id, outcome)?;
        if prep.source_dir != prep.dest_dir && src_meta_path.is_file() {
            let (_, src_recs) =
                load_existing_meta_records(&src_meta_path, prep, &entry.id, outcome)?;
            let _ = merge_meta_records(&mut recs, &src_recs);
        }
        (raw, recs)
    } else if prep.source_dir != prep.dest_dir && src_meta_path.is_file() {
        load_existing_meta_records(&src_meta_path, prep, &entry.id, outcome)?
    } else {
        (None, Vec::new())
    };

    let (added, updated) = merge_meta_records(&mut merged, &entry.meta_records);
    if existing_raw.is_some() && added == 0 && !updated && dest_meta_path.is_file() {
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
    Ok(added)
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
