use fes2_model::{ErrorCode, FesError, FieldType, MetaAnchorTarget, MetaKind, MetaRecord};
use fes2_patch::{compute_target_hash, parse_entry_lenient};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::ops_migrate_meta::{extract_meta_records, truncate_text};
use crate::ops_migrate_yaml::{
    has_yaml_alias_or_anchor, json_to_yaml, parse_yaml_frontmatter, split_frontmatter_bytes,
};

const STRIP_KEYS: &[&str] = &[
    "claims",
    "sources",
    "updates",
    "verification",
    "last_verified",
    "retest_after",
    "event_date_claim",
    "source_published_date",
    "work_log",
    "fact_check",
    "qa_notes",
    "verified_at",
    "links",
    "related_events",
    "editorial_notes",
    "revision_log",
    "fact_check_log",
    "drafter_log",
    "manuscript_review",
    "publish_audit",
    "proof_documents",
];

const UNIVERSAL_FIELDS: &[&str] = &["id", "title", "type", "summary", "tags", "aliases"];
pub(crate) const RELATION_FIELDS: &[&str] = &["related", "supports", "contradicts", "depends_on"];

pub(crate) struct TransformedEntry {
    pub id: String,
    pub entry_type: String,
    pub clean_fields: BTreeMap<String, Value>,
    pub cleaned_bytes: Vec<u8>,
    pub fm_bytes_before: usize,
    pub fm_bytes_after: usize,
    pub meta_records: Vec<MetaRecord>,
    pub tier3_downgrades: usize,
    pub yaml_aliases_resolved: usize,
    pub relations_normalized: usize,
    pub link_targets: Vec<String>,
}

pub(crate) fn transform_markdown_bytes(
    kb: &str,
    rel_path: &Path,
    raw: &[u8],
) -> Result<TransformedEntry, FesError> {
    let (fm_inner, sep, body_bytes, fm_bytes_before) = split_frontmatter_bytes(raw);
    let fm_str = std::str::from_utf8(fm_inner).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("non-UTF-8 frontmatter in '{}': {e}", rel_path.display()),
        )
    })?;
    let yaml_aliases_resolved = usize::from(has_yaml_alias_or_anchor(fm_str));
    let fm_map = parse_yaml_frontmatter(fm_str, rel_path)?;

    let stem = rel_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("entry");
    let eid = fm_map
        .get("id")
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| stem.to_owned());
    let etype = fm_map
        .get("type")
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "note".to_owned());
    let body_lossy = String::from_utf8_lossy(body_bytes);
    let title = fm_map
        .get("title")
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty())
        .or_else(|| extract_first_h1(&body_lossy))
        .unwrap_or_else(|| eid.clone());

    let mut clean_fm = build_clean_frontmatter(&fm_map, &eid, &title, &etype);
    let (rel_buckets, link_notes, link_targets, relations_normalized) =
        normalize_links_and_events(kb, &eid, &fm_map);
    for (rel_name, handles) in rel_buckets {
        if !handles.is_empty() {
            let arr = handles.into_iter().map(Value::String).collect();
            clean_fm.insert(rel_name, Value::Array(arr));
        }
    }

    let (cleaned_bytes, fm_bytes_after) = serialize_entry_bytes(&clean_fm, sep, body_bytes)?;
    let cleaned_lossy = String::from_utf8_lossy(&cleaned_bytes);
    let parsed_cleaned = parse_entry_lenient(&cleaned_lossy, &eid)?;
    let (meta_records, tier3_downgrades) = extract_meta_records(
        &fm_map,
        &clean_fm,
        &parsed_cleaned,
        &body_lossy,
        &link_notes,
    )?;

    Ok(TransformedEntry {
        id: eid,
        entry_type: etype,
        clean_fields: clean_fm,
        cleaned_bytes,
        fm_bytes_before,
        fm_bytes_after,
        meta_records,
        tier3_downgrades,
        yaml_aliases_resolved,
        relations_normalized,
        link_targets,
    })
}

pub(crate) fn value_as_trimmed_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_owned()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn extract_first_h1(body: &str) -> Option<String> {
    for line in body.lines() {
        if let Some(rest) = line.trim().strip_prefix("# ") {
            let title = rest.trim();
            if !title.is_empty() {
                return Some(title.to_owned());
            }
        }
    }
    None
}

fn build_clean_frontmatter(
    fm: &BTreeMap<String, Value>,
    eid: &str,
    title: &str,
    etype: &str,
) -> BTreeMap<String, Value> {
    let mut clean = BTreeMap::new();
    clean.insert("id".to_owned(), Value::String(eid.to_owned()));
    clean.insert("title".to_owned(), Value::String(title.to_owned()));
    clean.insert("type".to_owned(), Value::String(etype.to_owned()));

    for (k, v) in fm {
        if STRIP_KEYS.contains(&k.as_str())
            || matches!(k.as_str(), "id" | "title" | "type")
            || v.is_null()
        {
            continue;
        }
        apply_clean_field(k, v, etype, fm, &mut clean);
    }

    if etype == "task" {
        clean
            .entry("status".to_owned())
            .or_insert_with(|| Value::String("open".to_owned()));
        clean
            .entry("priority".to_owned())
            .or_insert_with(|| Value::String("medium".to_owned()));
    }
    clean
}

fn apply_clean_field(
    k: &str,
    v: &Value,
    etype: &str,
    fm: &BTreeMap<String, Value>,
    clean: &mut BTreeMap<String, Value>,
) {
    if k == "tags" {
        match v {
            Value::Array(items) => {
                let norm: Vec<Value> = items
                    .iter()
                    .filter_map(value_as_trimmed_string)
                    .filter(|s| !s.is_empty())
                    .map(Value::String)
                    .collect();
                clean.insert(k.to_owned(), Value::Array(norm));
            }
            Value::String(s) => {
                clean.insert(k.to_owned(), Value::Array(vec![Value::String(s.clone())]));
            }
            Value::Bool(_) | Value::Number(_) | Value::Object(_) | Value::Null => {}
        }
        return;
    }
    if k == "summary" {
        if let Some(s) = value_as_trimmed_string(v) {
            clean.insert(k.to_owned(), Value::String(s));
        }
        return;
    }
    if k == "status" && etype == "task" {
        clean.insert(k.to_owned(), Value::String(map_task_status(Some(v))));
        return;
    }
    if k == "priority" && etype == "task" {
        let (prio_str, prio_rank) = map_task_priority(Some(v));
        clean.insert("priority".to_owned(), Value::String(prio_str));
        if let Some(rank) = prio_rank {
            if !fm.contains_key("rank") {
                clean.insert("rank".to_owned(), Value::Number(rank.into()));
            }
        }
        return;
    }
    clean.insert(k.to_owned(), v.clone());
}

fn normalize_links_and_events(
    kb: &str,
    eid: &str,
    fm: &BTreeMap<String, Value>,
) -> (
    BTreeMap<String, Vec<String>>,
    Vec<String>,
    Vec<String>,
    usize,
) {
    let mut buckets: BTreeMap<String, Vec<String>> = RELATION_FIELDS
        .iter()
        .map(|r| ((*r).to_owned(), Vec::new()))
        .collect();
    let mut link_notes = Vec::new();
    let mut link_targets = Vec::new();
    let mut count = 0usize;

    let mut push_handle = |rel: &str, handle: String| {
        if handle == eid || handle == format!("{kb}:{eid}") {
            return;
        }
        if let Some(list) = buckets.get_mut(rel) {
            if !list.contains(&handle) {
                list.push(handle.clone());
                link_targets.push(handle);
                count += 1;
            }
        }
    };

    if let Some(Value::Array(links)) = fm.get("links") {
        for item in links {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let target = obj
                .get("target")
                .and_then(value_as_trimmed_string)
                .unwrap_or_default();
            if target.is_empty() || !is_valid_slug(&target) {
                continue;
            }
            let target_kb = obj
                .get("kb")
                .and_then(value_as_trimmed_string)
                .unwrap_or_default();
            let handle = if !target_kb.is_empty() && target_kb != kb {
                format!("{target_kb}:{target}")
            } else {
                target
            };
            let rel = map_relation(obj.get("relation").and_then(value_as_trimmed_string));
            push_handle(rel, handle.clone());
            if let Some(note) = obj
                .get("note")
                .and_then(value_as_trimmed_string)
                .filter(|s| !s.is_empty())
            {
                link_notes.push(format!("{rel}->{handle}: {}", truncate_text(&note, 140)));
            }
        }
    }

    if let Some(Value::Array(events)) = fm.get("related_events") {
        for item in events {
            if let Some(rev) = value_as_trimmed_string(item) {
                if is_valid_slug(&rev) {
                    push_handle("related", rev);
                }
            }
        }
    }

    if let Some(sources_val) = fm.get("sources") {
        let items: &[Value] = match sources_val {
            Value::Array(arr) => arr.as_slice(),
            Value::String(_) => std::slice::from_ref(sources_val),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => &[],
        };
        for item in items {
            if let Some(raw_src) = value_as_trimmed_string(item) {
                if raw_src.is_empty() {
                    continue;
                }
                if let Some(handle) = extract_source_handle(&raw_src, kb) {
                    push_handle("related", handle);
                } else {
                    link_notes.push(format!("source: {}", truncate_text(&raw_src, 180)));
                }
            }
        }
    }

    (buckets, link_notes, link_targets, count)
}

fn extract_source_handle(raw: &str, kb: &str) -> Option<String> {
    let trimmed = raw.trim();
    let candidate = if let Some(inner) = trimmed
        .strip_prefix("[[")
        .and_then(|s| s.strip_suffix("]]"))
    {
        let base = inner.split(['|', '#', '^']).next()?.trim();
        base.strip_suffix(".md").unwrap_or(base)
    } else {
        trimmed
    };
    if !candidate.is_empty() && is_valid_slug(candidate) {
        if let Some((target_kb, target_id)) = candidate.split_once(':') {
            if target_kb == kb {
                return Some(target_id.to_owned());
            }
        }
        return Some(candidate.to_owned());
    }
    None
}

fn serialize_entry_bytes(
    clean_fm: &BTreeMap<String, Value>,
    sep: &[u8],
    body_bytes: &[u8],
) -> Result<(Vec<u8>, usize), FesError> {
    let mut mapping = serde_yaml::Mapping::new();
    for key in UNIVERSAL_FIELDS {
        if let Some(val) = clean_fm.get(*key) {
            mapping.insert(
                serde_yaml::Value::String((*key).to_owned()),
                json_to_yaml(val),
            );
        }
    }
    for (k, v) in clean_fm {
        if !UNIVERSAL_FIELDS.contains(&k.as_str()) {
            mapping.insert(serde_yaml::Value::String(k.clone()), json_to_yaml(v));
        }
    }
    let raw_yaml = serde_yaml::to_string(&serde_yaml::Value::Mapping(mapping)).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("YAML serialization failed: {e}"),
        )
    })?;
    let trimmed_yaml = raw_yaml
        .strip_prefix("---\n")
        .unwrap_or(&raw_yaml)
        .trim_end_matches(['\r', '\n']);

    let mut out = Vec::with_capacity(trimmed_yaml.len() + body_bytes.len() + 16);
    out.extend_from_slice(b"---\n");
    out.extend_from_slice(trimmed_yaml.as_bytes());
    out.extend_from_slice(b"\n---");
    out.extend_from_slice(sep);
    let fm_len = out.len();
    out.extend_from_slice(body_bytes);
    Ok((out, fm_len))
}

fn map_task_priority(raw: Option<&Value>) -> (String, Option<i64>) {
    let Some(val) = raw else {
        return ("medium".to_owned(), None);
    };
    match val {
        Value::Number(n) => {
            if let Some(num) = n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)) {
                return (numeric_priority_bucket(num).to_owned(), Some(num));
            }
            ("medium".to_owned(), None)
        }
        Value::String(s) => {
            let low = s.trim().to_ascii_lowercase();
            if matches!(low.as_str(), "critical" | "high" | "medium" | "low") {
                return (low, None);
            }
            if let Ok(num) = low.parse::<i64>() {
                return (numeric_priority_bucket(num).to_owned(), Some(num));
            }
            ("medium".to_owned(), None)
        }
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => {
            ("medium".to_owned(), None)
        }
    }
}

fn numeric_priority_bucket(n: i64) -> &'static str {
    if n >= 9 {
        "critical"
    } else if n >= 7 {
        "high"
    } else if n >= 5 {
        "medium"
    } else {
        "low"
    }
}

fn map_task_status(raw: Option<&Value>) -> String {
    let s = raw
        .and_then(value_as_trimmed_string)
        .unwrap_or_else(|| "open".to_owned())
        .to_ascii_lowercase();
    if matches!(
        s.as_str(),
        "open" | "in_progress" | "review" | "done" | "cancelled" | "blocked"
    ) {
        s
    } else {
        "open".to_owned()
    }
}

fn map_relation(raw: Option<String>) -> &'static str {
    let r = raw
        .unwrap_or_else(|| "related".to_owned())
        .trim()
        .to_ascii_lowercase()
        .replace('-', "_");
    if matches!(
        r.as_str(),
        "supports" | "evidence_for" | "corroborates" | "sources" | "answers"
    ) {
        "supports"
    } else if matches!(
        r.as_str(),
        "contradicts" | "refutes" | "corrects" | "checks" | "disputes"
    ) {
        "contradicts"
    } else if matches!(r.as_str(), "depends_on" | "requires" | "supersedes") {
        "depends_on"
    } else {
        "related"
    }
}

pub(crate) fn is_iso_date_str(s: &str) -> bool {
    let t = s.trim();
    let bytes = t.as_bytes();
    let valid_digits = |slice: &[u8]| slice.iter().all(u8::is_ascii_digit);
    match bytes.len() {
        4 => valid_digits(bytes),
        7 => bytes[4] == b'-' && valid_digits(&bytes[..4]) && valid_digits(&bytes[5..]),
        10 => {
            bytes[4] == b'-'
                && bytes[7] == b'-'
                && valid_digits(&bytes[..4])
                && valid_digits(&bytes[5..7])
                && valid_digits(&bytes[8..])
        }
        _ => false,
    }
}

fn is_valid_slug(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_lowercase() || first.is_ascii_digit())
        && chars.all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | ':' | '-' | '/')
        })
}

pub(crate) fn count_out_of_scope_links(
    link_targets: &[String],
    kb_name: &str,
    migrated_ids: &BTreeSet<(String, String)>,
) -> usize {
    link_targets
        .iter()
        .filter(|handle| {
            if let Some((target_kb, target_id)) = handle.split_once(':') {
                !migrated_ids.contains(&(target_kb.to_owned(), target_id.to_owned()))
            } else {
                !migrated_ids.contains(&(kb_name.to_owned(), (*handle).clone()))
            }
        })
        .count()
}

fn coerce_value_for_field_type(ftype: FieldType, val: &Value) -> Option<Value> {
    match ftype {
        FieldType::List => match val {
            Value::String(s) => Some(Value::Array(vec![Value::String(s.clone())])),
            Value::Number(n) => Some(Value::Array(vec![Value::String(n.to_string())])),
            Value::Bool(b) => Some(Value::Array(vec![Value::String(b.to_string())])),
            Value::Array(_) | Value::Object(_) | Value::Null => None,
        },
        FieldType::Text | FieldType::Date | FieldType::Timestamp | FieldType::Ref => match val {
            Value::Number(n) => Some(Value::String(n.to_string())),
            Value::Bool(b) => Some(Value::String(b.to_string())),
            Value::Array(_) | Value::Object(_) => {
                serde_json::to_string(val).ok().map(Value::String)
            }
            Value::String(_) | Value::Null => None,
        },
        FieldType::Select
        | FieldType::Sequence
        | FieldType::Number
        | FieldType::Boolean
        | FieldType::RefList
        | FieldType::Object => None,
    }
}

pub(crate) fn coerce_mixed_scalars_for_schema(
    entries: &mut [(std::path::PathBuf, TransformedEntry)],
    field_types: &BTreeMap<(String, String), FieldType>,
) -> Result<isize, FesError> {
    let mut fm_bytes_delta: isize = 0;
    for (_, entry) in entries.iter_mut() {
        let mut modified = false;
        for (fname, val) in entry.clean_fields.iter_mut() {
            let Some(&ftype) = field_types.get(&(entry.entry_type.clone(), fname.clone())) else {
                continue;
            };
            if let Some(new_val) = coerce_value_for_field_type(ftype, val) {
                *val = new_val;
                modified = true;
            }
        }
        if !modified {
            continue;
        }
        let prev_after = entry.fm_bytes_after;
        let (_, sep, body_bytes, _) = split_frontmatter_bytes(&entry.cleaned_bytes);
        let (new_bytes, new_after) = serialize_entry_bytes(&entry.clean_fields, sep, body_bytes)?;
        fm_bytes_delta += new_after as isize - prev_after as isize;
        entry.cleaned_bytes = new_bytes;
        entry.fm_bytes_after = new_after;

        if entry
            .meta_records
            .iter()
            .any(|r| r.kind == MetaKind::Verification)
        {
            let lossy = String::from_utf8_lossy(&entry.cleaned_bytes);
            let parsed = parse_entry_lenient(&lossy, &entry.id)?;
            for rec in entry
                .meta_records
                .iter_mut()
                .filter(|r| r.kind == MetaKind::Verification)
            {
                if let Ok(target) = MetaAnchorTarget::parse(&rec.target) {
                    if let Ok(hash) = compute_target_hash(&parsed, &target, rec.quote.as_deref()) {
                        rec.value_hash = Some(hash);
                    }
                }
            }
        }
    }
    Ok(fm_bytes_delta)
}
