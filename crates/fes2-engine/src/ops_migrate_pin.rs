use crate::fs_lock::{atomic_write_bytes, copy_kb_tree_safe, validate_out_not_nested_in_source};
use crate::ops_migrate::DiscoveredKb;
use crate::ops_migrate_io::{resolve_contained_dest_dir, write_library_toml_entries};
use crate::ops_migrate_transform::{extract_first_h1, value_as_trimmed_string};
use crate::ops_migrate_types::{
    collect_markdown_files, load_kb_migrate_config, patch_type_byte_preserving, KbMigrateConfig,
    TypeNormalizer,
};
use crate::ops_migrate_yaml::{parse_yaml_frontmatter, split_frontmatter_bytes};
use fes2_model::id::MAX_ENTRY_ID_LEN;
use fes2_model::{EntryId, ErrorCode, FesError, KbSchema, MigrateOutcome, MigrateRequest};
use fes2_patch::format_yaml_top_level_field;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

struct PinCandidate {
    rel_path: PathBuf,
    raw: Vec<u8>,
    existing_id: Option<String>,
}

pub(crate) struct PinnedEntry {
    pub(crate) rel_path: PathBuf,
    pub(crate) id: String,
    pub(crate) raw: Vec<u8>,
    pub(crate) current_bytes: Vec<u8>,
}

pub(crate) struct PreparedPinKb {
    pub(crate) name: String,
    pub(crate) rel_dir: PathBuf,
    pub(crate) source_dir: PathBuf,
    pub(crate) dest_dir: PathBuf,
    pub(crate) entries: Vec<PinnedEntry>,
    pub(crate) changed_files: Vec<(PathBuf, Vec<u8>)>,
}

pub(crate) fn exec_migrate_pin_ids(
    req: &MigrateRequest,
    kbs: &[DiscoveredKb],
    multi_kb: bool,
    normalizer: &TypeNormalizer,
) -> Result<MigrateOutcome, FesError> {
    if let Some(out_root) = &req.out {
        validate_out_not_nested_in_source(&req.source, out_root)?;
    }
    let mut outcome = MigrateOutcome {
        source: req.source.to_string_lossy().into_owned(),
        output_dir: req.out.as_ref().map(|p| p.to_string_lossy().into_owned()),
        dry_run: req.dry_run,
        in_place: req.in_place,
        pin_ids: true,
        qualify_cross_kb_links: req.qualify_cross_kb_links,
        ..MigrateOutcome::default()
    };

    let mut prepared = Vec::with_capacity(kbs.len());
    for kb in kbs {
        let prep = prepare_pin_kb(req, kb, normalizer, &mut outcome)?;
        outcome.kbs_migrated.push(kb.name.clone());
        prepared.push(prep);
    }

    crate::ops_migrate_links::qualify_and_finalize_pin_kbs(
        req,
        multi_kb,
        &mut prepared,
        &mut outcome,
    )?;

    if !req.dry_run {
        write_pinned_kbs(req, multi_kb, &prepared)?;
    }

    Ok(outcome)
}

fn prepare_pin_kb(
    req: &MigrateRequest,
    kb: &DiscoveredKb,
    normalizer: &TypeNormalizer,
    outcome: &mut MigrateOutcome,
) -> Result<PreparedPinKb, FesError> {
    check_kb_yaml_warning(kb, outcome);
    let kb_cfg = load_kb_migrate_config(&kb.source_dir)?;

    let mut md_files = Vec::new();
    collect_markdown_files(
        &kb.source_dir,
        &kb.source_dir,
        &kb_cfg.ignore_globs,
        &mut md_files,
    )?;
    md_files.sort();
    if let Some(limit) = req.max_entries.filter(|&n| n > 0) {
        if md_files.len() > limit {
            let excluded = md_files.split_off(limit);
            for rel in excluded {
                record_pin_skip(
                    kb,
                    &rel,
                    format!("excluded by --max-entries={limit}"),
                    outcome,
                );
            }
        }
    }

    let (mut used_ids_lower, candidates) = scan_pin_candidates(kb, md_files, outcome);
    let ctx = PinBuildCtx {
        kb,
        normalizer,
        kb_cfg: &kb_cfg,
    };
    let entries = build_pinned_entries(&ctx, &mut used_ids_lower, candidates, outcome);

    let dest_dir = match &req.out {
        Some(out_root) => resolve_contained_dest_dir(out_root, &kb.rel_dir, &kb.name)?,
        None => kb.source_dir.clone(),
    };

    Ok(PreparedPinKb {
        name: kb.name.clone(),
        rel_dir: kb.rel_dir.clone(),
        source_dir: kb.source_dir.clone(),
        dest_dir,
        entries,
        changed_files: Vec::new(),
    })
}

fn scan_pin_candidates(
    kb: &DiscoveredKb,
    md_files: Vec<PathBuf>,
    outcome: &mut MigrateOutcome,
) -> (BTreeSet<String>, Vec<PinCandidate>) {
    let mut used_ids_lower = BTreeSet::new();
    let mut candidates = Vec::new();
    for rel_path in md_files {
        outcome.files_scanned += 1;
        let full_path = kb.source_dir.join(&rel_path);
        let raw = match std::fs::read(&full_path) {
            Ok(bytes) => bytes,
            Err(e) => {
                record_pin_skip(kb, &rel_path, format!("read error: {e}"), outcome);
                continue;
            }
        };
        match inspect_existing_id(&rel_path, &raw) {
            Ok(existing) => {
                if let Some(ref eid) = existing {
                    used_ids_lower.insert(eid.to_ascii_lowercase());
                    outcome.ids_preserved += 1;
                }
                candidates.push(PinCandidate {
                    rel_path,
                    raw,
                    existing_id: existing,
                });
            }
            Err(e) => record_pin_skip(kb, &rel_path, e.message, outcome),
        }
    }
    (used_ids_lower, candidates)
}

struct PinBuildCtx<'a> {
    kb: &'a DiscoveredKb,
    normalizer: &'a TypeNormalizer,
    kb_cfg: &'a KbMigrateConfig,
}

fn build_pinned_entries(
    ctx: &PinBuildCtx<'_>,
    used_ids_lower: &mut BTreeSet<String>,
    candidates: Vec<PinCandidate>,
    outcome: &mut MigrateOutcome,
) -> Vec<PinnedEntry> {
    let mut entries = Vec::with_capacity(candidates.len());
    for cand in candidates {
        let mut current_bytes = cand.raw.clone();
        let mut pinned_this = false;
        let entry_id = if let Some(existing) = &cand.existing_id {
            existing.clone()
        } else {
            let assigned_id = allocate_unique_id(&cand.rel_path, used_ids_lower);
            match pin_id_in_markdown(&cand.rel_path, &current_bytes, &assigned_id) {
                Ok(bytes) => {
                    if bytes != current_bytes {
                        pinned_this = true;
                        current_bytes = bytes;
                    }
                    assigned_id
                }
                Err(e) => {
                    record_pin_skip(ctx.kb, &cand.rel_path, e.message, outcome);
                    continue;
                }
            }
        };

        let mut normalized_this = false;
        if ctx.normalizer.is_active() {
            match maybe_normalize_pin_type(&cand.rel_path, &current_bytes, ctx) {
                Ok(Some(patched)) => {
                    current_bytes = patched;
                    normalized_this = true;
                }
                Ok(None) => {}
                Err(e) => {
                    record_pin_skip(ctx.kb, &cand.rel_path, e.message, outcome);
                    continue;
                }
            }
        }

        if pinned_this {
            outcome.ids_pinned += 1;
        } else if cand.existing_id.is_none() {
            outcome.ids_preserved += 1;
        }
        if normalized_this {
            outcome.types_normalized += 1;
        }
        entries.push(PinnedEntry {
            rel_path: cand.rel_path,
            id: entry_id,
            raw: cand.raw,
            current_bytes,
        });
    }
    entries
}

fn maybe_normalize_pin_type(
    rel_path: &Path,
    raw: &[u8],
    ctx: &PinBuildCtx<'_>,
) -> Result<Option<Vec<u8>>, FesError> {
    let (fm_inner, _, _, fm_bytes) = split_frontmatter_bytes(raw);
    if fm_bytes == 0 {
        return Ok(None);
    }
    let fm_str = std::str::from_utf8(fm_inner).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("non-UTF-8 frontmatter in '{}': {e}", rel_path.display()),
        )
    })?;
    let fm_map = parse_yaml_frontmatter(fm_str, rel_path)?;
    let Some(raw_type) = fm_map
        .get("type")
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let target_type = ctx
        .normalizer
        .resolve(&raw_type, &ctx.kb_cfg.schema_types)?;
    if target_type == raw_type {
        return Ok(None);
    }
    let text = std::str::from_utf8(raw).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("non-UTF-8 content in '{}': {e}", rel_path.display()),
        )
    })?;
    let (patched, changed) = patch_type_byte_preserving(text, &target_type)?;
    Ok(changed.then(|| patched.into_bytes()))
}

fn record_pin_skip(
    kb: &DiscoveredKb,
    rel_path: &Path,
    reason: String,
    outcome: &mut MigrateOutcome,
) {
    outcome
        .skipped
        .push(format!("{}:{}", kb.name, rel_path.display()));
    outcome.warnings.push(format!(
        "skipped '{}:{}': {reason}",
        kb.name,
        rel_path.display()
    ));
}

fn check_kb_yaml_warning(kb: &DiscoveredKb, outcome: &mut MigrateOutcome) {
    let kb_yaml_path = kb.source_dir.join("kb.yaml");
    match std::fs::read_to_string(&kb_yaml_path) {
        Ok(raw) => match KbSchema::parse_yaml(&raw) {
            Ok(schema) if schema.version >= 2 => {}
            Ok(_) => {
                outcome.warnings.push(format!(
                    "KB '{}': legacy v1 kb.yaml left untouched by --pin-ids (run full 'fes migrate' to convert schema to v2)",
                    kb.name
                ));
            }
            Err(err) => {
                if serde_yaml::from_str::<serde_yaml::Value>(&raw).is_ok() {
                    outcome.warnings.push(format!(
                        "KB '{}': legacy v1 kb.yaml left untouched by --pin-ids (run full 'fes migrate' to convert schema to v2)",
                        kb.name
                    ));
                } else {
                    outcome.warnings.push(format!(
                        "KB '{}': kb.yaml could not be parsed ({}) and was left untouched by --pin-ids",
                        kb.name, err.message
                    ));
                }
            }
        },
        Err(_) => {
            outcome.warnings.push(format!(
                "KB '{}': kb.yaml missing and was left untouched by --pin-ids (run full 'fes migrate' to synthesize v2 kb.yaml)",
                kb.name
            ));
        }
    }
}

fn inspect_existing_id(rel_path: &Path, raw: &[u8]) -> Result<Option<String>, FesError> {
    let (fm_inner, _, _, fm_bytes_before) = split_frontmatter_bytes(raw);
    if fm_bytes_before == 0 {
        return Ok(None);
    }
    let fm_str = std::str::from_utf8(fm_inner).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("non-UTF-8 frontmatter in '{}': {e}", rel_path.display()),
        )
    })?;
    let fm_map: BTreeMap<String, Value> = parse_yaml_frontmatter(fm_str, rel_path)?;
    Ok(fm_map
        .get("id")
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty()))
}

fn allocate_unique_id(rel_path: &Path, used_ids_lower: &mut BTreeSet<String>) -> String {
    let stem = rel_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("entry");
    let stem_candidate = normalize_candidate_id(stem);
    if !used_ids_lower.contains(&stem_candidate.to_ascii_lowercase()) {
        used_ids_lower.insert(stem_candidate.to_ascii_lowercase());
        return stem_candidate;
    }

    let rel_candidate = rel_path_candidate_id(rel_path, stem);
    if !used_ids_lower.contains(&rel_candidate.to_ascii_lowercase()) {
        used_ids_lower.insert(rel_candidate.to_ascii_lowercase());
        return rel_candidate;
    }

    let mut suffix = 2usize;
    loop {
        let numbered = append_numeric_suffix(&rel_candidate, suffix);
        let lower = numbered.to_ascii_lowercase();
        if !used_ids_lower.contains(&lower) {
            used_ids_lower.insert(lower);
            return numbered;
        }
        suffix += 1;
    }
}

fn normalize_candidate_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() <= MAX_ENTRY_ID_LEN && EntryId::parse_lenient(trimmed).is_ok() {
        trimmed.to_owned()
    } else {
        EntryId::slugify(raw)
    }
}

fn rel_path_candidate_id(rel_path: &Path, fallback_stem: &str) -> String {
    let without_ext = rel_path.with_extension("");
    let segments: Vec<String> = without_ext
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .filter(|s| !s.is_empty())
        .map(normalize_candidate_id)
        .collect();
    if segments.is_empty() {
        return normalize_candidate_id(fallback_stem);
    }
    let joined = segments.join("/");
    if joined.len() <= MAX_ENTRY_ID_LEN && EntryId::parse_lenient(&joined).is_ok() {
        joined
    } else {
        EntryId::slugify(&without_ext.to_string_lossy())
    }
}

fn append_numeric_suffix(base: &str, suffix: usize) -> String {
    let tag = format!("-{suffix}");
    let max_base_len = MAX_ENTRY_ID_LEN.saturating_sub(tag.len());
    let mut prefix: String = base.chars().take(max_base_len).collect();
    while prefix.ends_with('/') {
        prefix.pop();
    }
    if prefix.is_empty() {
        format!("entry{tag}")
    } else {
        format!("{prefix}{tag}")
    }
}

pub(crate) fn diff_label(kb_name: &str, rel_path: &Path, multi_kb: bool) -> String {
    let rel_str = rel_path.to_string_lossy().replace('\\', "/");
    if multi_kb {
        format!("{kb_name}/{rel_str}")
    } else {
        rel_str
    }
}

fn pin_id_in_markdown(rel_path: &Path, raw: &[u8], assigned_id: &str) -> Result<Vec<u8>, FesError> {
    let text = std::str::from_utf8(raw).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("non-UTF-8 content in '{}': {e}", rel_path.display()),
        )
    })?;
    let has_bom = raw.starts_with(&[0xEF, 0xBB, 0xBF]);
    let after_bom = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let (_, _, _, fm_bytes_before) = split_frontmatter_bytes(raw);

    if fm_bytes_before == 0 {
        let nl = if after_bom.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let stem = rel_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("entry");
        let title = extract_first_h1(after_bom).unwrap_or_else(|| stem.to_owned());
        let id_line =
            format_yaml_top_level_field("id", &Value::String(assigned_id.to_owned()), nl, None);
        let title_line = format_yaml_top_level_field("title", &Value::String(title), nl, None);
        let type_line =
            format_yaml_top_level_field("type", &Value::String("note".to_owned()), nl, None);
        let mut out = String::with_capacity(raw.len() + 96);
        if has_bom {
            out.push('\u{FEFF}');
        }
        out.push_str("---");
        out.push_str(nl);
        out.push_str(&id_line);
        out.push_str(&title_line);
        out.push_str(&type_line);
        out.push_str("---");
        out.push_str(nl);
        if !after_bom.is_empty() && !after_bom.starts_with('\n') && !after_bom.starts_with("\r\n") {
            out.push_str(nl);
        }
        out.push_str(after_bom);
        return Ok(out.into_bytes());
    }

    let (open_len, nl) = if after_bom.starts_with("---\r\n") {
        (5usize, "\r\n")
    } else {
        (4usize, "\n")
    };
    let bom_len = if has_bom { 3usize } else { 0usize };

    match find_top_level_id_line(raw, bom_len + open_len, fm_bytes_before) {
        IdLineMatch::Replace(line_start, line_end_excl_nl) => {
            let replacement =
                format_yaml_top_level_field("id", &Value::String(assigned_id.to_owned()), "", None);
            let mut out = Vec::with_capacity(raw.len() + replacement.len());
            out.extend_from_slice(&raw[..line_start]);
            out.extend_from_slice(replacement.as_bytes());
            out.extend_from_slice(&raw[line_end_excl_nl..]);
            return Ok(out);
        }
        IdLineMatch::MultiLineUnsafe => {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "existing multi-line empty 'id:' block in '{}' cannot be pinned safely without risking duplicate keys",
                    rel_path.display()
                ),
            ));
        }
        IdLineMatch::Absent => {}
    }

    let insert_at = bom_len + open_len;
    let id_line =
        format_yaml_top_level_field("id", &Value::String(assigned_id.to_owned()), nl, None);
    let mut out = Vec::with_capacity(raw.len() + id_line.len());
    out.extend_from_slice(&raw[..insert_at]);
    out.extend_from_slice(id_line.as_bytes());
    out.extend_from_slice(&raw[insert_at..]);
    Ok(out)
}

enum IdLineMatch {
    Replace(usize, usize),
    MultiLineUnsafe,
    Absent,
}

fn is_empty_yaml_id_rhs(rhs_raw: &str) -> bool {
    let trimmed = rhs_raw.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return true;
    }
    if let Some(quote) = trimmed.chars().next().filter(|&c| c == '"' || c == '\'') {
        if let Some(rest) = trimmed[1..].find(quote) {
            let inner = &trimmed[1..1 + rest];
            let after_close = trimmed[2 + rest..].trim();
            if inner.trim().is_empty() && (after_close.is_empty() || after_close.starts_with('#')) {
                return true;
            }
        }
    }
    let before_comment = trimmed.split(" #").next().unwrap_or(trimmed).trim();
    before_comment.is_empty()
        || before_comment.eq_ignore_ascii_case("null")
        || before_comment == "~"
        || before_comment == "[]"
        || before_comment == "{}"
}

fn find_top_level_id_line(raw: &[u8], fm_start: usize, fm_bytes_before: usize) -> IdLineMatch {
    let limit = fm_bytes_before.min(raw.len());
    let mut pos = fm_start;
    while pos < limit {
        let rel_nl = raw[pos..limit].iter().position(|&b| b == b'\n');
        let line_end_with_nl = rel_nl.map_or(limit, |i| pos + i + 1);
        let mut line_end = rel_nl.map_or(limit, |i| pos + i);
        if line_end > pos && raw[line_end - 1] == b'\r' {
            line_end -= 1;
        }
        let line = &raw[pos..line_end];
        if line == b"---" {
            break;
        }
        if let Some(after) = line.strip_prefix(b"id:") {
            let Ok(rhs) = std::str::from_utf8(after) else {
                return IdLineMatch::MultiLineUnsafe;
            };
            if is_empty_yaml_id_rhs(rhs) {
                let next_is_indented = raw
                    .get(line_end_with_nl)
                    .is_some_and(|&b| (b == b' ' || b == b'\t') && line_end_with_nl < limit);
                if next_is_indented {
                    return IdLineMatch::MultiLineUnsafe;
                }
                return IdLineMatch::Replace(pos, line_end);
            }
        }
        pos = line_end_with_nl;
    }
    IdLineMatch::Absent
}

fn write_pinned_kbs(
    req: &MigrateRequest,
    multi_kb: bool,
    prepared: &[PreparedPinKb],
) -> Result<(), FesError> {
    for prep in prepared {
        if req.out.is_some() {
            let canon_root =
                std::fs::canonicalize(&prep.source_dir).unwrap_or_else(|_| prep.source_dir.clone());
            copy_kb_tree_safe(&canon_root, &prep.source_dir, &prep.dest_dir)?;
        }
        for (rel_path, bytes) in &prep.changed_files {
            let dest_md = prep.dest_dir.join(rel_path);
            atomic_write_bytes(&dest_md, bytes)?;
        }
    }
    if multi_kb {
        if let Some(out_root) = &req.out {
            let refs: Vec<(&str, &Path)> = prepared
                .iter()
                .map(|p| (p.name.as_str(), p.rel_dir.as_path()))
                .collect();
            write_library_toml_entries(&req.source, out_root, &refs)?;
        }
    }
    Ok(())
}
