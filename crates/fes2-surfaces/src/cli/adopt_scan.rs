//! Read-only vault scan behind `fes adopt`: counts notes per type, samples their fields, and
//! collects a warning for everything the proposed `kb.yaml` cannot cover.

use fes2_model::{UNIVERSAL_OPTIONAL_FIELDS, UNIVERSAL_REQUIRED_FIELDS};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const MAX_SCAN_DEPTH: usize = 12;
pub(crate) const MAX_SCAN_FILES: usize = 50_000;
/// Directory entries read inside one ignored folder while counting the notes it hides.
const MAX_IGNORED_ENTRIES: usize = 5_000;
const MAX_EXAMPLES: usize = 3;

/// Folders that belong to a tool and never hold the user's notes.
const TOOL_DIRS: &[&str] = &[
    ".obsidian",
    ".trash",
    ".vscode",
    "node_modules",
    "__pycache__",
];
/// Folders ignored by convention. The name can also be an ordinary one, so notes in them are reported.
const CONVENTIONAL_DIRS: &[&str] = &["_templates", "templates", "target", "dist", "build"];

#[derive(Default)]
pub(crate) struct ScanAcc {
    pub md_files: usize,
    pub files_with_frontmatter: usize,
    pub plain_md_files: usize,
    pub truncated: bool,
    pub ignore_globs: BTreeSet<String>,
    pub by_type_count: BTreeMap<String, usize>,
    pub by_type_fields: BTreeMap<String, BTreeMap<String, Vec<Value>>>,
    pub warnings: Vec<String>,
    max_files: usize,
    invalid_yaml: Vec<String>,
    invalid_type: Vec<String>,
    unreadable: Vec<String>,
}

pub(crate) fn scan_vault(root: &Path, max_files: usize) -> ScanAcc {
    let mut acc = ScanAcc {
        max_files,
        ..ScanAcc::default()
    };
    scan_dir(root, root, 0, &mut acc);
    for (files, problem) in [
        (&acc.invalid_yaml, "front matter that is not valid YAML"),
        (&acc.invalid_type, "an empty or non-text `type`"),
        (&acc.unreadable, "content that is not readable UTF-8"),
    ] {
        if let Some(examples) = examples(files) {
            acc.warnings.push(format!(
                "{} note(s) with {problem}, which `fes lint` reports as errors: {examples}",
                files.len()
            ));
        }
    }
    if acc.truncated {
        acc.warnings.push(format!(
            "scan capped at {max_files} Markdown files; a type used only in the rest is missing from `types`, and `fes lint` reports its notes as errors until you add it"
        ));
    }
    acc
}

fn examples(files: &[String]) -> Option<String> {
    let shown = files.get(..MAX_EXAMPLES.min(files.len()))?.join(", ");
    match files.len() {
        0 => None,
        n if n > MAX_EXAMPLES => Some(format!("{shown}, ...")),
        _ => Some(shown),
    }
}

fn rel_posix(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// A glob for exactly this folder's contents. `?` stands in for characters that `ignore_globs`
/// rejects or reads as syntax.
fn ignore_glob_for(rel_dir: &str) -> String {
    let literal = rel_dir.replace(['{', '}', '[', ']', '*', ':'], "?");
    format!("{literal}/**")
}

fn is_any_of(name: &str, dirs: &[&str]) -> bool {
    dirs.iter().any(|d| name.eq_ignore_ascii_case(d))
}

fn is_note_file(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        && !fes2_model::glob::is_readme_path(name)
}

fn sorted_entries(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| Some((e.file_name().to_str()?.to_owned(), e.path())))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

fn scan_dir(root: &Path, current: &Path, depth: usize, acc: &mut ScanAcc) {
    if depth > MAX_SCAN_DEPTH || acc.truncated {
        return;
    }
    for (name, path) in sorted_entries(current) {
        // `symlink_metadata` does not follow links, so a symlink is neither a folder nor a file here.
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            let conventional = is_any_of(&name, CONVENTIONAL_DIRS);
            if conventional || is_any_of(&name, TOOL_DIRS) {
                let rel = rel_posix(root, &path);
                acc.ignore_globs.insert(ignore_glob_for(&rel));
                if conventional {
                    warn_about_hidden_notes(&rel, &path, acc);
                }
            } else if !name.starts_with('.') {
                scan_dir(root, &path, depth + 1, acc);
            }
        } else if meta.is_file() && is_note_file(&name) {
            if acc.md_files >= acc.max_files {
                acc.truncated = true;
                return;
            }
            inspect_markdown_file(rel_posix(root, &path), &path, acc);
        }
    }
}

fn warn_about_hidden_notes(rel: &str, dir: &Path, acc: &mut ScanAcc) {
    let mut budget = MAX_IGNORED_ENTRIES;
    let notes = count_notes(dir, 0, &mut budget);
    if notes > 0 {
        let at_least = if budget == 0 { "at least " } else { "" };
        acc.warnings.push(format!(
            "`{rel}/` holds {at_least}{notes} note(s) and is in `ignore_globs`; remove that pattern from kb.yaml if they belong in the KB"
        ));
    }
}

fn count_notes(dir: &Path, depth: usize, budget: &mut usize) -> usize {
    let mut notes = 0;
    if depth > MAX_SCAN_DEPTH {
        return notes;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return notes;
    };
    for entry in rd.flatten() {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let name = entry.file_name();
        let (Some(name), Ok(kind)) = (name.to_str(), entry.file_type()) else {
            continue;
        };
        if kind.is_file() && is_note_file(name) {
            notes += 1;
        } else if kind.is_dir() && !name.starts_with('.') && !is_any_of(name, TOOL_DIRS) {
            notes += count_notes(&entry.path(), depth + 1, budget);
        }
    }
    notes
}

fn inspect_markdown_file(rel: String, path: &Path, acc: &mut ScanAcc) {
    acc.md_files += 1;
    let Ok(raw) = fs::read_to_string(path) else {
        acc.unreadable.push(rel);
        return;
    };
    let Some(yaml) = frontmatter_yaml(&raw) else {
        acc.plain_md_files += 1;
        *acc.by_type_count.entry("note".to_owned()).or_default() += 1;
        return;
    };
    acc.files_with_frontmatter += 1;
    let parsed = fes2_model::yaml::parse_value(&yaml).ok();
    let Some(fm_map) = parsed.as_ref().and_then(Value::as_object) else {
        acc.invalid_yaml.push(rel);
        return;
    };
    let entry_type = match fm_map.get("type") {
        None => "note",
        Some(Value::String(t)) if !t.trim().is_empty() => t.trim(),
        Some(_) => {
            acc.invalid_type.push(rel);
            return;
        }
    };
    *acc.by_type_count.entry(entry_type.to_owned()).or_default() += 1;
    let bucket = acc.by_type_fields.entry(entry_type.to_owned()).or_default();
    for (k, v) in fm_map {
        if UNIVERSAL_REQUIRED_FIELDS.contains(&k.as_str())
            || UNIVERSAL_OPTIONAL_FIELDS.contains(&k.as_str())
        {
            continue;
        }
        bucket.entry(k.clone()).or_default().push(v.clone());
    }
}

/// The text between the `---` fences, or `None` for a note without front matter.
fn frontmatter_yaml(raw: &str) -> Option<String> {
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut lines = trimmed.lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let mut yaml_lines = Vec::new();
    for line in lines {
        if line.trim_end() == "---" {
            let empty = yaml_lines.iter().all(|l: &&str| l.trim().is_empty());
            return (!empty).then(|| yaml_lines.join("\n"));
        }
        yaml_lines.push(line);
    }
    None
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn cap_warning_says_what_is_missing() {
        let tmp = tempfile::TempDir::new().unwrap();
        for name in ["a.md", "b.md", "c.md"] {
            fs::write(tmp.path().join(name), "x\n").unwrap();
        }
        assert!(!scan_vault(tmp.path(), 3).truncated);
        let capped = scan_vault(tmp.path(), 2);
        assert_eq!((capped.md_files, capped.truncated), (2, true));
        assert!(capped.warnings[0].contains("missing from `types`"));
    }
}
