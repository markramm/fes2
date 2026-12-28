//! `file` sections of an orient profile: reads the files that a section's `path:` or fallback glob
//! names, inside the KB root, and returns them as hits.
//!
//! Also checks the file paths of orient profiles for `fes lint`.

use crate::library::KbHandle;
use crate::orient::sources::interpolate_scalar_placeholders;
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::glob::{dir_could_match_glob, glob_matches, is_relative_kb_pattern};
use fes2_model::{
    EntryHit, EntryId, EpistemicState, ErrorCode, FesError, KbSchema, LeftOutItem, LintFinding,
    LintSeverity, OrientSectionSpec, ReadScope,
};
use fes2_patch::{compute_blake3_hex, parse_entry_lenient};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

pub(crate) struct FileSectionCtx<'a> {
    pub handle: &'a KbHandle,
    pub index: &'a SqliteIndex,
    pub scope: &'a ReadScope,
    pub focal_id: &'a str,
    pub raw_fields: &'a BTreeMap<String, Value>,
}

enum FileHitOutcome {
    Hit(Box<EntryHit>),
    MissingHeading(String),
}

pub(crate) fn load_file_section_hits(
    ctx: &FileSectionCtx<'_>,
    sec: &OrientSectionSpec,
    left_out: &mut Vec<LeftOutItem>,
) -> Result<Vec<EntryHit>, FesError> {
    let Some(raw_path_tpl) = sec.path.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Vec::new());
    };
    let Some(resolved_path) =
        interpolate_scalar_placeholders(ctx.focal_id, ctx.raw_fields, raw_path_tpl)
    else {
        return Ok(Vec::new());
    };
    let (rel_raw, path_heading) = split_path_and_heading(&resolved_path);
    let glob_split = sec
        .fallback_glob
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(split_path_and_heading);
    let heading_sel = sec
        .section
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(path_heading)
        .or_else(|| glob_split.and_then(|(_, h)| h));

    let canon_root = std::fs::canonicalize(ctx.handle.root_dir()).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed canonicalizing KB root: {e}"),
        )
    })?;

    let primary_abs = validate_contained_rel_path(ctx.handle.root_dir(), &canon_root, rel_raw)?;
    if let Some((glob_raw, _)) = glob_split {
        validate_relative_pattern_syntax(glob_raw)?;
    }

    let rel_norm = rel_raw.replace('\\', "/");
    let candidates = if primary_abs.is_file() && !ctx.handle.schema().is_ignored_path(&rel_norm) {
        vec![(rel_norm, primary_abs)]
    } else if let Some((glob_raw, _)) = glob_split {
        collect_glob_matches(
            ctx.handle.root_dir(),
            &canon_root,
            ctx.handle.schema(),
            glob_raw,
        )?
    } else {
        Vec::new()
    };

    let mut hits = Vec::new();
    for (rel_path, abs_path) in candidates {
        match build_file_hit(
            (ctx.handle, ctx.index, ctx.scope),
            &rel_path,
            &abs_path,
            heading_sel,
            &sec.keep,
        )? {
            FileHitOutcome::Hit(hit) => hits.push(*hit),
            FileHitOutcome::MissingHeading(missing_h) => {
                left_out.push(LeftOutItem {
                    section: sec.name.clone(),
                    id: format!("{}:{rel_path}#{missing_h}", ctx.handle.name()),
                    reason: format!("heading '{missing_h}' not found in file '{rel_path}'"),
                });
            }
        }
    }
    Ok(hits)
}

pub(crate) fn lint_orient_profile_file_paths(handle: &KbHandle, findings: &mut Vec<LintFinding>) {
    let canon_root = std::fs::canonicalize(handle.root_dir()).ok();
    for (prof_name, prof) in &handle.schema().orient_profiles {
        for sec in &prof.sections {
            if sec.source != "file" {
                continue;
            }
            if let Some(raw_path) = sec.path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                lint_static_file_expr(
                    handle,
                    canon_root.as_deref(),
                    (prof_name, &sec.name, "path"),
                    raw_path,
                    findings,
                );
            }
            if let Some(raw_glob) = sec
                .fallback_glob
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                lint_static_file_expr(
                    handle,
                    canon_root.as_deref(),
                    (prof_name, &sec.name, "fallback_glob"),
                    raw_glob,
                    findings,
                );
            }
        }
    }
}

fn static_containment_prefix(rel_raw: &str) -> Option<String> {
    let norm = rel_raw.replace('\\', "/");
    let mut static_parts = Vec::new();
    for seg in norm.split('/') {
        if seg.is_empty() {
            continue;
        }
        if seg.contains(['{', '}', '*', '?', '[']) {
            break;
        }
        static_parts.push(seg);
    }
    (!static_parts.is_empty()).then(|| static_parts.join("/"))
}

fn lint_static_file_expr(
    handle: &KbHandle,
    canon_root: Option<&Path>,
    (prof_name, sec_name, field_label): (&str, &str, &str),
    raw_expr: &str,
    findings: &mut Vec<LintFinding>,
) {
    let (rel_raw, _) = split_path_and_heading(raw_expr);
    if !is_relative_kb_pattern(rel_raw) {
        let mut finding = LintFinding::new(
            handle.name(),
            None,
            "kb.yaml",
            LintSeverity::Warning,
            "outside_kb_root",
            format!(
                "orient_profile '{prof_name}' section '{sec_name}' {field_label} '{raw_expr}' escapes KB root"
            ),
        );
        finding.hint = Some(
            "Use a relative path inside the KB root without '..' or a leading '/'.".to_owned(),
        );
        findings.push(finding);
        return;
    }
    if let (Some(croot), Some(prefix)) = (canon_root, static_containment_prefix(rel_raw)) {
        if let Err(err) = validate_contained_rel_path(handle.root_dir(), croot, &prefix) {
            if err.code == ErrorCode::OutsideKbRoot {
                let mut finding = LintFinding::new(
                    handle.name(),
                    None,
                    "kb.yaml",
                    LintSeverity::Warning,
                    "outside_kb_root",
                    format!(
                        "orient_profile '{prof_name}' section '{sec_name}' {field_label} '{raw_expr}': {}",
                        err.message
                    ),
                );
                finding.hint = Some(
                    "Point source: file entries to files contained inside the KB root.".to_owned(),
                );
                findings.push(finding);
            }
        }
    }
}

fn split_path_and_heading(raw: &str) -> (&str, Option<&str>) {
    match raw.split_once('#') {
        Some((p, h)) => {
            let trimmed_h = h.trim();
            (p.trim(), (!trimmed_h.is_empty()).then_some(trimmed_h))
        }
        None => (raw.trim(), None),
    }
}

fn validate_relative_pattern_syntax(raw: &str) -> Result<(), FesError> {
    if raw.is_empty() {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            "file path must not be empty",
        ));
    }
    if !is_relative_kb_pattern(raw) {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("path '{raw}' escapes KB root"),
        ));
    }
    Ok(())
}

fn validate_contained_rel_path(
    root_dir: &Path,
    canon_root: &Path,
    rel_raw: &str,
) -> Result<PathBuf, FesError> {
    validate_relative_pattern_syntax(rel_raw)?;
    let rel = Path::new(rel_raw);
    let mut cur = root_dir.to_path_buf();
    for comp in rel.components() {
        if let Component::Normal(seg) = comp {
            cur.push(seg);
            if let Ok(meta) = std::fs::symlink_metadata(&cur) {
                if meta.file_type().is_symlink() {
                    let resolved = std::fs::canonicalize(&cur).map_err(|_| {
                        FesError::new(
                            ErrorCode::OutsideKbRoot,
                            format!("symlink path '{rel_raw}' resolves outside KB root"),
                        )
                    })?;
                    if !resolved.starts_with(canon_root) {
                        return Err(FesError::new(
                            ErrorCode::OutsideKbRoot,
                            format!("symlink path '{rel_raw}' escapes KB root"),
                        ));
                    }
                }
            }
        }
    }
    if cur.exists() {
        let canon_target = std::fs::canonicalize(&cur).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed canonicalizing '{}': {e}", cur.display()),
            )
        })?;
        if !canon_target.starts_with(canon_root) {
            return Err(FesError::new(
                ErrorCode::OutsideKbRoot,
                format!("path '{rel_raw}' escapes KB root"),
            ));
        }
    }
    Ok(cur)
}

struct WalkCtx<'a> {
    root_dir: &'a Path,
    canon_root: &'a Path,
    schema: &'a KbSchema,
    pattern: &'a str,
    include_kb_dir: bool,
}

fn collect_glob_matches(
    root_dir: &Path,
    canon_root: &Path,
    schema: &KbSchema,
    glob_raw: &str,
) -> Result<Vec<(String, PathBuf)>, FesError> {
    let norm_pat = glob_raw.replace('\\', "/");
    let ctx = WalkCtx {
        root_dir,
        canon_root,
        schema,
        pattern: &norm_pat,
        include_kb_dir: norm_pat.starts_with(".kb/"),
    };
    let mut visited = BTreeSet::new();
    let mut out = Vec::new();
    walk_kb_files(&ctx, root_dir, &mut visited, &mut out)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn walk_kb_files(
    ctx: &WalkCtx<'_>,
    cur_dir: &Path,
    visited: &mut BTreeSet<PathBuf>,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), FesError> {
    let canon_dir = std::fs::canonicalize(cur_dir).map_err(|_| {
        FesError::new(
            ErrorCode::OutsideKbRoot,
            format!("directory '{}' resolves outside KB root", cur_dir.display()),
        )
    })?;
    if !canon_dir.starts_with(ctx.canon_root) {
        return Err(FesError::new(
            ErrorCode::OutsideKbRoot,
            format!(
                "directory '{}' escapes KB root via symlink",
                cur_dir.display()
            ),
        ));
    }
    if !visited.insert(canon_dir) {
        return Ok(());
    }
    let Ok(entries) = std::fs::read_dir(cur_dir) else {
        return Ok(());
    };
    let mut dir_entries: Vec<_> = entries.flatten().collect();
    dir_entries.sort_by_key(|e| e.file_name());
    for entry in dir_entries {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".git" || (name_str == ".kb" && !ctx.include_kb_dir) {
            continue;
        }
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(ctx.root_dir) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let meta = std::fs::symlink_metadata(&path).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed reading metadata '{}': {e}", path.display()),
            )
        })?;
        if meta.file_type().is_symlink() {
            let file_matches =
                glob_matches(ctx.pattern, &rel_str) && !ctx.schema.is_ignored_path(&rel_str);
            let dir_matches =
                dir_could_match_glob(ctx.pattern, &rel_str) && !ctx.schema.is_ignored_dir(&rel_str);
            if !file_matches && !dir_matches {
                continue;
            }
            let resolved = std::fs::canonicalize(&path).map_err(|_| {
                FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("symlink '{rel_str}' resolves outside KB root"),
                )
            })?;
            if !resolved.starts_with(ctx.canon_root) {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("symlink '{rel_str}' escapes KB root"),
                ));
            }
            if resolved.is_dir() && dir_matches {
                walk_kb_files(ctx, &path, visited, out)?;
            } else if resolved.is_file() && file_matches {
                out.push((rel_str, path));
            }
        } else if meta.is_dir() {
            if dir_could_match_glob(ctx.pattern, &rel_str) && !ctx.schema.is_ignored_dir(&rel_str) {
                walk_kb_files(ctx, &path, visited, out)?;
            }
        } else if meta.is_file()
            && glob_matches(ctx.pattern, &rel_str)
            && !ctx.schema.is_ignored_path(&rel_str)
        {
            out.push((rel_str, path));
        }
    }
    Ok(())
}

fn build_file_hit(
    (handle, index, scope): (&KbHandle, &SqliteIndex, &ReadScope),
    rel_path: &str,
    abs_path: &Path,
    heading_sel: Option<&str>,
    keep: &[String],
) -> Result<FileHitOutcome, FesError> {
    let raw = std::fs::read_to_string(abs_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading file '{rel_path}': {e}"),
        )
    })?;
    let fallback_id = EntryId::from_rel_path(rel_path);
    let parsed = parse_entry_lenient(&raw, &fallback_id)?;

    let (title, snippet) = if let Some(raw_h) = heading_sel {
        let h_query = raw_h
            .strip_prefix("heading:")
            .or_else(|| raw_h.strip_prefix('#'))
            .unwrap_or(raw_h)
            .trim();
        let slug = EntryId::slugify(h_query);
        let Some(h) = parsed
            .headings
            .iter()
            .find(|h| h.slug == slug || h.title.eq_ignore_ascii_case(h_query))
        else {
            return Ok(FileHitOutcome::MissingHeading(h_query.to_owned()));
        };
        let sub = parsed.raw[h.heading_byte_start..h.subtree_byte_end]
            .trim_end()
            .to_owned();
        (h.title.clone(), sub)
    } else {
        let t = parsed
            .fields
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or(rel_path)
            .to_owned();
        (t, parsed.body_str().trim().to_owned())
    };

    let entry_id = parsed
        .fields
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or(&fallback_id)
        .to_owned();
    let is_indexed = index.entry_rel_path(handle.name(), &entry_id).as_deref() == Some(rel_path);
    let entry_ref = if is_indexed {
        format!("{}:{entry_id}", handle.name())
    } else {
        format!("{}:{rel_path}", handle.name())
    };
    let entry_type = if parsed.frontmatter_lines.0 > 0 {
        parsed
            .fields
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("file")
            .to_owned()
    } else {
        "file".to_owned()
    };
    let epistemic_state = if is_indexed {
        compute_epistemic_summary(index, handle.name(), &entry_id, scope)
            .map_or(EpistemicState::Unverified, |ep| ep.state)
    } else {
        EpistemicState::Unverified
    };
    let summary = parsed
        .fields
        .get("summary")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut fields = if keep.is_empty() {
        BTreeMap::new()
    } else {
        let mut f = parsed.fields.clone();
        f.retain(|k, _| keep.iter().any(|allowed| allowed == k));
        f
    };
    if keep.is_empty() && parsed.frontmatter_lines.0 > 0 {
        fields = parsed
            .fields
            .into_iter()
            .filter(|(k, _)| !fes2_model::is_detail_field(Some(handle.schema()), &entry_type, k))
            .collect();
    }

    Ok(FileHitOutcome::Hit(Box::new(EntryHit {
        entry_ref,
        kb: handle.name().to_owned(),
        id: entry_id,
        title,
        entry_type,
        path: rel_path.to_owned(),
        content_hash: compute_blake3_hex(raw.as_bytes()),
        summary,
        epistemic_state,
        score: None,
        snippet: Some(snippet),
        fields,
        meta_fields: None,
        body_truncated_by_model: false,
    })))
}
