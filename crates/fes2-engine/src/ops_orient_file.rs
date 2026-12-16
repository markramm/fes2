use crate::library::KbHandle;
use crate::ops_orient_sources::interpolate_scalar_placeholders;
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{EntryHit, EntryId, EpistemicState, ErrorCode, FesError, OrientSectionSpec};
use fes2_patch::{compute_blake3_hex, parse_entry_lenient};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

pub(crate) fn load_file_section_hits(
    handle: &KbHandle,
    index: &SqliteIndex,
    focal_id: &str,
    raw_fields: &BTreeMap<String, Value>,
    sec: &OrientSectionSpec,
) -> Result<Vec<EntryHit>, FesError> {
    let Some(raw_path_tpl) = sec.path.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Vec::new());
    };
    let Some(resolved_path) = interpolate_scalar_placeholders(focal_id, raw_fields, raw_path_tpl)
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

    let canon_root = std::fs::canonicalize(handle.root_dir()).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed canonicalizing KB root: {e}"),
        )
    })?;

    let primary_abs = validate_contained_rel_path(handle.root_dir(), &canon_root, rel_raw)?;
    if let Some((glob_raw, _)) = glob_split {
        validate_relative_pattern_syntax(glob_raw)?;
    }

    let candidates = if primary_abs.is_file() {
        vec![(rel_raw.replace('\\', "/"), primary_abs)]
    } else if let Some((glob_raw, _)) = glob_split {
        collect_glob_matches(handle.root_dir(), &canon_root, glob_raw)?
    } else {
        Vec::new()
    };

    let mut hits = Vec::new();
    for (rel_path, abs_path) in candidates {
        if let Some(hit) =
            build_file_hit(handle, index, &rel_path, &abs_path, heading_sel, &sec.keep)?
        {
            hits.push(hit);
        }
    }
    Ok(hits)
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
    let norm = raw.replace('\\', "/");
    let p = Path::new(&norm);
    if p.is_absolute()
        || norm.split('/').any(|seg| seg == "..")
        || p.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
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
    pattern: &'a str,
    include_kb_dir: bool,
}

fn collect_glob_matches(
    root_dir: &Path,
    canon_root: &Path,
    glob_raw: &str,
) -> Result<Vec<(String, PathBuf)>, FesError> {
    let norm_pat = glob_raw.replace('\\', "/");
    let ctx = WalkCtx {
        root_dir,
        canon_root,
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
            let file_matches = glob_matches(ctx.pattern, &rel_str);
            let dir_matches = dir_could_match_glob(ctx.pattern, &rel_str);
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
            if dir_could_match_glob(ctx.pattern, &rel_str) {
                walk_kb_files(ctx, &path, visited, out)?;
            }
        } else if meta.is_file() && glob_matches(ctx.pattern, &rel_str) {
            out.push((rel_str, path));
        }
    }
    Ok(())
}

fn dir_could_match_glob(pattern: &str, dir_rel: &str) -> bool {
    let pat_segs: Vec<&str> = pattern.split('/').collect();
    let dir_segs: Vec<&str> = dir_rel.split('/').filter(|s| !s.is_empty()).collect();
    glob_dir_prefix_matches(&pat_segs, &dir_segs)
}

fn glob_dir_prefix_matches(pat: &[&str], dir_cand: &[&str]) -> bool {
    match (pat.first(), dir_cand.first()) {
        (_, None) => !pat.is_empty(),
        (Some(&"**"), Some(_)) => true,
        (Some(p), Some(c)) => {
            segment_matches(p, c) && glob_dir_prefix_matches(&pat[1..], &dir_cand[1..])
        }
        (None, Some(_)) => false,
    }
}

pub(crate) fn glob_matches(pattern: &str, candidate: &str) -> bool {
    let pat_segs: Vec<&str> = pattern.split('/').collect();
    let cand_segs: Vec<&str> = candidate.split('/').collect();
    glob_segs_match(&pat_segs, &cand_segs)
}

fn glob_segs_match(pat: &[&str], cand: &[&str]) -> bool {
    match (pat.first(), cand.first()) {
        (None, None) => true,
        (Some(&"**"), _) => {
            glob_segs_match(&pat[1..], cand)
                || (!cand.is_empty() && glob_segs_match(pat, &cand[1..]))
        }
        (Some(p), Some(c)) => segment_matches(p, c) && glob_segs_match(&pat[1..], &cand[1..]),
        (Some(_), None) | (None, Some(_)) => false,
    }
}

fn segment_matches(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let mut dp = vec![vec![false; t.len() + 1]; p.len() + 1];
    dp[0][0] = true;
    for i in 1..=p.len() {
        if p[i - 1] == '*' {
            dp[i][0] = dp[i - 1][0];
        }
    }
    for i in 1..=p.len() {
        for j in 1..=t.len() {
            dp[i][j] = match p[i - 1] {
                '*' => dp[i - 1][j] || dp[i][j - 1],
                '?' => dp[i - 1][j - 1],
                ch => dp[i - 1][j - 1] && ch == t[j - 1],
            };
        }
    }
    dp[p.len()][t.len()]
}

fn build_file_hit(
    handle: &KbHandle,
    index: &SqliteIndex,
    rel_path: &str,
    abs_path: &Path,
    heading_sel: Option<&str>,
    keep: &[String],
) -> Result<Option<EntryHit>, FesError> {
    let raw = std::fs::read_to_string(abs_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading file '{rel_path}': {e}"),
        )
    })?;
    let stem = rel_path
        .strip_suffix(".md")
        .unwrap_or(rel_path)
        .rsplit('/')
        .next()
        .unwrap_or(rel_path);
    let fallback_id = EntryId::slugify(stem);
    let parsed = parse_entry_lenient(&raw, &fallback_id)?;

    let (title, snippet) = if let Some(raw_h) = heading_sel {
        let h_query = raw_h
            .strip_prefix("heading:")
            .or_else(|| raw_h.strip_prefix('#'))
            .unwrap_or(raw_h);
        let slug = EntryId::slugify(h_query);
        let Some(h) = parsed
            .headings
            .iter()
            .find(|h| h.slug == slug || h.title.eq_ignore_ascii_case(h_query))
        else {
            return Ok(None);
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
        compute_epistemic_summary(index, handle.name(), &entry_id)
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
        fields = parsed.fields;
    }

    Ok(Some(EntryHit {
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
    }))
}
