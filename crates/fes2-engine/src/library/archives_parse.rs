//! Parses a Proviso archive manifest (`MANIFEST-proviso.txt`, a TSV file) and resolves the archive
//! roots that `.fes2-library.toml` and `kb.yaml` declare.
//!
//! A `.fes2-library.toml` the user has not trusted may not name an archive outside its own
//! directory. See ADR-0003.

use crate::library::archives::ConfiguredArchiveRoot;
use crate::library::cache::{expand_tilde, resolve_config_kb_path};
use fes2_model::{validate_archive_roots, ArchiveRootSpec, ErrorCode, FesError};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

/// Layer role encoded in Proviso's `method` column (`<method>#cap=<id>`, `:extracted`, `:screenshot`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProvisoLayerKind {
    Raw,
    Extracted,
    Screenshot,
}

/// One validated row from `MANIFEST-proviso.txt` (or legacy `MANIFEST-evidence-search.txt`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvisoManifestEntry {
    pub line_number: usize,
    pub timestamp: String,
    pub stored_name: String,
    pub sha256: String,
    pub size_bytes: Option<u64>,
    pub method: String,
    pub url: String,
    pub capture_id: Option<String>,
    pub layer_kind: ProvisoLayerKind,
    pub extra: Option<String>,
}

/// Diagnostic recorded for an unsafe or malformed manifest row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestRowError {
    pub line_number: usize,
    pub sha256: Option<String>,
    pub stored_name: Option<String>,
    pub reason: String,
}

/// Grouped capture-triple layers sharing `#cap=<capture_id>` in the `method` column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvisoCaptureTriple {
    pub capture_id: String,
    pub raw: Option<ProvisoManifestEntry>,
    pub extracted: Option<ProvisoManifestEntry>,
    pub screenshot: Option<ProvisoManifestEntry>,
}

pub(crate) struct ParsedManifestIndex {
    pub entries: Vec<ProvisoManifestEntry>,
    pub by_hash: BTreeMap<String, usize>,
    pub invalid_by_hash: BTreeMap<String, String>,
    pub captures: BTreeMap<String, ProvisoCaptureTriple>,
    pub manifest_errors: Vec<ManifestRowError>,
}

/// Validates a flat stored filename inside a Proviso archive (rejects `/`, `\`, `..`, `.`,
/// leading `.`, Windows drive colons, and NUL/control characters).
pub fn validate_proviso_stored_name(name: &str) -> Result<(), FesError> {
    let has_drive =
        name.len() >= 2 && name.as_bytes()[0].is_ascii_alphabetic() && name.as_bytes()[1] == b':';
    let has_control = name
        .chars()
        .any(|c| c == '\0' || c.is_control() || (c as u32) < 0x20);
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.starts_with('.')
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || has_drive
        || has_control
    {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("refusing unsafe Proviso archive stored filename '{name}'"),
        ));
    }
    Ok(())
}

/// Decodes `%09`, `%0A`, and `%0D` TSV field escapes used by Proviso in `method` and `url`.
pub fn decode_tsv_escapes(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let pair = [
                bytes[i + 1].to_ascii_uppercase(),
                bytes[i + 2].to_ascii_uppercase(),
            ];
            match &pair {
                b"09" => {
                    out.push('\t');
                    i += 3;
                    continue;
                }
                b"0A" => {
                    out.push('\n');
                    i += 3;
                    continue;
                }
                b"0D" => {
                    out.push('\r');
                    i += 3;
                    continue;
                }
                _ => {}
            }
        }
        if let Some(ch) = raw[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Normalizes `<64-hex>` or `sha256:<64-hex>` to lowercase 64-character hex.
pub fn normalize_sha256_hex(raw: &str) -> Result<String, FesError> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
        .unwrap_or(trimmed);
    if stripped.len() == 64 && stripped.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(stripped.to_ascii_lowercase())
    } else {
        Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid sha256 digest '{trimmed}'; expected 64 hex chars"),
        ))
    }
}

pub(crate) fn parse_manifest_tsv(raw: &str) -> ParsedManifestIndex {
    let mut out = ParsedManifestIndex {
        entries: Vec::new(),
        by_hash: BTreeMap::new(),
        invalid_by_hash: BTreeMap::new(),
        captures: BTreeMap::new(),
        manifest_errors: Vec::new(),
    };
    let mut header: Option<HeaderLayout> = None;
    for (idx, raw_line) in raw.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.trim().is_empty() {
            continue;
        }
        if let Some(comment) = line.strip_prefix('#') {
            if header.is_none() {
                header = parse_header_layout(comment);
            }
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() != 6 && cols.len() != 7 {
            out.manifest_errors.push(ManifestRowError {
                line_number: line_no,
                sha256: None,
                stored_name: None,
                reason: format!("expected 6 or 7 TSV columns, found {}", cols.len()),
            });
            continue;
        }
        match parse_manifest_row(line_no, &cols, header.as_ref()) {
            Ok(entry) => insert_valid_entry(&mut out, entry),
            Err(row_err) => {
                if let Some(ref hash) = row_err.sha256 {
                    out.invalid_by_hash
                        .insert(hash.clone(), row_err.reason.clone());
                }
                out.manifest_errors.push(row_err);
            }
        }
    }
    out
}

fn insert_valid_entry(out: &mut ParsedManifestIndex, entry: ProvisoManifestEntry) {
    let idx = out.entries.len();
    out.by_hash.insert(entry.sha256.clone(), idx);
    if let Some(ref cap_id) = entry.capture_id {
        let triple = out
            .captures
            .entry(cap_id.clone())
            .or_insert_with(|| ProvisoCaptureTriple {
                capture_id: cap_id.clone(),
                raw: None,
                extracted: None,
                screenshot: None,
            });
        match entry.layer_kind {
            ProvisoLayerKind::Raw => triple.raw = Some(entry.clone()),
            ProvisoLayerKind::Extracted => triple.extracted = Some(entry.clone()),
            ProvisoLayerKind::Screenshot => triple.screenshot = Some(entry.clone()),
        }
    }
    out.entries.push(entry);
}

#[derive(Debug, Clone)]
struct HeaderLayout {
    ts: usize,
    stored_name: usize,
    sha256: usize,
    size_bytes: Option<usize>,
    method: usize,
    url: usize,
    extra: Option<usize>,
}

fn parse_header_layout(comment: &str) -> Option<HeaderLayout> {
    let cols: Vec<String> = comment
        .trim()
        .split('\t')
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    if cols.len() != 6 && cols.len() != 7 {
        return None;
    }
    let find = |names: &[&str]| cols.iter().position(|c| names.iter().any(|n| c == n));
    Some(HeaderLayout {
        ts: find(&["timestamp", "ts", "retrieved_at", "captured_at"])?,
        stored_name: find(&["stored_name", "stored-name", "filename", "file", "name"])?,
        sha256: find(&["sha256", "hash", "digest"])?,
        size_bytes: find(&["bytes", "size", "size_bytes"]),
        method: find(&["method", "source", "kind", "role"])?,
        url: find(&["url", "target", "uri"])?,
        extra: find(&["content_type", "mime", "note", "status", "extra"]),
    })
}

fn parse_manifest_row(
    line_no: usize,
    cols: &[&str],
    header: Option<&HeaderLayout>,
) -> Result<ProvisoManifestEntry, ManifestRowError> {
    let layout = header
        .cloned()
        .or_else(|| infer_row_layout(cols))
        .ok_or_else(|| ManifestRowError {
            line_number: line_no,
            sha256: None,
            stored_name: None,
            reason: "cannot locate valid 64-hex sha256 column in TSV row".to_owned(),
        })?;
    let raw_sha = cols.get(layout.sha256).copied().unwrap_or_default();
    let sha256 = normalize_sha256_hex(raw_sha).map_err(|e| ManifestRowError {
        line_number: line_no,
        sha256: None,
        stored_name: None,
        reason: e.message,
    })?;
    let stored_name = cols
        .get(layout.stored_name)
        .copied()
        .unwrap_or_default()
        .to_owned();
    if let Err(err) = validate_proviso_stored_name(&stored_name) {
        return Err(ManifestRowError {
            line_number: line_no,
            sha256: Some(sha256),
            stored_name: Some(stored_name),
            reason: err.message,
        });
    }
    let method = decode_tsv_escapes(cols.get(layout.method).copied().unwrap_or_default());
    let url = decode_tsv_escapes(cols.get(layout.url).copied().unwrap_or_default());
    let extra = layout
        .extra
        .and_then(|i| cols.get(i))
        .map(|s| decode_tsv_escapes(s))
        .filter(|s| !s.is_empty());
    let (capture_id, layer_kind) = parse_method_capture(&method);
    Ok(ProvisoManifestEntry {
        line_number: line_no,
        timestamp: cols.get(layout.ts).copied().unwrap_or_default().to_owned(),
        stored_name,
        sha256,
        size_bytes: layout
            .size_bytes
            .and_then(|i| cols.get(i))
            .and_then(|s| s.trim().parse::<u64>().ok()),
        method,
        url,
        capture_id,
        layer_kind,
        extra,
    })
}

fn infer_row_layout(cols: &[&str]) -> Option<HeaderLayout> {
    let extra = (cols.len() == 7).then_some(6);
    if normalize_sha256_hex(cols[2]).is_ok() && cols[3].trim().parse::<u64>().is_ok() {
        return Some(HeaderLayout {
            ts: 0,
            stored_name: 1,
            sha256: 2,
            size_bytes: Some(3),
            method: 4,
            url: 5,
            extra,
        });
    }
    if normalize_sha256_hex(cols[1]).is_ok() && cols[2].trim().parse::<u64>().is_ok() {
        let url_at_5 = cols[5].contains("://") || cols[4].contains("#cap=");
        let (stored_name, method, url) = if url_at_5 { (3, 4, 5) } else { (5, 3, 4) };
        return Some(HeaderLayout {
            ts: 0,
            stored_name,
            sha256: 1,
            size_bytes: Some(2),
            method,
            url,
            extra,
        });
    }
    if normalize_sha256_hex(cols[1]).is_ok() && cols[3].trim().parse::<u64>().is_ok() {
        return Some(HeaderLayout {
            ts: 0,
            stored_name: 2,
            sha256: 1,
            size_bytes: Some(3),
            method: 4,
            url: 5,
            extra,
        });
    }
    if normalize_sha256_hex(cols[4]).is_ok() && cols[5].trim().parse::<u64>().is_ok() {
        return Some(HeaderLayout {
            ts: 0,
            stored_name: 3,
            sha256: 4,
            size_bytes: Some(5),
            method: 1,
            url: 2,
            extra,
        });
    }
    if normalize_sha256_hex(cols[2]).is_ok() {
        return Some(HeaderLayout {
            ts: 0,
            stored_name: 1,
            sha256: 2,
            size_bytes: None,
            method: 3,
            url: 4,
            extra: Some(5),
        });
    }
    None
}

fn parse_method_capture(method: &str) -> (Option<String>, ProvisoLayerKind) {
    let (base, cap_id) = match method.split_once("#cap=") {
        Some((b, id)) if !id.trim().is_empty() => (b, Some(id.trim().to_owned())),
        _ => (method, None),
    };
    let lower = base.trim().to_ascii_lowercase();
    let kind = if lower.ends_with(":extracted")
        || lower.ends_with(":text")
        || lower.ends_with(":extracted_text")
        || matches!(lower.as_str(), "extracted" | "text" | "extracted_text")
    {
        ProvisoLayerKind::Extracted
    } else if lower.ends_with(":screenshot") || lower == "screenshot" {
        ProvisoLayerKind::Screenshot
    } else {
        ProvisoLayerKind::Raw
    };
    (cap_id, kind)
}

/// Resolves `[archives]` declared in `.fes2-library.toml`. Unless the file is trusted, an
/// archive root outside `contain_root` is refused (ADR-0003).
pub(crate) fn resolve_archive_roots_for_toml(
    archives: &BTreeMap<String, ArchiveRootSpec>,
    contain_root: &Path,
    canonical_toml: &Path,
    is_trusted: bool,
) -> Result<BTreeMap<String, ConfiguredArchiveRoot>, FesError> {
    validate_archive_roots(archives)?;
    let mut out = BTreeMap::new();
    for (name, spec) in archives {
        let (resolved, unset_var, uses_env_or_tilde) =
            expand_archive_path(contain_root, &spec.path);
        if !is_trusted && path_escapes_root(&resolved, contain_root, uses_env_or_tilde) {
            let cfg_hint = crate::library::cache::active_config_path_hint();
            let quoted_toml = shell_single_quote(&canonical_toml.to_string_lossy());
            return Err(FesError::new(
                ErrorCode::LibraryTrustViolation,
                format!(
                    ".fes2-library.toml at '{}' references outside archive root '{}' ('{}')",
                    canonical_toml.display(),
                    name,
                    spec.path
                ),
            )
            .with_suggestion(format!(
                "Run `fes library trust {quoted_toml}` (updates trusted_library_files in {cfg_hint}), or set `FES2_TRUSTED_LIBRARY_FILES={quoted_toml}` for CI/ephemeral runs before using external archive roots."
            )));
        }
        out.insert(
            name.clone(),
            ConfiguredArchiveRoot {
                name: name.clone(),
                root_dir: resolved,
                kind: spec.kind,
                read_only: spec.read_only,
                unset_env_var: unset_var,
                owner_kb: None,
            },
        );
    }
    Ok(out)
}

/// Resolves `archives:` declared inside a `kb.yaml` (requiring containment unless `allow_external`).
pub(crate) fn resolve_archive_roots_for_kb(
    kb_name: &str,
    archives: &BTreeMap<String, ArchiveRootSpec>,
    kb_dir: &Path,
    allow_external: bool,
) -> Result<BTreeMap<String, ConfiguredArchiveRoot>, FesError> {
    let mut out = BTreeMap::new();
    let canon_kb = std::fs::canonicalize(kb_dir).unwrap_or_else(|_| kb_dir.to_path_buf());
    for (name, spec) in archives {
        let (resolved, unset_var, uses_env_or_tilde) = expand_archive_path(&canon_kb, &spec.path);
        if !allow_external && path_escapes_root(&resolved, &canon_kb, uses_env_or_tilde) {
            return Err(FesError::new(
                ErrorCode::LibraryTrustViolation,
                format!(
                    "kb.yaml archive root '{name}' ('{}') points outside KB root '{}'",
                    spec.path,
                    canon_kb.display()
                ),
            )
            .with_suggestion(format!(
                "Declare external archive roots in `.fes2-library.toml` using TOML (`[archives.{name}]\\npath = \"{}\"\\nkind = \"{}\"`), then run `fes library trust`; `kb.yaml` `archives:` paths must stay inside the KB root.",
                toml_basic_string_escape(&spec.path),
                spec.kind.as_str()
            )));
        }
        out.insert(
            name.clone(),
            ConfiguredArchiveRoot {
                name: name.clone(),
                root_dir: resolved,
                kind: spec.kind,
                read_only: spec.read_only,
                unset_env_var: unset_var,
                owner_kb: Some(kb_name.to_owned()),
            },
        );
    }
    Ok(out)
}

/// Merges `kb.yaml` archive roots from loaded KBs into a library archive map without clobbering
/// explicit library-level `[archives]` declarations, returning per-KB owned archive maps.
pub(crate) fn merge_kb_archive_roots(
    kbs: &BTreeMap<String, crate::library::KbHandle>,
    target: &mut BTreeMap<String, ConfiguredArchiveRoot>,
    allow_external: bool,
) -> Result<BTreeMap<String, BTreeMap<String, ConfiguredArchiveRoot>>, FesError> {
    let mut per_kb = BTreeMap::new();
    for handle in kbs.values() {
        if handle.schema().archives.is_empty() {
            continue;
        }
        let kb_archives = resolve_archive_roots_for_kb(
            handle.name(),
            &handle.schema().archives,
            handle.root_dir(),
            allow_external,
        )?;
        for (name, root) in &kb_archives {
            target.entry(name.clone()).or_insert_with(|| root.clone());
        }
        per_kb.insert(handle.name().to_owned(), kb_archives);
    }
    Ok(per_kb)
}

fn path_escapes_root(resolved: &Path, contain_root: &Path, uses_env_or_tilde: bool) -> bool {
    let outside_lexical =
        uses_env_or_tilde || !lexically_clean_path(resolved).starts_with(contain_root);
    let outside_canon = std::fs::canonicalize(resolved)
        .ok()
        .is_some_and(|c| !c.starts_with(contain_root));
    outside_lexical || outside_canon
}

fn expand_archive_path(base_dir: &Path, raw: &str) -> (PathBuf, Option<String>, bool) {
    let trimmed = raw.trim();
    if let Some((var_name, rest)) = parse_leading_env_var(trimmed) {
        if let Some(val) = std::env::var_os(&var_name).filter(|v| !v.is_empty()) {
            let mut pb = PathBuf::from(val);
            let sub = rest.trim_start_matches(['/', '\\']);
            if !sub.is_empty() {
                pb.push(sub);
            }
            return (pb, None, true);
        }
        return (PathBuf::from(trimmed), Some(var_name), true);
    }
    if trimmed == "~" || trimmed.starts_with("~/") {
        return (expand_tilde(trimmed), None, true);
    }
    (resolve_config_kb_path(Some(base_dir), trimmed), None, false)
}

fn parse_leading_env_var(raw: &str) -> Option<(String, &str)> {
    let after = raw.strip_prefix('$')?;
    if let Some(braced) = after.strip_prefix('{') {
        let end = braced.find('}')?;
        let name = &braced[..end];
        return is_valid_env_name(name).then(|| (name.to_owned(), &braced[end + 1..]));
    }
    let end = after
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(after.len());
    let name = &after[..end];
    is_valid_env_name(name).then(|| (name.to_owned(), &after[end..]))
}

fn is_valid_env_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Quotes `raw` safely for POSIX single-quoted shell arguments (`'` -> `'\''`).
pub(crate) fn shell_single_quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

/// Escapes backslashes and double quotes for TOML basic strings.
pub(crate) fn toml_basic_string_escape(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('"', "\\\"")
}

pub(crate) fn lexically_clean_path(path: &Path) -> PathBuf {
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
