//! Pure per-entry ADR-0055 declared `meta_fields:` extractor.
//!
//! Moves ONLY fields/sub-keys declared in `kb.yaml` `meta_fields:` into `.kb/meta/` records
//! with RFC 8785 JCS `sha256:` `value_hash` and preserves all untouched entry bytes verbatim.

use crate::ops_migrate_logs::{
    disambiguate_record_ids, entry_default_ts, make_meta_record, object_timestamp, NewMetaSpec,
};
use crate::ops_migrate_transform::value_as_trimmed_string;
use crate::ops_migrate_yaml::split_frontmatter_bytes;
use chrono::{DateTime, Utc};
use fes2_model::{
    compute_item_value_hash, compute_object_split_value_hash, extract_item_id,
    extract_list_item_key, extract_source_ref, remove_nested_key, EntryId, ErrorCode, FesError,
    MetaFieldDecl, MetaKind, MetaRecord, PatchOp,
};
use fes2_patch::apply_patch_ops;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const LOG_TS_KEYS: &[&str] = &[
    "timestamp",
    "ts",
    "date",
    "verified_at",
    "reviewed_at",
    "at",
];

/// Outcome of extracting declared `meta_fields` from one entry's raw Markdown bytes.
pub struct DeclaredExtractResult {
    pub id: String,
    pub entry_type: String,
    pub clean_fields: BTreeMap<String, Value>,
    pub cleaned_bytes: Vec<u8>,
    pub fm_bytes_before: usize,
    pub fm_bytes_after: usize,
    pub meta_records: Vec<MetaRecord>,
    pub moved_counts: BTreeMap<String, usize>,
    pub warnings: Vec<String>,
    pub type_normalized: bool,
}

/// Core reusable extractor: given entry markdown + parsed frontmatter + declared `meta_fields`,
/// surgically moves ONLY declared fields/sub-keys into `.kb/meta/` records with RFC 8785 JCS
/// `sha256:` `value_hash` and preserves all untouched bytes verbatim.
pub fn extract_declared_meta_from_markdown(
    eid: &str,
    etype: &str,
    raw_str: &str,
    fm_map: &BTreeMap<String, Value>,
    declared: &[MetaFieldDecl],
) -> Result<DeclaredExtractResult, FesError> {
    let entry_ts = entry_default_ts(fm_map);
    let mut records = Vec::new();
    let mut patch_ops = Vec::new();
    let mut clean_fields = fm_map.clone();
    let mut moved_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut warnings = Vec::new();

    let (whole_fields, list_splits, obj_splits) = partition_meta_decls(declared);

    for field in &whole_fields {
        let Some(val) = fm_map.get(field).filter(|v| !v.is_null()) else {
            continue;
        };
        if emit_whole_field_records(field, val, entry_ts, &mut records) > 0 {
            *moved_counts.entry(field.clone()).or_insert(0) += 1;
            clean_fields.remove(field);
            patch_ops.push(PatchOp::Unset {
                field: field.clone(),
            });
        }
    }

    for (field, subkeys) in &list_splits {
        extract_list_split_field(
            eid,
            field,
            subkeys,
            fm_map,
            entry_ts,
            &mut SplitAccum {
                clean_fields: &mut clean_fields,
                patch_ops: &mut patch_ops,
                records: &mut records,
                moved_counts: &mut moved_counts,
                warnings: &mut warnings,
            },
        )?;
    }

    for (field, paths) in &obj_splits {
        extract_object_split_field(
            field,
            paths,
            fm_map,
            entry_ts,
            &mut SplitAccum {
                clean_fields: &mut clean_fields,
                patch_ops: &mut patch_ops,
                records: &mut records,
                moved_counts: &mut moved_counts,
                warnings: &mut warnings,
            },
        )?;
    }

    disambiguate_record_ids(&mut records);
    if !records.is_empty() {
        EntryId::parse_lenient(eid).map_err(|err| {
            FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "cannot write {} meta record(s) for invalid entry id '{eid}': {}",
                    records.len(),
                    err.message
                ),
            )
        })?;
    }

    let cleaned_bytes = if patch_ops.is_empty() {
        raw_str.as_bytes().to_vec()
    } else {
        apply_patch_ops(raw_str, &patch_ops)?.content.into_bytes()
    };
    let fm_bytes_before = split_frontmatter_bytes(raw_str.as_bytes()).3;
    let fm_bytes_after = split_frontmatter_bytes(&cleaned_bytes).3;
    Ok(DeclaredExtractResult {
        id: eid.to_owned(),
        entry_type: etype.to_owned(),
        clean_fields,
        cleaned_bytes,
        fm_bytes_before,
        fm_bytes_after,
        meta_records: records,
        moved_counts,
        warnings,
        type_normalized: false,
    })
}

type PartitionedDecls = (
    BTreeSet<String>,
    BTreeMap<String, BTreeSet<String>>,
    BTreeMap<String, Vec<Vec<String>>>,
);

fn partition_meta_decls(declared: &[MetaFieldDecl]) -> PartitionedDecls {
    let mut whole_fields = BTreeSet::new();
    let mut list_splits: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut obj_splits: BTreeMap<String, Vec<Vec<String>>> = BTreeMap::new();
    for decl in declared {
        match decl {
            MetaFieldDecl::Whole(f) => {
                whole_fields.insert(f.clone());
            }
            MetaFieldDecl::ListItemSubKey { field, subkey } => {
                list_splits
                    .entry(field.clone())
                    .or_default()
                    .insert(subkey.clone());
            }
            MetaFieldDecl::SubKey { field, subkeys } => {
                obj_splits
                    .entry(field.clone())
                    .or_default()
                    .push(subkeys.clone());
            }
        }
    }
    (whole_fields, list_splits, obj_splits)
}

struct SplitAccum<'a> {
    clean_fields: &'a mut BTreeMap<String, Value>,
    patch_ops: &'a mut Vec<PatchOp>,
    records: &'a mut Vec<MetaRecord>,
    moved_counts: &'a mut BTreeMap<String, usize>,
    warnings: &'a mut Vec<String>,
}

fn extract_list_split_field(
    eid: &str,
    field: &str,
    subkeys: &BTreeSet<String>,
    fm_map: &BTreeMap<String, Value>,
    entry_ts: Option<DateTime<Utc>>,
    acc: &mut SplitAccum<'_>,
) -> Result<(), FesError> {
    let Some(Value::Array(items)) = fm_map.get(field) else {
        return Ok(());
    };
    let mut new_items = items.clone();
    let mut changed = false;

    for (idx, item) in items.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let mut extracted_subkeys = BTreeMap::new();
        for sk in subkeys {
            if let Some(v) = obj.get(sk) {
                if !v.is_null() {
                    extracted_subkeys.insert(sk.clone(), v.clone());
                }
            }
        }
        if extracted_subkeys.is_empty() {
            continue;
        }
        let Some(item_key) = extract_list_item_key(field, item) else {
            acc.warnings.push(format!(
                "entry '{eid}': cannot move split sub-key(s) from '{field}[{idx}]' because item has no key (add url/title for sources or id: for list items)"
            ));
            continue;
        };
        let value_hash = compute_item_value_hash(field, item)?;
        let mut data = BTreeMap::new();
        data.insert("source_key".to_owned(), Value::String(field.to_owned()));
        data.insert("source_index".to_owned(), Value::Number(idx.into()));
        let source_ref = if field.eq_ignore_ascii_case("sources") {
            if let Some(explicit_id) = extract_item_id(item) {
                data.insert("item_id".to_owned(), Value::String(explicit_id));
            }
            extract_source_ref(item).or_else(|| Some(item_key.clone()))
        } else {
            data.insert("item_id".to_owned(), Value::String(item_key.clone()));
            obj.get("url")
                .and_then(value_as_trimmed_string)
                .filter(|s| !s.is_empty())
        };
        for (sk, val) in &extracted_subkeys {
            data.insert(sk.clone(), val.clone());
            let metric_key = format!("{field}[].{sk}");
            *acc.moved_counts.entry(metric_key).or_insert(0) += 1;
            if let Some(new_obj) = new_items[idx].as_object_mut() {
                new_obj.remove(sk);
                changed = true;
            }
        }
        let (kind, verdict) = infer_split_record_kind_and_verdict(field, &extracted_subkeys);
        let rec_ts = object_timestamp(obj, LOG_TS_KEYS).or(entry_ts);
        let target = format!("field:{field}");
        acc.records.push(make_meta_record(NewMetaSpec {
            kind,
            target: &target,
            quote: None,
            value_hash: Some(value_hash),
            source_ref,
            verdict: verdict.as_deref(),
            data,
            note: format!("Moved declared {field}[{item_key}] metadata"),
            ts: rec_ts,
        }));
    }

    if changed {
        let new_val = Value::Array(new_items);
        acc.clean_fields.insert(field.to_owned(), new_val.clone());
        acc.patch_ops.push(PatchOp::Set {
            field: field.to_owned(),
            value: new_val,
        });
    }
    Ok(())
}

fn infer_split_record_kind_and_verdict(
    field: &str,
    extracted: &BTreeMap<String, Value>,
) -> (MetaKind, Option<String>) {
    if field.eq_ignore_ascii_case("sources") {
        let verdict = match extracted.get("verified").and_then(Value::as_bool) {
            Some(true) => Some("verified".to_owned()),
            Some(false) | None => Some("unconfirmed".to_owned()),
        };
        return (MetaKind::Verification, verdict);
    }
    if field.eq_ignore_ascii_case("claims") {
        let verdict = extracted
            .get("outcome")
            .and_then(value_as_trimmed_string)
            .filter(|s| !s.is_empty())
            .or_else(|| Some("unconfirmed".to_owned()));
        return (MetaKind::Verification, verdict);
    }
    (MetaKind::Comment, None)
}

fn extract_object_split_field(
    field: &str,
    paths: &[Vec<String>],
    fm_map: &BTreeMap<String, Value>,
    entry_ts: Option<DateTime<Utc>>,
    acc: &mut SplitAccum<'_>,
) -> Result<(), FesError> {
    let Some(orig @ Value::Object(_)) = fm_map.get(field) else {
        return Ok(());
    };
    let mut remaining = orig.clone();
    let mut extracted: Vec<(String, Value)> = Vec::new();
    for path in paths {
        if let Some(val) = remove_nested_key(&mut remaining, path) {
            if !val.is_null() {
                extracted.push((path.join("."), val));
            }
        }
    }
    if extracted.is_empty() {
        return Ok(());
    }
    let value_hash = compute_object_split_value_hash(Some(&remaining), paths)?;
    let target = format!("field:{field}");
    for (sub_joined, val) in extracted {
        let full_key = format!("{field}.{sub_joined}");
        let mut data = BTreeMap::new();
        data.insert("source_key".to_owned(), Value::String(full_key.clone()));
        data.insert("subkey".to_owned(), Value::String(sub_joined));
        data.insert("value".to_owned(), val);
        acc.records.push(make_meta_record(NewMetaSpec {
            kind: MetaKind::Comment,
            target: &target,
            quote: None,
            value_hash: Some(value_hash.clone()),
            source_ref: None,
            verdict: None,
            data,
            note: format!("Moved declared sub-key {full_key}"),
            ts: entry_ts,
        }));
        *acc.moved_counts.entry(full_key).or_insert(0) += 1;
    }
    let is_empty_obj = remaining.as_object().is_some_and(serde_json::Map::is_empty);
    if is_empty_obj {
        acc.clean_fields.remove(field);
        acc.patch_ops.push(PatchOp::Unset {
            field: field.to_owned(),
        });
    } else {
        acc.clean_fields.insert(field.to_owned(), remaining.clone());
        acc.patch_ops.push(PatchOp::Set {
            field: field.to_owned(),
            value: remaining,
        });
    }
    Ok(())
}

fn emit_whole_field_records(
    key: &str,
    val: &Value,
    entry_ts: Option<DateTime<Utc>>,
    records: &mut Vec<MetaRecord>,
) -> usize {
    let kind = if matches!(key, "verification" | "verified" | "verification_log") {
        MetaKind::Verification
    } else if matches!(key, "work_log" | "updates" | "qa_notes" | "fact_check") {
        MetaKind::WorkLog
    } else {
        MetaKind::PassLog
    };
    let before = records.len();
    match val {
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                if let Some(rec) = build_whole_record(key, item, kind, Some(idx), entry_ts) {
                    records.push(rec);
                }
            }
        }
        Value::Object(_) | Value::String(_) | Value::Bool(_) | Value::Number(_) => {
            if let Some(rec) = build_whole_record(key, val, kind, None, entry_ts) {
                records.push(rec);
            }
        }
        Value::Null => {}
    }
    records.len().saturating_sub(before)
}

fn build_whole_record(
    key: &str,
    item: &Value,
    kind: MetaKind,
    item_idx: Option<usize>,
    entry_ts: Option<DateTime<Utc>>,
) -> Option<MetaRecord> {
    let mut data = BTreeMap::new();
    let (verdict, note, rec_ts) = match item {
        Value::Object(map) => {
            if map.is_empty() {
                return None;
            }
            for (k, v) in map {
                data.insert(k.clone(), v.clone());
            }
            let verdict = ["verdict", "decision", "outcome"]
                .into_iter()
                .find_map(|c| map.get(c).and_then(value_as_trimmed_string))
                .filter(|s| !s.is_empty());
            let ts = object_timestamp(map, LOG_TS_KEYS).or(entry_ts);
            (verdict, format!("Moved declared {key}"), ts)
        }
        Value::String(s) => {
            if s.trim().is_empty() {
                return None;
            }
            data.insert("raw_text".to_owned(), Value::String(s.clone()));
            (
                None,
                format!("Moved declared {key}: {}", s.trim()),
                entry_ts,
            )
        }
        Value::Bool(b) => {
            data.insert("value".to_owned(), Value::Bool(*b));
            (None, format!("Moved declared {key}: {b}"), entry_ts)
        }
        Value::Number(n) => {
            data.insert("value".to_owned(), Value::Number(n.clone()));
            (None, format!("Moved declared {key}: {n}"), entry_ts)
        }
        Value::Array(arr) => {
            if arr.is_empty() {
                return None;
            }
            data.insert("items".to_owned(), item.clone());
            (
                None,
                format!("Moved declared {key} ({} items)", arr.len()),
                entry_ts,
            )
        }
        Value::Null => return None,
    };
    if let Some(prev) = data.get("source_key").cloned() {
        data.insert("v1_source_key".to_owned(), prev);
    }
    data.insert("source_key".to_owned(), Value::String(key.to_owned()));
    if let Some(idx) = item_idx {
        if let Some(prev) = data.get("pass_index").cloned() {
            data.insert("v1_pass_index".to_owned(), prev);
        }
        data.insert("pass_index".to_owned(), Value::Number(idx.into()));
    }
    Some(make_meta_record(NewMetaSpec {
        kind,
        target: "entry",
        quote: None,
        value_hash: None,
        source_ref: None,
        verdict: verdict.as_deref(),
        data,
        note,
        ts: rec_ts,
    }))
}
