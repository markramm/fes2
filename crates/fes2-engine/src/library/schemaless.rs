//! Recognizes a directory of Markdown files with no `kb.yaml` as a KB, and derives its name.
//!
//! A directory that looks like a code repository root is only opened this way when it is named
//! explicitly.

use fes2_model::EntryId;
use std::path::Path;

const MAX_SCAN_DEPTH: usize = 4;
const MAX_SCAN_ENTRIES: usize = 500;

/// Standard repository documentation filenames ignored during schema-less KB auto-detection.
const REPO_DOC_FILENAMES: &[&str] = &[
    "readme.md",
    "changelog.md",
    "contributing.md",
    "license.md",
    "agents.md",
    "claude.md",
    "security.md",
    "code_of_conduct.md",
];

/// Non-hidden build/dependency directories skipped during schema-less auto-detection.
const SCHEMALESS_IGNORED_DIRS: &[&str] = &[
    "target",
    "node_modules",
    "venv",
    "dist",
    "build",
    "__pycache__",
    "vendor",
];

/// Markers indicating a code repository root that should not be silently auto-opened as a
/// schema-less KB when neither `kb.yaml` nor `.fes2-library.toml` is present.
const CODE_REPO_MARKERS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    ".git",
];

/// Returns `true` when `dir` looks like a code repository root (e.g. contains `Cargo.toml`,
/// `package.json`, `pyproject.toml`, `go.mod`, or `.git`) without `kb.yaml`/`.fes2-library.toml`.
pub(crate) fn is_code_repo_root(dir: &Path) -> bool {
    CODE_REPO_MARKERS
        .iter()
        .any(|marker| std::fs::symlink_metadata(dir.join(marker)).is_ok())
}

pub(crate) fn code_repo_not_found_error(canonical_cwd: &Path) -> fes2_model::FesError {
    fes2_model::FesError::new(
        fes2_model::ErrorCode::KbNotFound,
        format!(
            "no kb.yaml or .fes2-library.toml found at or above '{}'; refusing to auto-open code repository root as a schema-less KB",
            canonical_cwd.display()
        ),
    )
    .with_suggestion(
        "Run `fes init` to create a KB here, add a `.fes2-library.toml`, cd into a KB folder, or pass `-C <dir>` to explicitly open a schema-less Markdown directory.",
    )
}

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
/// file (excluding repo-standard docs like `README.md`/`CHANGELOG.md`/`CONTRIBUTING.md`/`LICENSE.md`,
/// `_templates`, `target`, `node_modules`, symlinks, and child directories declaring their own
/// `kb.yaml` or `.fes2-library.toml`).
pub(crate) fn dir_contains_kb_markdown_files(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let mut visited = 0usize;
    scan_for_kb_md(dir, 0, &mut visited)
}

fn is_repo_doc_markdown(name: &str) -> bool {
    REPO_DOC_FILENAMES
        .iter()
        .any(|doc| name.eq_ignore_ascii_case(doc))
}

fn scan_for_kb_md(current: &Path, depth: usize, visited: &mut usize) -> bool {
    if depth > MAX_SCAN_DEPTH || *visited >= MAX_SCAN_ENTRIES {
        return false;
    }
    let Ok(rd) = std::fs::read_dir(current) else {
        return false;
    };
    let mut entries: Vec<(String, std::path::PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_owned();
            if name.starts_with('.') {
                return None;
            }
            Some((name, e.path()))
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let mut subdirs = Vec::new();
    for (name_str, path) in entries {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if name_str.eq_ignore_ascii_case("_templates")
                || SCHEMALESS_IGNORED_DIRS.contains(&name_str.as_str())
                || path.join("kb.yaml").is_file()
                || path.join(".fes2-library.toml").is_file()
            {
                continue;
            }
            *visited += 1;
            if *visited > MAX_SCAN_ENTRIES {
                return false;
            }
            subdirs.push(path);
        } else if meta.is_file() {
            *visited += 1;
            if *visited > MAX_SCAN_ENTRIES {
                return false;
            }
            let is_md = Path::new(&name_str)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md"));
            if is_md && !is_repo_doc_markdown(&name_str) {
                return true;
            }
        }
    }
    for sub in subdirs {
        if scan_for_kb_md(&sub, depth + 1, visited) {
            return true;
        }
    }
    false
}
