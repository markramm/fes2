//! Copying a KB tree, or only its non-entry files, to a new directory.
//!
//! Symlinks are never copied. One that points outside the KB root stops the copy with an error.

use crate::undo_log::UndoLog;
use fes2_model::glob::{is_dir_ignored_by_globs, is_ignored_by_globs, is_readme_path};
use fes2_model::{ErrorCode, FesError};
use std::path::{Path, PathBuf};

pub(crate) fn validate_out_not_nested_in_source(source: &Path, out: &Path) -> Result<(), FesError> {
    let canon_src = std::fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
    let abs_out = if out.exists() {
        std::fs::canonicalize(out).unwrap_or_else(|_| out.to_path_buf())
    } else if let Some(parent) = out.parent().filter(|p| p.exists()) {
        let canon_parent = std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        match out.file_name() {
            Some(name) => canon_parent.join(name),
            None => canon_parent,
        }
    } else {
        out.to_path_buf()
    };
    if abs_out == canon_src || abs_out.starts_with(&canon_src) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "--out '{}' cannot be the same as or nested inside source '{}'",
                out.display(),
                source.display()
            ),
        )
        .with_suggestion("Use a sibling/external output directory or pass --in-place."));
    }
    Ok(())
}

pub(crate) fn copy_kb_tree_safe(
    kb_root: &Path,
    src: &Path,
    dst: &Path,
    undo: Option<&mut UndoLog>,
) -> Result<(), FesError> {
    let mut undo = undo;
    if let Some(log) = undo.as_deref_mut() {
        log.create_dir_all_tracked(dst)?;
    } else {
        std::fs::create_dir_all(dst).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed creating '{}': {e}", dst.display()),
            )
        })?;
    }
    let rd = std::fs::read_dir(src).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {e}", src.display()),
        )
    })?;
    let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    children.sort();
    for path in children {
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if matches!(fname, ".git" | ".write.lock" | ".tmp" | ".pending-delete") {
            continue;
        }
        let meta = std::fs::symlink_metadata(&path).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed inspecting '{}': {e}", path.display()),
            )
        })?;
        if meta.file_type().is_symlink() {
            let canon = std::fs::canonicalize(&path).map_err(|e| {
                FesError::new(
                    ErrorCode::ValidationFailed,
                    format!(
                        "broken symlink '{}' outside safe KB tree: {e}",
                        path.display()
                    ),
                )
            })?;
            if !canon.starts_with(kb_root) {
                return Err(FesError::new(
                    ErrorCode::ValidationFailed,
                    format!(
                        "refusing symlink '{}' escaping KB root '{}'",
                        path.display(),
                        kb_root.display()
                    ),
                ));
            }
            continue;
        }
        let target = dst.join(fname);
        if meta.is_dir() {
            copy_kb_tree_safe(kb_root, &path, &target, undo.as_deref_mut())?;
        } else if meta.is_file() {
            if let Some(log) = undo.as_deref_mut() {
                log.copy_file_tracked(&path, &target)?;
            } else {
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
    }
    Ok(())
}

struct NonEntryCopyCtx<'a> {
    kb_root: &'a Path,
    src_root: &'a Path,
    ignore_globs: &'a [String],
}

pub(crate) fn copy_non_entry_files(
    kb_root: &Path,
    src_root: &Path,
    dst_root: &Path,
    ignore_globs: &[String],
    undo: Option<&mut UndoLog>,
) -> Result<(), FesError> {
    let ctx = NonEntryCopyCtx {
        kb_root,
        src_root,
        ignore_globs,
    };
    copy_non_entry_inner(&ctx, src_root, dst_root, undo)
}

fn copy_non_entry_inner(
    ctx: &NonEntryCopyCtx<'_>,
    cur_src: &Path,
    cur_dst: &Path,
    mut undo: Option<&mut UndoLog>,
) -> Result<(), FesError> {
    let rd = std::fs::read_dir(cur_src).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {e}", cur_src.display()),
        )
    })?;
    let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    children.sort();
    for path in children {
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if fname == ".git" || fname == ".kb" || fname == ".write.lock" {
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
                .map(|c| !c.starts_with(ctx.kb_root))
                .unwrap_or(true);
            if escaped {
                return Err(FesError::new(
                    ErrorCode::ValidationFailed,
                    format!(
                        "refusing symlink '{}' escaping KB root '{}'",
                        path.display(),
                        ctx.kb_root.display()
                    ),
                ));
            }
            continue;
        }
        let rel = path.strip_prefix(ctx.src_root).unwrap_or(&path);
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let target = cur_dst.join(fname);
        if meta.is_dir() {
            if fname.eq_ignore_ascii_case("_templates")
                || is_dir_ignored_by_globs(ctx.ignore_globs, &rel_str)
            {
                copy_kb_tree_safe(ctx.kb_root, &path, &target, undo.as_deref_mut())?;
            } else {
                copy_non_entry_inner(ctx, &path, &target, undo.as_deref_mut())?;
            }
        } else if meta.is_file() {
            if rel == Path::new("kb.yaml") {
                continue;
            }
            let is_md = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md"));
            let copy_md =
                is_readme_path(&rel_str) || is_ignored_by_globs(ctx.ignore_globs, &rel_str);
            if !is_md || copy_md {
                if let Some(log) = undo.as_deref_mut() {
                    log.copy_file_tracked(&path, &target)?;
                } else {
                    if let Some(parent) = target.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| {
                            FesError::new(
                                ErrorCode::IoError,
                                format!("failed creating '{}': {e}", parent.display()),
                            )
                        })?;
                    }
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
        }
    }
    Ok(())
}
