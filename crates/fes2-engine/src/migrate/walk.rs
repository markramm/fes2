//! Finding the Markdown files a migration covers, and naming them in reports.

use fes2_model::glob::{is_dir_ignored_by_globs, is_ignored_by_globs, is_readme_path};
use fes2_model::{ErrorCode, FesError};
use std::path::{Path, PathBuf};

/// Renders a KB-relative path with `/` separators on every platform, so migrate
/// reports (`skipped`, warnings) are identical on Windows and Unix.
pub(crate) fn rel_display(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if cfg!(windows) {
        raw.replace('\\', "/")
    } else {
        raw.into_owned()
    }
}

pub(crate) fn diff_label(kb_name: &str, rel_path: &Path, multi_kb: bool) -> String {
    let rel_str = rel_path.to_string_lossy().replace('\\', "/");
    if multi_kb {
        format!("{kb_name}/{rel_str}")
    } else {
        rel_str
    }
}

pub(crate) fn collect_markdown_files(
    root: &Path,
    cur: &Path,
    ignore_globs: &[String],
    out: &mut Vec<PathBuf>,
) -> Result<(), FesError> {
    let canon_root = std::fs::canonicalize(root).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed resolving root '{}': {e}", root.display()),
        )
    })?;
    collect_markdown_files_inner(root, &canon_root, cur, ignore_globs, out)
}

fn collect_markdown_files_inner(
    root: &Path,
    canon_root: &Path,
    cur: &Path,
    ignore_globs: &[String],
    out: &mut Vec<PathBuf>,
) -> Result<(), FesError> {
    let rd = std::fs::read_dir(cur).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading directory '{}': {e}", cur.display()),
        )
    })?;
    let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    children.sort();
    for path in children {
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if fname.starts_with('.') {
            continue;
        }
        let meta = std::fs::symlink_metadata(&path).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed inspecting '{}': {e}", path.display()),
            )
        })?;
        if meta.file_type().is_symlink() {
            let escaped = std::fs::canonicalize(&path)
                .map(|c| !c.starts_with(canon_root))
                .unwrap_or(true);
            if escaped {
                return Err(FesError::new(
                    ErrorCode::ValidationFailed,
                    format!(
                        "refusing symlink escaping migration source root: '{}'",
                        path.display()
                    ),
                ));
            }
            continue;
        }
        let rel_str = path
            .strip_prefix(root)
            .ok()
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        if meta.file_type().is_dir() {
            if fname.eq_ignore_ascii_case("_templates")
                || is_dir_ignored_by_globs(ignore_globs, &rel_str)
            {
                continue;
            }
            collect_markdown_files_inner(root, canon_root, &path, ignore_globs, out)?;
        } else if meta.file_type().is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md"))
            && !is_readme_path(&rel_str)
            && !is_ignored_by_globs(ignore_globs, &rel_str)
        {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_path_buf());
            }
        }
    }
    Ok(())
}
