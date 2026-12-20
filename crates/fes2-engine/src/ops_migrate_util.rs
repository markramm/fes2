//! Shared low-level utilities for ADR-0055 declared `meta_fields:` extraction and `--inline`.

use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use fes2_model::glob::{is_dir_ignored_by_globs, is_ignored_by_globs};
use fes2_model::{ErrorCode, FesError, KbSchema, MetaKind, MetaRecord};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Renders a KB-relative path with `/` separators on every platform, so migrate
/// reports (`skipped`, warnings) are identical on Windows and Unix.
pub(crate) fn rel_display(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if cfg!(windows) {
        raw.replace('\\', "/")
    } else {
        raw.into_owned()
    }
}

pub(crate) struct KbMigrateConfig {
    pub(crate) ignore_globs: Vec<String>,
    pub(crate) raw_yaml: Option<String>,
}

pub(crate) struct NewMetaSpec<'a> {
    pub(crate) kind: MetaKind,
    pub(crate) target: &'a str,
    pub(crate) quote: Option<String>,
    pub(crate) value_hash: Option<String>,
    pub(crate) source_ref: Option<String>,
    pub(crate) verdict: Option<&'a str>,
    pub(crate) data: BTreeMap<String, Value>,
    pub(crate) note: String,
    pub(crate) ts: Option<DateTime<Utc>>,
}

pub(crate) fn diff_label(kb_name: &str, rel_path: &Path, multi_kb: bool) -> String {
    let rel_str = rel_path.to_string_lossy().replace('\\', "/");
    if multi_kb {
        format!("{kb_name}/{rel_str}")
    } else {
        rel_str
    }
}

pub(crate) fn value_as_trimmed_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_owned()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

pub(crate) fn load_kb_migrate_config(kb_dir: &Path) -> Result<KbMigrateConfig, FesError> {
    let kb_yaml_path = kb_dir.join("kb.yaml");
    if !kb_yaml_path.exists() {
        return Ok(KbMigrateConfig {
            ignore_globs: Vec::new(),
            raw_yaml: None,
        });
    }
    let raw = std::fs::read_to_string(&kb_yaml_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {e}", kb_yaml_path.display()),
        )
    })?;
    match KbSchema::parse_yaml(&raw) {
        Ok(schema) => Ok(KbMigrateConfig {
            ignore_globs: schema.ignore_globs,
            raw_yaml: Some(raw),
        }),
        Err(v2_err) => crate::ops_migrate_schema_synth::parse_v1_kb_migrate_config(&raw, v2_err),
    }
}

pub(crate) fn collect_markdown_files(
    root: &Path,
    cur: &Path,
    ignore_globs: &[String],
    out: &mut Vec<PathBuf>,
) -> Result<(), FesError> {
    let canon_root = std::fs::canonicalize(root).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed resolving root '{}': {e}", root.display()),
        )
    })?;
    collect_markdown_files_inner(root, &canon_root, cur, ignore_globs, out)
}

fn collect_markdown_files_inner(
    root: &Path,
    canon_root: &Path,
    cur: &Path,
    ignore_globs: &[String],
    out: &mut Vec<PathBuf>,
) -> Result<(), FesError> {
    let rd = std::fs::read_dir(cur).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading directory '{}': {e}", cur.display()),
        )
    })?;
    let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    children.sort();
    for path in children {
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if fname.starts_with('.') {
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
                .map(|c| !c.starts_with(canon_root))
                .unwrap_or(true);
            if escaped {
                return Err(FesError::new(
                    ErrorCode::ValidationFailed,
                    format!(
                        "refusing symlink escaping migration source root: '{}'",
                        path.display()
                    ),
                ));
            }
            continue;
        }
        let rel_str = path
            .strip_prefix(root)
            .ok()
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        if meta.file_type().is_dir() {
            if fname.eq_ignore_ascii_case("_templates")
                || is_dir_ignored_by_globs(ignore_globs, &rel_str)
            {
                continue;
            }
            collect_markdown_files_inner(root, canon_root, &path, ignore_globs, out)?;
        } else if meta.file_type().is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md"))
            && !(cur == root && fname.eq_ignore_ascii_case("README.md"))
            && !is_ignored_by_globs(ignore_globs, &rel_str)
        {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_path_buf());
            }
        }
    }
    Ok(())
}

pub(crate) fn split_frontmatter_bytes(raw: &[u8]) -> (&[u8], &[u8], &[u8], usize) {
    let after_bom = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    let open_len = if after_bom.starts_with(b"---\n") {
        4
    } else if after_bom.starts_with(b"---\r\n") {
        5
    } else {
        return (b"", b"\n", raw, 0);
    };
    let rest = &after_bom[open_len..];
    if let Some((fm_end, close_end, sep)) = find_closing_fence(rest) {
        let fm_total = (raw.len() - after_bom.len()) + open_len + close_end;
        return (&rest[..fm_end], sep, &rest[close_end..], fm_total);
    }
    (b"", b"\n", raw, 0)
}

fn find_closing_fence(rest: &[u8]) -> Option<(usize, usize, &[u8])> {
    if let Some(after) = rest.strip_prefix(b"---") {
        if after.is_empty() {
            return Some((0, 3, b"\n"));
        }
        if after.starts_with(b"\n") {
            return Some((0, 4, b"\n"));
        }
        if after.starts_with(b"\r\n") {
            return Some((0, 5, b"\r\n"));
        }
    }
    let mut pos = 0usize;
    while pos < rest.len() {
        let rel_nl = rest[pos..].iter().position(|&b| b == b'\n')?;
        let line_end = pos + rel_nl;
        let fm_end = if line_end > 0 && rest[line_end - 1] == b'\r' {
            line_end - 1
        } else {
            line_end
        };
        let after_nl = &rest[line_end + 1..];
        if let Some(after_dash) = after_nl.strip_prefix(b"---") {
            if after_dash.is_empty() {
                return Some((fm_end, line_end + 4, b"\n"));
            }
            if after_dash.starts_with(b"\n") {
                return Some((fm_end, line_end + 5, b"\n"));
            }
            if after_dash.starts_with(b"\r\n") {
                return Some((fm_end, line_end + 6, b"\r\n"));
            }
        }
        pos = line_end + 1;
    }
    None
}

/// Parses frontmatter enforcing all ADR-0055 §3.2 strict JCS refusals while preserving YAML
/// float vs. integer number kinds for ledger `data.value` storage (#2653 N4; `value_hash` stays JCS).
pub(crate) fn parse_yaml_frontmatter_jcs(
    fm_str: &str,
    rel_path: &Path,
) -> Result<BTreeMap<String, Value>, FesError> {
    if fm_str.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    let parsed = fes2_model::parse_yaml12_for_meta_value(fm_str)
        .map_err(FesError::from)
        .map_err(|e| {
            FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "YAML syntax error in '{}': {}",
                    rel_display(rel_path),
                    e.message
                ),
            )
        })?;
    match parsed {
        Value::Null => Ok(BTreeMap::new()),
        Value::Object(map) => Ok(map.into_iter().collect()),
        Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "frontmatter in '{}' is not a mapping",
                    rel_display(rel_path)
                ),
            ))
        }
    }
}

pub(crate) fn parse_meta_timestamp(raw: &str) -> Option<DateTime<Utc>> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(Utc.from_utc_datetime(&ndt));
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return d.and_hms_opt(0, 0, 0).map(|n| Utc.from_utc_datetime(&n));
    }
    if s.len() == 7 && s.as_bytes()[4] == b'-' {
        let year = s[..4].parse::<i32>().ok()?;
        let month = s[5..].parse::<u32>().ok()?;
        return NaiveDate::from_ymd_opt(year, month, 1)?
            .and_hms_opt(0, 0, 0)
            .map(|n| Utc.from_utc_datetime(&n));
    }
    if s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()) {
        let year = s.parse::<i32>().ok()?;
        return NaiveDate::from_ymd_opt(year, 1, 1)?
            .and_hms_opt(0, 0, 0)
            .map(|n| Utc.from_utc_datetime(&n));
    }
    None
}

pub(crate) fn entry_default_ts(fm: &BTreeMap<String, Value>) -> Option<DateTime<Utc>> {
    [
        "verified_at",
        "last_verified",
        "source_published_date",
        "date",
    ]
    .into_iter()
    .find_map(|k| {
        fm.get(k)
            .and_then(value_as_trimmed_string)
            .and_then(|s| parse_meta_timestamp(&s))
    })
}

pub(crate) fn object_timestamp(
    obj: &serde_json::Map<String, Value>,
    keys: &[&str],
) -> Option<DateTime<Utc>> {
    keys.iter().find_map(|k| {
        obj.get(*k)
            .and_then(value_as_trimmed_string)
            .and_then(|s| parse_meta_timestamp(&s))
    })
}

pub(crate) fn make_meta_record(spec: NewMetaSpec<'_>) -> MetaRecord {
    let ts: DateTime<Utc> = spec.ts.unwrap_or_else(Utc::now);
    let mut rec = MetaRecord {
        id: String::new(),
        ts,
        author: "fes-migrate".to_owned(),
        kind: spec.kind,
        target: spec.target.to_owned(),
        quote: spec.quote,
        value_hash: spec.value_hash,
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: spec.source_ref,
        scope: None,
        verdict: spec.verdict.map(str::to_owned),
        resolved: false,
        supersedes: None,
        data: spec.data,
        note: spec.note,
    };
    rec.id = compute_deterministic_meta_id(&rec);
    rec
}

fn compute_deterministic_meta_id(rec: &MetaRecord) -> String {
    let payload = serde_json::json!({
        "kind": rec.kind,
        "target": rec.target,
        "quote": rec.quote,
        "source_ref": rec.source_ref,
        "scope": rec.scope,
        "verdict": rec.verdict,
        "data": rec.data,
        "note": rec.note,
    });
    let hex = blake3::hash(payload.to_string().as_bytes()).to_hex();
    format!("m-mig-{}", &hex[..16])
}

pub(crate) fn disambiguate_record_ids(records: &mut [MetaRecord]) {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for rec in records.iter_mut() {
        let base = rec.id.clone();
        let entry = counts.entry(base.clone()).or_insert(0);
        *entry += 1;
        if *entry > 1 {
            rec.id = format!("{base}-{}", *entry);
        }
    }
}
