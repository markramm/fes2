use crate::library::KbHandle;
use chrono::Utc;
use fes2_model::glob::{is_dir_ignored_by_globs, is_ignored_by_globs};
use fes2_model::{
    render_init_kb_yaml, EntryId, ErrorCode, FeedbackOutcome, FeedbackRequest, FesError,
    InitOutcome, InitRequest, KbSchema,
};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);
const TMP_CREATE_RETRIES: usize = 16;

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

pub(crate) fn atomic_write_str(dest: &Path, content: &str) -> Result<(), FesError> {
    atomic_write_bytes(dest, content.as_bytes())
}

pub(crate) fn atomic_write_bytes(dest: &Path, content: &[u8]) -> Result<(), FesError> {
    let Some(parent) = dest.parent() else {
        return Err(FesError::new(
            ErrorCode::IoError,
            "invalid file destination",
        ));
    };
    let tmp_dir = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        std::fs::create_dir_all(parent).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed creating directory '{}': {e}", parent.display()),
            )
        })?;
        parent
    };
    #[cfg(unix)]
    let existing_perms = std::fs::symlink_metadata(dest)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.permissions());
    let (tmp_path, mut tmp_file) = create_unique_tmp_file(tmp_dir)?;
    let write_res = tmp_file
        .write_all(content)
        .and_then(|()| tmp_file.sync_all());
    drop(tmp_file);
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(FesError::new(
            ErrorCode::IoError,
            format!("failed writing temp file: {e}"),
        ));
    }
    #[cfg(unix)]
    if let Some(perms) = existing_perms {
        if let Err(e) = std::fs::set_permissions(&tmp_path, perms) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(FesError::new(
                ErrorCode::IoError,
                format!("failed preserving permissions on '{}': {e}", dest.display()),
            ));
        }
    }
    std::fs::rename(&tmp_path, dest).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        FesError::new(
            ErrorCode::IoError,
            format!("failed renaming temp file into '{}': {e}", dest.display()),
        )
    })
}

fn generate_tmp_suffix() -> String {
    let mut bytes = [0u8; 16];
    let got_urandom = File::open("/dev/urandom")
        .and_then(|mut f| {
            use std::io::Read;
            f.read_exact(&mut bytes)
        })
        .is_ok();
    if !got_urandom {
        let mut hasher = blake3::Hasher::new();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0u128, |d| d.as_nanos());
        hasher.update(&nanos.to_le_bytes());
        hasher.update(&std::process::id().to_le_bytes());
        let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        hasher.update(&seq.to_le_bytes());
        let hash = hasher.finalize();
        bytes.copy_from_slice(&hash.as_bytes()[..16]);
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(32);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn open_exclusive_tmp(tmp_path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(tmp_path)
}

pub(crate) fn create_unique_tmp_file(tmp_dir: &Path) -> Result<(PathBuf, File), FesError> {
    for _ in 0..TMP_CREATE_RETRIES {
        let suffix = generate_tmp_suffix();
        let tmp_path = tmp_dir.join(format!(".fes2-tmp-{suffix}"));
        match open_exclusive_tmp(&tmp_path) {
            Ok(file) => return Ok((tmp_path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!("failed creating temp file '{}': {e}", tmp_path.display()),
                ));
            }
        }
    }
    Err(FesError::new(
        ErrorCode::IoError,
        format!(
            "failed creating unique temp file in '{}' after {TMP_CREATE_RETRIES} attempts",
            tmp_dir.display()
        ),
    ))
}

pub fn exec_init(req: &InitRequest) -> Result<InitOutcome, FesError> {
    std::fs::create_dir_all(&req.dir).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed creating '{}': {e}", req.dir.display()),
        )
    })?;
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
    atomic_write_str(&kb_yaml_path, &yaml)?;
    std::fs::create_dir_all(req.dir.join(".kb").join("meta"))
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    ensure_gitignore_entry(&req.dir, ".kb/.write.lock")?;
    Ok(InitOutcome {
        library: format!("local-{inferred_name}"),
        kb: inferred_name,
        path: canon_dir.join("kb.yaml").to_string_lossy().into_owned(),
        template: req.template,
        types: schema.types.keys().cloned().collect(),
    })
}

pub(crate) fn ensure_gitignore_entry(kb_dir: &Path, entry: &str) -> Result<(), FesError> {
    let gitignore_path = kb_dir.join(".gitignore");
    let existing = if gitignore_path.exists() {
        std::fs::read_to_string(&gitignore_path).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed reading '{}': {e}", gitignore_path.display()),
            )
        })?
    } else {
        String::new()
    };
    let already_present = existing
        .lines()
        .any(|line| line.trim() == entry || line.trim().trim_start_matches('/') == entry);
    if already_present {
        return Ok(());
    }
    let updated = if existing.is_empty() {
        format!("{entry}\n")
    } else if existing.ends_with('\n') {
        format!("{existing}{entry}\n")
    } else {
        format!("{existing}\n{entry}\n")
    };
    atomic_write_str(&gitignore_path, &updated)
}

pub fn exec_feedback(req: &FeedbackRequest) -> Result<FeedbackOutcome, FesError> {
    std::fs::create_dir_all(&req.dir)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let slug = EntryId::slugify(&req.slug);
    let date_prefix = Utc::now().format("%Y-%m-%d").to_string();
    let filename = format!("{date_prefix}-{slug}.md");
    let path = req.dir.join(&filename);
    let worked = req.worked_well.as_deref().unwrap_or("(none recorded)");
    let md = format!(
        "---\ndate: \"{date_prefix}\"\nslug: {slug}\npersona: {}\n---\n\n# Usability Feedback: {slug}\n\n## Command / Task Context\n\n{}\n\n## Friction Observed\n\n{}\n\n## What Worked Well\n\n{worked}\n",
        req.persona, req.command_context, req.friction
    );
    atomic_write_str(&path, &md)?;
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

pub(crate) fn copy_kb_tree_safe(kb_root: &Path, src: &Path, dst: &Path) -> Result<(), FesError> {
    std::fs::create_dir_all(dst).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed creating '{}': {e}", dst.display()),
        )
    })?;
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
        if fname == ".git" || fname == ".write.lock" {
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
            copy_kb_tree_safe(kb_root, &path, &target)?;
        } else if meta.is_file() {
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
) -> Result<(), FesError> {
    let ctx = NonEntryCopyCtx {
        kb_root,
        src_root,
        ignore_globs,
    };
    copy_non_entry_inner(&ctx, src_root, dst_root)
}

fn copy_non_entry_inner(
    ctx: &NonEntryCopyCtx<'_>,
    cur_src: &Path,
    cur_dst: &Path,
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
                copy_kb_tree_safe(ctx.kb_root, &path, &target)?;
            } else {
                copy_non_entry_inner(ctx, &path, &target)?;
            }
        } else if meta.is_file() {
            if rel == Path::new("kb.yaml") {
                continue;
            }
            let is_md = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md"));
            let copy_md = (cur_src == ctx.src_root && fname.eq_ignore_ascii_case("README.md"))
                || is_ignored_by_globs(ctx.ignore_globs, &rel_str);
            if !is_md || copy_md {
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{atomic_write_bytes, create_unique_tmp_file, open_exclusive_tmp};
    use fes2_model::ErrorCode;
    use tempfile::TempDir;

    #[test]
    fn atomic_write_uses_unpredictable_o_excl_temp_files() {
        let tmp = TempDir::new().unwrap();
        let (p1, f1) = create_unique_tmp_file(tmp.path()).unwrap();
        let (p2, f2) = create_unique_tmp_file(tmp.path()).unwrap();
        drop((f1, f2));
        assert_ne!(p1, p2);
        let name1 = p1.file_name().unwrap().to_str().unwrap();
        assert!(name1.starts_with(".fes2-tmp-"));
        assert_eq!(name1.len(), ".fes2-tmp-".len() + 32);
        let _ = std::fs::remove_file(&p1);
        let _ = std::fs::remove_file(&p2);

        #[cfg(unix)]
        {
            let victim = tmp.path().join("victim.txt");
            std::fs::write(&victim, "untouched").unwrap();
            let predictable = tmp
                .path()
                .join(format!(".fes2-tmp-{}-0", std::process::id()));
            std::os::unix::fs::symlink(&victim, &predictable).unwrap();

            let dest = tmp.path().join("target.md");
            atomic_write_bytes(&dest, b"safe payload").unwrap();
            assert_eq!(std::fs::read_to_string(&dest).unwrap(), "safe payload");
            assert_eq!(std::fs::read_to_string(&victim).unwrap(), "untouched");
        }
    }

    #[test]
    fn atomic_write_cleans_temp_files_on_error_and_refuses_planted_symlinks() {
        let tmp = TempDir::new().unwrap();
        let dir_dest = tmp.path().join("dest-is-dir");
        std::fs::create_dir_all(&dir_dest).unwrap();

        let err = atomic_write_bytes(&dir_dest, b"must-clean-up").unwrap_err();
        assert_eq!(err.code, ErrorCode::IoError);

        let leftovers: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".fes2-tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");

        #[cfg(unix)]
        {
            let victim = tmp.path().join("victim-direct.txt");
            std::fs::write(&victim, "original").unwrap();
            let planted_existing = tmp.path().join(".fes2-tmp-planted-existing");
            std::os::unix::fs::symlink(&victim, &planted_existing).unwrap();
            let err_exist = open_exclusive_tmp(&planted_existing).unwrap_err();
            assert_eq!(err_exist.kind(), std::io::ErrorKind::AlreadyExists);
            assert_eq!(std::fs::read_to_string(&victim).unwrap(), "original");

            let missing_victim = tmp.path().join("victim-dangling.txt");
            let planted_dangling = tmp.path().join(".fes2-tmp-planted-dangling");
            std::os::unix::fs::symlink(&missing_victim, &planted_dangling).unwrap();
            let err_dangle = open_exclusive_tmp(&planted_dangling).unwrap_err();
            assert_eq!(err_dangle.kind(), std::io::ErrorKind::AlreadyExists);
            assert!(!missing_victim.exists());
        }
    }
}
