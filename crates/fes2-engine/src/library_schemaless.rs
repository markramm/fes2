//! Schema-less KB detection and naming helpers (Format-1 Markdown directories with no `kb.yaml`).

use fes2_model::EntryId;
use std::path::Path;

const MAX_SCAN_DEPTH: usize = 4;
const MAX_SCAN_ENTRIES: usize = 500;

/// Derives a safe KB name from a directory's basename when `kb.yaml` is absent or omits `name:`.
pub(crate) fn derive_kb_name_from_dir(kb_dir: &Path) -> String {
    kb_dir
        .file_name()
        .and_then(|s| s.to_str())
        .map(EntryId::slugify)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "default".to_owned())
}

/// Returns `true` when `kb_dir` is a readable KB root (either has a readable `kb.yaml` or is a
/// readable directory for a schema-less Format-1 KB).
pub(crate) fn is_readable_kb_dir(kb_dir: &Path) -> bool {
    let schema_path = kb_dir.join("kb.yaml");
    match std::fs::symlink_metadata(&schema_path) {
        Ok(_) => schema_path.is_file() && std::fs::File::open(&schema_path).is_ok(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            kb_dir.is_dir() && std::fs::read_dir(kb_dir).is_ok()
        }
        Err(_) => false,
    }
}

/// Returns `true` when `dir` directly or recursively contains at least one non-hidden KB Markdown
/// file (excluding root `README.md`, `_templates`, `target`, `node_modules`, symlinks, and child
/// directories that declare their own `kb.yaml` or `.fes2-library.toml`).
pub(crate) fn dir_contains_kb_markdown_files(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let mut visited = 0usize;
    scan_for_kb_md(dir, dir, 0, &mut visited)
}

fn scan_for_kb_md(base: &Path, current: &Path, depth: usize, visited: &mut usize) -> bool {
    if depth > MAX_SCAN_DEPTH || *visited >= MAX_SCAN_ENTRIES {
        return false;
    }
    let Ok(rd) = std::fs::read_dir(current) else {
        return false;
    };
    let mut subdirs = Vec::new();
    for entry in rd.flatten() {
        *visited += 1;
        if *visited > MAX_SCAN_ENTRIES {
            return false;
        }
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_file() {
            let is_md = Path::new(name_str)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md"));
            if is_md && !(current == base && name_str.eq_ignore_ascii_case("readme.md")) {
                return true;
            }
        } else if meta.is_dir() {
            if name_str.eq_ignore_ascii_case("_templates")
                || matches!(name_str, "target" | "node_modules")
            {
                continue;
            }
            if path.join("kb.yaml").is_file() || path.join(".fes2-library.toml").is_file() {
                continue;
            }
            subdirs.push(path);
        }
    }
    subdirs.sort();
    for sub in subdirs {
        if scan_for_kb_md(base, &sub, depth + 1, visited) {
            return true;
        }
    }
    false
}
