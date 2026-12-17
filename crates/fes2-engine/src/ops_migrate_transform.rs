use fes2_model::{ErrorCode, FesError, MetaRecord, PatchOp};
use fes2_patch::{apply_patch_ops, parse_entry, parse_entry_lenient};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::ops_migrate_meta::extract_meta_records;
use crate::ops_migrate_rels::normalize_links_and_events;
use crate::ops_migrate_types::{
    apply_preserve_v2_type, can_preserve_v2_frontmatter, TypeNormalizer,
};
use crate::ops_migrate_yaml::{
    has_yaml_alias_or_anchor, json_to_yaml, parse_yaml_frontmatter, split_frontmatter_bytes,
};

pub(crate) use crate::ops_migrate_rels::count_out_of_scope_links;

const STRIP_KEYS: &[&str] = &[
    "claims",
    "sources",
    "updates",
    "verification",
    "last_verified",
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
    pub emitted_relations: BTreeSet<String>,
    pub raw_bytes: Vec<u8>,
    pub cleaned_bytes: Vec<u8>,
    pub fm_bytes_before: usize,
    pub fm_bytes_after: usize,
    pub meta_records: Vec<MetaRecord>,
    pub tier3_downgrades: usize,
    pub yaml_aliases_resolved: usize,
    pub relations_normalized: usize,
    pub link_targets: Vec<String>,
    pub type_normalized: bool,
}

pub(crate) fn transform_markdown_bytes(
    kb: &str,
    rel_path: &Path,
    raw: &[u8],
    normalizer: &TypeNormalizer,
    schema_types: &BTreeSet<String>,
    is_valid_v2: bool,
) -> Result<TransformedEntry, FesError> {
    let (fm_inner, sep, body_bytes, fm_bytes_before) = split_frontmatter_bytes(raw);
    let fm_str = std::str::from_utf8(fm_inner).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("non-UTF-8 frontmatter in '{}': {e}", rel_path.display()),
        )
    })?;
    let yaml_aliases_resolved = usize::from(has_yaml_alias_or_anchor(fm_str));
    let mut fm_map = parse_yaml_frontmatter(fm_str, rel_path)?;

    let stem = rel_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("entry");
    let eid = fm_map
        .get("id")
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| stem.to_owned());
    let raw_etype = fm_map
        .get("type")
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "note".to_owned());
    let etype = normalizer.resolve(&raw_etype, schema_types)?;
    let type_normalized = normalizer.is_active() && etype != raw_etype;

    if can_preserve_v2_frontmatter(raw, &fm_map, &etype, STRIP_KEYS, is_valid_v2) {
        let (cleaned_bytes, fm_bytes_after, changed_type) =
            apply_preserve_v2_type(raw, &etype, type_normalized, &mut fm_map)?;
        return Ok(TransformedEntry {
            id: eid,
            entry_type: etype,
            clean_fields: fm_map,
            emitted_relations: BTreeSet::new(),
            raw_bytes: raw.to_vec(),
            cleaned_bytes,
            fm_bytes_before,
            fm_bytes_after,
            meta_records: Vec::new(),
            tier3_downgrades: 0,
            yaml_aliases_resolved: 0,
            relations_normalized: 0,
            link_targets: Vec::new(),
            type_normalized: changed_type,
        });
    }

    transform_v1_entry(
        V1TransformArgs {
            kb,
            eid,
            etype,
            raw,
            sep,
            body_bytes,
            fm_bytes_before,
            yaml_aliases_resolved,
            type_normalized,
            is_valid_v2,
        },
        &fm_map,
    )
}

struct V1TransformArgs<'a> {
    kb: &'a str,
    eid: String,
    etype: String,
    raw: &'a [u8],
    sep: &'a [u8],
    body_bytes: &'a [u8],
    fm_bytes_before: usize,
    yaml_aliases_resolved: usize,
    type_normalized: bool,
    is_valid_v2: bool,
}

fn transform_v1_entry(
    args: V1TransformArgs<'_>,
    fm_map: &BTreeMap<String, Value>,
) -> Result<TransformedEntry, FesError> {
    let body_lossy = String::from_utf8_lossy(args.body_bytes);
    let title = fm_map
        .get("title")
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty())
        .or_else(|| extract_first_h1(&body_lossy))
        .unwrap_or_else(|| args.eid.clone());

    let (mut clean_fm, mut normalized_snapshot) =
        build_clean_frontmatter(fm_map, &args.eid, &title, &args.etype, args.is_valid_v2);
    let mut normalized =
        normalize_links_and_events(args.kb, &args.eid, &args.etype, fm_map, &clean_fm);
    let mut emitted_relations = BTreeSet::new();
    for (rel_name, handles) in normalized.buckets {
        if !handles.is_empty() {
            emitted_relations.insert(rel_name.clone());
            merge_relation_handles(&mut clean_fm, &rel_name, handles, &mut normalized_snapshot);
        }
    }
    if !normalized_snapshot.is_empty() {
        let mut data = BTreeMap::new();
        data.insert(
            "source_key".to_owned(),
            Value::String("v1_snapshot".to_owned()),
        );
        data.insert(
            "v1_normalized_fields".to_owned(),
            Value::Object(normalized_snapshot.into_iter().collect()),
        );
        normalized
            .link_items
            .push(crate::ops_migrate_rels::LinkMetaItem {
                note: "Archived original v1 values before structural normalization".to_owned(),
                data,
            });
    }

    let (cleaned_bytes, fm_bytes_after) = render_migrated_entry_bytes(
        args.raw,
        &clean_fm,
        args.sep,
        args.body_bytes,
        args.yaml_aliases_resolved,
    )?;
    let cleaned_lossy = String::from_utf8_lossy(&cleaned_bytes);
    let parsed_cleaned = parse_entry_lenient(&cleaned_lossy, &args.eid)?;
    let (meta_records, tier3_downgrades) = extract_meta_records(
        fm_map,
        &clean_fm,
        &parsed_cleaned,
        &body_lossy,
        &normalized.link_items,
    )?;

    Ok(TransformedEntry {
        id: args.eid,
        entry_type: args.etype,
        clean_fields: clean_fm,
        emitted_relations,
        raw_bytes: args.raw.to_vec(),
        cleaned_bytes,
        fm_bytes_before: args.fm_bytes_before,
        fm_bytes_after,
        meta_records,
        tier3_downgrades,
        yaml_aliases_resolved: args.yaml_aliases_resolved,
        relations_normalized: normalized.count,
        link_targets: normalized.link_targets,
        type_normalized: args.type_normalized,
    })
}

fn merge_relation_handles(
    clean_fm: &mut BTreeMap<String, Value>,
    rel_name: &str,
    handles: Vec<String>,
    snapshot: &mut BTreeMap<String, Value>,
) {
    let mut merged: Vec<String> = match clean_fm.get(rel_name) {
        Some(existing @ Value::Array(arr)) => {
            let mut items = Vec::with_capacity(arr.len());
            let mut dropped_any = false;
            for item in arr {
                match value_as_trimmed_string(item) {
                    Some(s) if !s.is_empty() => items.push(s),
                    Some(_) | None => dropped_any = true,
                }
            }
            if dropped_any {
                snapshot
                    .entry(rel_name.to_owned())
                    .or_insert_with(|| existing.clone());
            }
            items
        }
        Some(Value::String(s)) if !s.trim().is_empty() => vec![s.trim().to_owned()],
        Some(Value::String(_) | Value::Null) | None => Vec::new(),
        Some(other @ (Value::Bool(_) | Value::Number(_) | Value::Object(_))) => {
            snapshot
                .entry(rel_name.to_owned())
                .or_insert_with(|| other.clone());
            Vec::new()
        }
    };
    for h in handles {
        if !merged.contains(&h) {
            merged.push(h);
        }
    }
    clean_fm.insert(
        rel_name.to_owned(),
        Value::Array(merged.into_iter().map(Value::String).collect()),
    );
}

fn render_migrated_entry_bytes(
    raw: &[u8],
    clean_fm: &BTreeMap<String, Value>,
    sep: &[u8],
    body_bytes: &[u8],
    yaml_aliases_resolved: usize,
) -> Result<(Vec<u8>, usize), FesError> {
    if yaml_aliases_resolved == 0 {
        if let Ok(raw_str) = std::str::from_utf8(raw) {
            if let Ok(parsed) = parse_entry(raw_str) {
                let mut ops = Vec::new();
                for existing_key in parsed.fields.keys() {
                    if !clean_fm.contains_key(existing_key)
                        && !matches!(existing_key.as_str(), "id" | "title" | "type")
                    {
                        ops.push(PatchOp::Unset {
                            field: existing_key.clone(),
                        });
                    }
                }
                for (k, v) in clean_fm {
                    if parsed.fields.get(k) != Some(v) {
                        ops.push(PatchOp::Set {
                            field: k.clone(),
                            value: v.clone(),
                        });
                    }
                }
                if let Ok(patched) = apply_patch_ops(raw_str, &ops) {
                    if patched.parsed.fields == *clean_fm {
                        let bytes = patched.content.into_bytes();
                        let fm_len = split_frontmatter_bytes(&bytes).3;
                        return Ok((bytes, fm_len));
                    }
                }
            }
        }
    }
    serialize_entry_bytes(clean_fm, sep, body_bytes)
}

pub(crate) fn value_as_trimmed_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_owned()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

pub(crate) fn extract_first_h1(body: &str) -> Option<String> {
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

struct CleanFieldCtx<'a> {
    etype: &'a str,
    is_valid_v2: bool,
    fm: &'a BTreeMap<String, Value>,
}

fn build_clean_frontmatter(
    fm: &BTreeMap<String, Value>,
    eid: &str,
    title: &str,
    etype: &str,
    is_valid_v2: bool,
) -> (BTreeMap<String, Value>, BTreeMap<String, Value>) {
    let mut clean = BTreeMap::new();
    let mut snapshot = BTreeMap::new();
    clean.insert("id".to_owned(), Value::String(eid.to_owned()));
    clean.insert("title".to_owned(), Value::String(title.to_owned()));
    clean.insert("type".to_owned(), Value::String(etype.to_owned()));

    let ctx = CleanFieldCtx {
        etype,
        is_valid_v2,
        fm,
    };
    for (k, v) in fm {
        if STRIP_KEYS.contains(&k.as_str())
            || matches!(k.as_str(), "id" | "title" | "type")
            || v.is_null()
        {
            continue;
        }
        apply_clean_field(k, v, &ctx, &mut clean, &mut snapshot);
    }

    if etype == "task" && !is_valid_v2 {
        clean
            .entry("status".to_owned())
            .or_insert_with(|| Value::String("open".to_owned()));
        clean
            .entry("priority".to_owned())
            .or_insert_with(|| Value::String("medium".to_owned()));
    }
    (clean, snapshot)
}

fn apply_clean_field(
    k: &str,
    v: &Value,
    ctx: &CleanFieldCtx<'_>,
    clean: &mut BTreeMap<String, Value>,
    snapshot: &mut BTreeMap<String, Value>,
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
                if norm.len() != items.len() {
                    snapshot.insert(k.to_owned(), v.clone());
                }
                clean.insert(k.to_owned(), Value::Array(norm));
            }
            Value::String(s) => {
                clean.insert(k.to_owned(), Value::Array(vec![Value::String(s.clone())]));
            }
            Value::Bool(_) | Value::Number(_) | Value::Object(_) | Value::Null => {
                snapshot.insert(k.to_owned(), v.clone());
            }
        }
        return;
    }
    if k == "summary" {
        if let Some(s) = value_as_trimmed_string(v) {
            clean.insert(k.to_owned(), Value::String(s));
        } else {
            snapshot.insert(k.to_owned(), v.clone());
        }
        return;
    }
    if ctx.etype == "task"
        && !ctx.is_valid_v2
        && apply_task_clean_field(k, v, ctx.fm, clean, snapshot)
    {
        return;
    }
    clean.insert(k.to_owned(), v.clone());
}

fn apply_task_clean_field(
    k: &str,
    v: &Value,
    fm: &BTreeMap<String, Value>,
    clean: &mut BTreeMap<String, Value>,
    snapshot: &mut BTreeMap<String, Value>,
) -> bool {
    if k == "status" {
        let (status_str, fell_back) = preserve_task_status(Some(v));
        if fell_back && !v.is_null() && v.as_str() != Some("") {
            snapshot.insert("status".to_owned(), v.clone());
        }
        clean.insert(k.to_owned(), Value::String(status_str));
        return true;
    }
    if k == "priority" {
        let (prio_str, prio_rank, lossy) = map_task_priority(Some(v));
        clean.insert("priority".to_owned(), Value::String(prio_str));
        let mut rank_blocked = false;
        if let Some(rank) = prio_rank {
            if !fm.contains_key("rank") {
                clean.insert("rank".to_owned(), Value::Number(rank.into()));
            } else {
                rank_blocked = true;
            }
        }
        if lossy || rank_blocked {
            snapshot.insert("priority".to_owned(), v.clone());
        }
        return true;
    }
    if k == "rank" {
        match v {
            Value::Number(n) if n.as_i64().is_some() => {
                clean.insert(k.to_owned(), v.clone());
            }
            Value::String(s) => {
                if let Ok(parsed) = s.trim().parse::<i64>() {
                    clean.insert(k.to_owned(), Value::Number(parsed.into()));
                } else {
                    snapshot.insert("rank".to_owned(), v.clone());
                }
            }
            Value::Number(_)
            | Value::Bool(_)
            | Value::Array(_)
            | Value::Object(_)
            | Value::Null => {
                snapshot.insert("rank".to_owned(), v.clone());
            }
        }
        return true;
    }
    false
}

pub(crate) fn serialize_entry_bytes(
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

fn map_task_priority(raw: Option<&Value>) -> (String, Option<i64>, bool) {
    let Some(val) = raw else {
        return ("medium".to_owned(), None, false);
    };
    match val {
        Value::Number(n) => {
            if let Some(num) = n.as_i64() {
                return (numeric_priority_bucket(num).to_owned(), Some(num), false);
            }
            if let Some(f) = n.as_f64() {
                let num = f as i64;
                return (numeric_priority_bucket(num).to_owned(), Some(num), true);
            }
            ("medium".to_owned(), None, true)
        }
        Value::String(s) => {
            let low = s.trim().to_ascii_lowercase();
            if matches!(low.as_str(), "critical" | "high" | "medium" | "low") {
                return (low, None, false);
            }
            if let Ok(num) = low.parse::<i64>() {
                return (numeric_priority_bucket(num).to_owned(), Some(num), false);
            }
            ("medium".to_owned(), None, true)
        }
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => {
            ("medium".to_owned(), None, true)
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

fn preserve_task_status(raw: Option<&Value>) -> (String, bool) {
    match raw
        .and_then(value_as_trimmed_string)
        .filter(|s| !s.is_empty())
    {
        Some(s) => (s, false),
        None => ("open".to_owned(), true),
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
