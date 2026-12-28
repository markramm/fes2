//! Checks that a path given to `fes commit` stays inside the KB root, following symlinks one hop
//! at a time.
//!
//! A path whose file was deleted passes, so the deletion can be committed.

use fes2_model::{ErrorCode, FesError};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

const MAX_SYMLINK_HOPS: usize = 16;

fn lexically_clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push(comp);
                }
            }
            Component::Normal(_) | Component::RootDir | Component::Prefix(_) => out.push(comp),
        }
    }
    out
}

fn canonicalize_deepest_existing_prefix(path: &Path) -> Result<PathBuf, FesError> {
    let cleaned = lexically_clean(path);
    let mut suffix: Vec<OsString> = Vec::new();
    let mut cur = cleaned.as_path();

    loop {
        if cur.exists() {
            let mut resolved = std::fs::canonicalize(cur).map_err(|e| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed canonicalizing '{}': {e}", cur.display()),
                )
            })?;
            for seg in suffix.into_iter().rev() {
                resolved.push(seg);
            }
            return Ok(resolved);
        }
        let Some(name) = cur.file_name() else {
            return Ok(cleaned);
        };
        let Some(parent) = cur.parent() else {
            return Ok(cleaned);
        };
        suffix.push(name.to_os_string());
        cur = parent;
    }
}

fn resolve_dangling_symlink_step(
    kb_canon: &Path,
    cur: &Path,
    next: &Path,
    rel_in_kb: &str,
    remaining: &mut VecDeque<OsString>,
) -> Result<PathBuf, FesError> {
    let target = std::fs::read_link(next).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading symlink '{}': {e}", next.display()),
        )
    })?;
    let combined = if target.is_absolute() {
        target
    } else {
        cur.join(target)
    };
    let resolved = canonicalize_deepest_existing_prefix(&combined)?;
    if !resolved.starts_with(kb_canon) {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!(
                "commit target '{rel_in_kb}' resolves via symlink outside KB root ('{}')",
                resolved.display()
            ),
        ));
    }
    let rel_tail = resolved.strip_prefix(kb_canon).map_err(|_| {
        FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("commit target '{rel_in_kb}' resolves outside KB root"),
        )
    })?;
    let mut prefix_segs: Vec<OsString> = Vec::new();
    for comp in rel_tail.components() {
        match comp {
            Component::Normal(s) => prefix_segs.push(s.to_os_string()),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("commit target '{rel_in_kb}' resolves outside KB root"),
                ));
            }
        }
    }
    for seg in prefix_segs.into_iter().rev() {
        remaining.push_front(seg);
    }
    Ok(kb_canon.to_path_buf())
}

pub(crate) fn ensure_path_within_kb(kb_canon: &Path, rel_in_kb: &str) -> Result<(), FesError> {
    let rel = Path::new(rel_in_kb);
    let mut remaining: VecDeque<OsString> = VecDeque::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => remaining.push_back(seg.to_os_string()),
            Component::CurDir
            | Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!(
                        "commit target '{rel_in_kb}' is not a relative path inside the KB root"
                    ),
                ));
            }
        }
    }
    if remaining.is_empty() {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            "commit target path cannot be empty",
        ));
    }

    let mut cur = kb_canon.to_path_buf();
    let mut hops = 0usize;

    while let Some(seg) = remaining.pop_front() {
        let next = cur.join(&seg);
        match std::fs::symlink_metadata(&next) {
            Ok(meta) if meta.file_type().is_symlink() => {
                hops += 1;
                if hops > MAX_SYMLINK_HOPS {
                    return Err(FesError::new(
                        ErrorCode::OutsideKbRoot,
                        format!(
                            "commit target '{rel_in_kb}' exceeded maximum symlink hops ({MAX_SYMLINK_HOPS})"
                        ),
                    ));
                }
                match std::fs::canonicalize(&next) {
                    Ok(canon) if canon.starts_with(kb_canon) => {
                        cur = canon;
                    }
                    Ok(canon) => {
                        return Err(FesError::new(
                            ErrorCode::OutsideKbRoot,
                            format!(
                                "commit target '{rel_in_kb}' resolves via symlink outside KB root ('{}')",
                                canon.display()
                            ),
                        ));
                    }
                    Err(err) if err.kind() == ErrorKind::NotFound => {
                        cur = resolve_dangling_symlink_step(
                            kb_canon,
                            &cur,
                            &next,
                            rel_in_kb,
                            &mut remaining,
                        )?;
                    }
                    Err(err) => {
                        return Err(FesError::new(
                            ErrorCode::OutsideKbRoot,
                            format!(
                                "commit target '{rel_in_kb}' symlink cannot be safely resolved: {err}"
                            ),
                        ));
                    }
                }
            }
            Ok(_) => {
                cur = next;
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                cur = next;
            }
            Err(err) => {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!("failed inspecting '{}': {err}", next.display()),
                ));
            }
        }
    }

    if !cur.starts_with(kb_canon) {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!(
                "commit target '{rel_in_kb}' resolves outside KB root ('{}')",
                cur.display()
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::ensure_path_within_kb;
    use fes2_model::ErrorCode;
    use tempfile::TempDir;

    #[test]
    fn rejects_traversal_and_allows_deleted_paths_inside_kb() {
        let tmp = TempDir::new().unwrap();
        let kb = tmp.path().join("kb");
        std::fs::create_dir_all(kb.join("notes")).unwrap();
        let kb_canon = std::fs::canonicalize(&kb).unwrap();

        assert!(ensure_path_within_kb(&kb_canon, "notes/deleted.md").is_ok());
        assert!(ensure_path_within_kb(&kb_canon, "removed_dir/sub/deleted.md").is_ok());
        assert_eq!(
            ensure_path_within_kb(&kb_canon, "../outside.md")
                .unwrap_err()
                .code,
            ErrorCode::OutsideKbRoot
        );
        assert_eq!(
            ensure_path_within_kb(&kb_canon, "/etc/passwd")
                .unwrap_err()
                .code,
            ErrorCode::OutsideKbRoot
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_multi_hop_dangling_symlinks_loops_and_dangling_parents() {
        let tmp = TempDir::new().unwrap();
        let kb = tmp.path().join("kb");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(kb.join("notes")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let kb_canon = std::fs::canonicalize(&kb).unwrap();

        // 2-hop dangling chain escaping KB: hop1 -> hop2 -> /outside/missing.md
        std::os::unix::fs::symlink(outside.join("missing.md"), kb.join("notes/hop2.md")).unwrap();
        std::os::unix::fs::symlink("hop2.md", kb.join("notes/hop1.md")).unwrap();
        assert_eq!(
            ensure_path_within_kb(&kb_canon, "notes/hop1.md")
                .unwrap_err()
                .code,
            ErrorCode::OutsideKbRoot
        );

        // Dangling parent symlink escaping KB: bad_dir -> /outside/nonexistent_dir
        std::os::unix::fs::symlink(outside.join("nonexistent_dir"), kb.join("bad_dir")).unwrap();
        assert_eq!(
            ensure_path_within_kb(&kb_canon, "bad_dir/entry.md")
                .unwrap_err()
                .code,
            ErrorCode::OutsideKbRoot
        );

        // Symlink loop inside KB fails closed
        std::os::unix::fs::symlink("loop_b.md", kb.join("notes/loop_a.md")).unwrap();
        std::os::unix::fs::symlink("loop_a.md", kb.join("notes/loop_b.md")).unwrap();
        assert_eq!(
            ensure_path_within_kb(&kb_canon, "notes/loop_a.md")
                .unwrap_err()
                .code,
            ErrorCode::OutsideKbRoot
        );
    }
}
