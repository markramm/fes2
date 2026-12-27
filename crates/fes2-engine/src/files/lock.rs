pub(crate) use crate::files::atomic::{
    atomic_write_bytes, atomic_write_str, create_unique_tmp_file, sync_dir,
};
use crate::library::{KbHandle, LibraryContext};
use crate::undo_log::UndoLog;
use chrono::Utc;
use fes2_model::glob::{is_dir_ignored_by_globs, is_ignored_by_globs, is_readme_path};
use fes2_model::{
    render_init_kb_yaml, EntryId, ErrorCode, FeedbackOutcome, FeedbackRequest, FesError,
    InitOutcome, InitRequest, KbSchema,
};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

pub(crate) struct KbWriteLock {
    file: File,
}

impl KbWriteLock {
    pub(crate) fn acquire(handle: &KbHandle) -> Result<Self, FesError> {
        let kb_meta_dir = handle.root_dir().join(".kb");
        std::fs::create_dir_all(&kb_meta_dir).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed creating '{}': {e}", kb_meta_dir.display()),
            )
        })?;
        let lock_path = kb_meta_dir.join(".write.lock");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed opening lockfile '{}': {e}", lock_path.display()),
                )
            })?;
        file.lock().map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed acquiring KB write lock: {e}"),
            )
        })?;
        let kb_tmp_dir = kb_meta_dir.join(".tmp");
        if kb_tmp_dir.is_dir() {
            crate::write::paths::cleanup_stale_tmp_files_in_dir(&kb_tmp_dir);
        }
        Ok(Self { file })
    }
}

impl Drop for KbWriteLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

pub(crate) struct ConfigWriteLock {
    file: File,
}

impl ConfigWriteLock {
    pub(crate) fn acquire(config_path: &Path) -> Result<Self, FesError> {
        let parent = config_path.parent().unwrap_or_else(|| Path::new("."));
        let lock_dir = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            std::fs::create_dir_all(parent).map_err(|e| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed creating '{}': {e}", parent.display()),
                )
            })?;
            parent
        };
        let fname = config_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("config.toml");
        let lock_path = lock_dir.join(format!("{fname}.lock"));
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed opening lockfile '{}': {e}", lock_path.display()),
                )
            })?;
        file.lock().map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed acquiring config write lock: {e}"),
            )
        })?;
        Ok(Self { file })
    }
}

impl Drop for ConfigWriteLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

pub fn exec_init(req: &InitRequest) -> Result<InitOutcome, FesError> {
    let mut undo = UndoLog::new();
    match exec_init_tracked(req, &mut undo) {
        Ok(outcome) => {
            undo.commit();
            Ok(outcome)
        }
        Err(err) => Err(undo.attach_rollback_to_error(err)),
    }
}

fn exec_init_tracked(req: &InitRequest, undo: &mut UndoLog) -> Result<InitOutcome, FesError> {
    undo.create_dir_all_tracked(&req.dir)?;
    let kb_yaml_path = req.dir.join("kb.yaml");
    if kb_yaml_path.exists() {
        return Err(FesError::new(
            ErrorCode::DuplicateId,
            format!("'{}' already exists", kb_yaml_path.display()),
        ));
    }
    let canon_dir = std::fs::canonicalize(&req.dir).unwrap_or_else(|_| req.dir.clone());
    let inferred_name = req.name.clone().unwrap_or_else(|| {
        canon_dir
            .file_name()
            .and_then(|n| n.to_str())
            .map(EntryId::slugify)
            .unwrap_or_else(|| "kb".to_owned())
    });
    let yaml = render_init_kb_yaml(&inferred_name, req.template);
    let schema = KbSchema::parse_yaml(&yaml)?;
    undo.write_file_atomic(&kb_yaml_path, yaml.as_bytes())?;
    undo.create_dir_all_tracked(&req.dir.join(".kb").join("meta"))?;
    ensure_kb_gitignore_entries_tracked(&req.dir, undo)?;
    Ok(InitOutcome {
        library: format!("local-{inferred_name}"),
        kb: inferred_name,
        path: canon_dir.join("kb.yaml").to_string_lossy().into_owned(),
        template: req.template,
        types: schema.types.keys().cloned().collect(),
    })
}

const KB_GITIGNORE_ENTRIES: [&str; 5] = [
    ".kb/.write.lock",
    ".kb/.tmp/",
    ".kb/.pending-delete/",
    ".fes2-tmp-*",
    ".fes2-asset-tmp-*",
];

/// Ensures standard FeS2 lock/temp/journal ignore patterns exist in `<kb_dir>/.gitignore`.
pub fn ensure_kb_gitignore_entries(kb_dir: &Path) -> Result<(), FesError> {
    if let Some((gitignore_path, updated)) = build_updated_gitignore(kb_dir)? {
        atomic_write_str(&gitignore_path, &updated)?;
    }
    Ok(())
}

pub(crate) fn ensure_kb_gitignore_entries_tracked(
    kb_dir: &Path,
    undo: &mut UndoLog,
) -> Result<(), FesError> {
    if let Some((gitignore_path, updated)) = build_updated_gitignore(kb_dir)? {
        undo.write_file_atomic(&gitignore_path, updated.as_bytes())?;
    }
    Ok(())
}

fn build_updated_gitignore(kb_dir: &Path) -> Result<Option<(PathBuf, String)>, FesError> {
    let gitignore_path = kb_dir.join(".gitignore");
    let existing = match std::fs::symlink_metadata(&gitignore_path) {
        Ok(meta) => {
            if !meta.is_file() {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!("expected regular file at '{}'", gitignore_path.display()),
                ));
            }
            std::fs::read_to_string(&gitignore_path).map_err(|e| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed reading '{}': {e}", gitignore_path.display()),
                )
            })?
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => {
            return Err(FesError::new(
                ErrorCode::IoError,
                format!("failed inspecting '{}': {err}", gitignore_path.display()),
            ));
        }
    };
    let mut updated = existing.clone();
    let mut changed = false;
    for entry in KB_GITIGNORE_ENTRIES {
        let already_present = updated
            .lines()
            .any(|line| line.trim() == entry || line.trim().trim_start_matches('/') == entry);
        if already_present {
            continue;
        }
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated.push_str(entry);
        updated.push('\n');
        changed = true;
    }
    Ok(changed.then_some((gitignore_path, updated)))
}

pub(crate) fn reject_feedback_into_read_only_mount(
    ctx: &LibraryContext,
    dir: &Path,
) -> Result<(), FesError> {
    let resolved = resolve_path_for_containment(dir);
    for handle in ctx.handles() {
        if !handle.is_read_only() {
            continue;
        }
        let canon_root = std::fs::canonicalize(handle.root_dir())
            .unwrap_or_else(|_| handle.root_dir().to_path_buf());
        if resolved == canon_root || resolved.starts_with(&canon_root) {
            return Err(FesError::new(
                ErrorCode::PermissionDenied,
                format!(
                    "knowledge base '{}' is read_only; permission 'write' denied for feedback target '{}'",
                    handle.name(),
                    dir.display()
                ),
            ));
        }
    }
    Ok(())
}

fn resolve_path_for_containment(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let mut cur = PathBuf::new();
    for comp in abs.components() {
        match comp {
            std::path::Component::Prefix(p) => cur.push(p.as_os_str()),
            std::path::Component::RootDir => cur.push(comp.as_os_str()),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if cur.exists() {
                    if let Ok(canon) = std::fs::canonicalize(&cur) {
                        cur = canon;
                    }
                }
                cur.pop();
            }
            std::path::Component::Normal(seg) => {
                cur.push(seg);
                if cur.exists() {
                    if let Ok(canon) = std::fs::canonicalize(&cur) {
                        cur = canon;
                    }
                }
            }
        }
    }
    cur
}

pub fn exec_feedback(req: &FeedbackRequest) -> Result<FeedbackOutcome, FesError> {
    std::fs::create_dir_all(&req.dir)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let base_slug = EntryId::slugify(&req.slug);
    let date_prefix = Utc::now().format("%Y-%m-%d").to_string();
    let worked = req.worked_well.as_deref().unwrap_or("(none recorded)");
    let mut attempt = 1u32;
    let (slug, path) = loop {
        let slug = if attempt == 1 {
            base_slug.clone()
        } else {
            format!("{base_slug}-{attempt}")
        };
        let filename = format!("{date_prefix}-{slug}.md");
        let path = req.dir.join(&filename);
        let md = format!(
            "---\ndate: \"{date_prefix}\"\nslug: {slug}\npersona: {}\n---\n\n# Usability Feedback: {slug}\n\n## Command / Task Context\n\n{}\n\n## Friction Observed\n\n{}\n\n## What Worked Well\n\n{worked}\n",
            req.persona, req.command_context, req.friction
        );
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                use std::io::Write;
                if let Err(e) = file.write_all(md.as_bytes()).and_then(|()| file.sync_all()) {
                    let _ = std::fs::remove_file(&path);
                    return Err(FesError::new(ErrorCode::IoError, e.to_string()));
                }
                break (slug, path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                attempt = attempt.checked_add(1).ok_or_else(|| {
                    FesError::new(
                        ErrorCode::IoError,
                        format!(
                            "exhausted feedback filename suffixes for '{date_prefix}-{base_slug}'"
                        ),
                    )
                })?;
            }
            Err(e) => return Err(FesError::new(ErrorCode::IoError, e.to_string())),
        }
    };
    Ok(FeedbackOutcome {
        path: path.to_string_lossy().into_owned(),
        slug,
    })
}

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
