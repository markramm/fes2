//! Exact letter case for `.kb/meta/` record files.
//!
//! A record file is named after its entry's id, and ids that differ only in letter case are
//! different ids. macOS and Windows open `upper.jsonl` when asked for `Upper.jsonl`, so opening a
//! record by name is not proof that it belongs to the id.

use std::path::Path;

/// Returns the stored file name when `path` opens a file whose name differs from the one asked for
/// in letter case. Returns `None` when the names match or nothing is there.
///
/// Names that differ in any other way, such as in Unicode normalization on HFS+, count as a match.
pub fn stored_case_variant(path: &Path) -> Option<String> {
    let asked = path.file_name()?.to_str()?;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }
    stored_name(path, asked).filter(|stored| differs_only_in_case(stored, asked))
}

fn differs_only_in_case(a: &str, b: &str) -> bool {
    a != b && a.to_lowercase() == b.to_lowercase()
}

/// The canonical path of a file carries its stored name on these systems.
#[cfg(any(target_os = "macos", windows))]
fn stored_name(path: &Path, _asked: &str) -> Option<String> {
    let canonical = std::fs::canonicalize(path).ok()?;
    Some(canonical.file_name()?.to_str()?.to_owned())
}

/// Elsewhere it does not, and a file system that ignores letter case is rare. One lookup under a
/// swapped-case name rules it out before the folder is listed.
#[cfg(not(any(target_os = "macos", windows)))]
fn stored_name(path: &Path, asked: &str) -> Option<String> {
    let dir = path.parent()?;
    let swapped: String = asked
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() {
                c.to_ascii_uppercase()
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect();
    std::fs::symlink_metadata(dir.join(swapped)).ok()?;
    let mut variant = None;
    for name in std::fs::read_dir(dir).ok()?.flatten() {
        let Ok(name) = name.file_name().into_string() else {
            continue;
        };
        if name == asked {
            return None;
        }
        if differs_only_in_case(&name, asked) {
            variant = Some(name);
        }
    }
    variant
}
