//! `fes cache gc`: removes index databases whose KB folder is gone.

use crate::library::cache::resolve_cache_dir_path;
use fes2_index::inspect_cache_db_kb_roots;
use fes2_model::{CacheGcEntry, CacheGcOutcome, CacheGcRequest, ErrorCode, FesError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const COMPANION_SUFFIXES: &[&str] = &["-wal", "-shm", "-journal"];

pub(crate) fn exec_cache_gc(
    cache_dir_override: Option<&Path>,
    req: &CacheGcRequest,
) -> Result<CacheGcOutcome, FesError> {
    let (cache_dir, _) = resolve_cache_dir_path(cache_dir_override)?;
    let mut outcome = CacheGcOutcome {
        cache_dir: cache_dir.display().to_string(),
        dry_run: req.dry_run,
        scanned_dbs: 0,
        kept_dbs: 0,
        removed_dbs: 0,
        removed_files: 0,
        reclaimed_bytes: 0,
        removed: Vec::new(),
    };
    if !cache_dir.exists() {
        return Ok(outcome);
    }
    if !cache_dir.is_dir() {
        return Err(FesError::new(
            ErrorCode::IoError,
            format!("cache path '{}' is not a directory", cache_dir.display()),
        ));
    }

    let mut entries: Vec<PathBuf> = std::fs::read_dir(&cache_dir)
        .map_err(|err| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed reading cache dir '{}': {err}", cache_dir.display()),
            )
        })?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    entries.sort();

    for path in entries {
        process_cache_candidate(&cache_dir, &path, req.dry_run, &mut outcome)?;
    }

    Ok(outcome)
}

fn process_cache_candidate(
    cache_dir: &Path,
    path: &Path,
    dry_run: bool,
    outcome: &mut CacheGcOutcome,
) -> Result<(), FesError> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok(());
    }
    let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
        return Ok(());
    };
    if fname == "leases.db" || !fname.ends_with(".db") {
        return Ok(());
    }
    let Some(roots) = inspect_cache_db_kb_roots(path) else {
        return Ok(());
    };
    outcome.scanned_dbs += 1;
    if roots.is_empty() || !roots.iter().all(|root| is_root_known_missing(root)) {
        outcome.kept_dbs += 1;
        return Ok(());
    }

    let mut total_bytes = meta.len();
    let mut companion_paths = Vec::new();
    let mut companion_names = Vec::new();
    for suffix in COMPANION_SUFFIXES {
        let comp_name = format!("{fname}{suffix}");
        let comp_path = cache_dir.join(&comp_name);
        if let Ok(cmeta) = std::fs::symlink_metadata(&comp_path) {
            if !cmeta.file_type().is_symlink() && cmeta.is_file() {
                total_bytes = total_bytes.saturating_add(cmeta.len());
                companion_paths.push(comp_path);
                companion_names.push(comp_name);
            }
        }
    }

    if !dry_run {
        remove_file_if_present(path)?;
        for comp in &companion_paths {
            remove_file_if_present(comp)?;
        }
    }

    outcome.removed_dbs += 1;
    outcome.removed_files += 1 + companion_paths.len();
    outcome.reclaimed_bytes = outcome.reclaimed_bytes.saturating_add(total_bytes);
    outcome.removed.push(CacheGcEntry {
        path: path.display().to_string(),
        bytes: total_bytes,
        missing_roots: roots.into_iter().map(|r| r.display().to_string()).collect(),
        companion_files: companion_names,
    });
    Ok(())
}

/// Returns `true` ONLY when the KB root is proven missing (`NotFound`) or no longer a directory.
/// `PermissionDenied` (e.g. chmod 000 / `--from-index` KBs) and other transient I/O errors are
/// treated conservatively as live ("keep") so `cache gc` never deletes an inaccessible live KB's DB.
fn is_root_known_missing(root: &Path) -> bool {
    match std::fs::metadata(root) {
        Ok(meta) => !meta.is_dir(),
        Err(err) => err.kind() == ErrorKind::NotFound,
    }
}

fn remove_file_if_present(path: &Path) -> Result<(), FesError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(FesError::new(
            ErrorCode::IoError,
            format!("failed removing '{}': {err}", path.display()),
        )),
    }
}
