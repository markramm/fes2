//! Moves the fields that `kb.yaml` declares under `meta_fields:` out of one entry's frontmatter
//! and into `.kb/meta/` records.
//!
//! Each record carries a `sha256:` `value_hash` of the value in RFC 8785 (JCS) form. The bytes of
//! the entry that are not moved stay as they were. See ADR-0055.

use crate::migrate::frontmatter::{split_frontmatter_bytes, value_as_trimmed_string};
use crate::migrate::merge::whole_field_reads_back;
use crate::migrate::records::{
    disambiguate_record_ids, entry_default_ts, make_meta_record, object_timestamp, NewMetaSpec,
};
use chrono::{DateTime, Utc};
use fes2_model::{
    compute_field_value_hash, compute_item_value_hash, extract_item_id, extract_list_item_key,
    extract_source_ref, get_nested_key, mapping_record_data, remove_nested_key, EntryId, ErrorCode,
    FesError, MetaFieldDecl, MetaKind, MetaRecord, PatchOp,
};
use fes2_patch::{apply_patch_ops, try_surgical_strip_list_item_subkeys};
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
    extract_declared_meta_beside_ledger((eid, etype), raw_str, fm_map, declared, &|| Ok(Vec::new()))
}

/// Reads the records an entry's ledger already holds.
pub(crate) type ReadLedger<'a> = &'a dyn Fn() -> Result<Vec<MetaRecord>, FesError>;

/// [`extract_declared_meta_from_markdown`] for an entry that may have a ledger. A whole field stays
/// in the file when the records there would make it read as another value. `read_ledger` is called
/// only when a whole field has something to move.
pub(crate) fn extract_declared_meta_beside_ledger(
    (eid, etype): (&str, &str),
    raw_str: &str,
    fm_map: &BTreeMap<String, Value>,
    declared: &[MetaFieldDecl],
    read_ledger: ReadLedger<'_>,
) -> Result<DeclaredExtractResult, FesError> {
    let entry_ts = entry_default_ts(fm_map);
    let mut records = Vec::new();
    let mut patch_ops = Vec::new();
    let mut list_strip_plans: Vec<ListStripPlan> = Vec::new();
    let mut clean_fields = fm_map.clone();
    let mut moved_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut warnings = Vec::new();

    let (whole_fields, list_splits, obj_splits) = partition_meta_decls(declared);
    {
        let mut acc = SplitAccum {
            clean_fields: &mut clean_fields,
            patch_ops: &mut patch_ops,
            list_strip_plans: &mut list_strip_plans,
            records: &mut records,
            moved_counts: &mut moved_counts,
            warnings: &mut warnings,
        };
        extract_whole_fields(
            eid,
            &whole_fields,
            fm_map,
            (entry_ts, read_ledger),
            &mut acc,
        )?;
        for (field, subkeys) in &list_splits {
            if fm_map.contains_key(field) && is_spelled_twice(fm_map, field) {
                acc.warnings.push(format!(
                    "entry '{eid}': field '{field}' is spelled_twice (both top-level and under 'metadata.{field}'); leaving untouched"
                ));
                continue;
            }
            extract_list_split_field(eid, field, subkeys, fm_map, entry_ts, &mut acc)?;
        }
        for (field, paths) in &obj_splits {
            if fm_map.contains_key(field) && is_spelled_twice(fm_map, field) {
                acc.warnings.push(format!(
                    "entry '{eid}': field '{field}' is spelled_twice (both top-level and under 'metadata.{field}'); leaving untouched"
                ));
                continue;
            }
            extract_object_split_field(eid, field, paths, fm_map, entry_ts, &mut acc)?;
        }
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

    // Apply surgical in-place sub-key line stripping first so untouched keys, quoting,
    // comments, and floats (e.g. `2935308.00`) stay byte-for-byte identical; fall back to
    // `PatchOp::Set` only for flow-syntax lists or unsupported layouts.
    let mut working = raw_str.to_owned();
    for (field, removals, expected_items) in list_strip_plans {
        match try_surgical_strip_list_item_subkeys(&working, &field, &removals, &expected_items)? {
            Some(edited) => working = edited,
            None => patch_ops.push(PatchOp::Set {
                field,
                value: Value::Array(expected_items),
            }),
        }
    }
    let cleaned_bytes = if patch_ops.is_empty() {
        working.into_bytes()
    } else {
        apply_patch_ops(&working, &patch_ops)?.content.into_bytes()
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
    })
}

type PartitionedDecls = (
    BTreeSet<String>,
    BTreeMap<String, BTreeSet<String>>,
    BTreeMap<String, Vec<Vec<String>>>,
);

fn is_spelled_twice(fm_map: &BTreeMap<String, Value>, field: &str) -> bool {
    fm_map
        .get("metadata")
        .and_then(Value::as_object)
        .is_some_and(|meta_obj| meta_obj.contains_key(field))
}

fn extract_whole_fields(
    eid: &str,
    whole_fields: &BTreeSet<String>,
    fm_map: &BTreeMap<String, Value>,
    (entry_ts, read_ledger): (Option<DateTime<Utc>>, ReadLedger<'_>),
    acc: &mut SplitAccum<'_>,
) -> Result<(), FesError> {
    let mut ledger: Option<Vec<MetaRecord>> = None;
    for field in whole_fields {
        // Writer tokens (`reviews`, `checkpoints`, `qa_assessments`) name a writer,
        // never a frontmatter key. A file's own `reviews:` stays content.
        if fes2_model::is_meta_writer_token(field) {
            continue;
        }
        let Some(val) = fm_map.get(field).filter(|v| !v.is_null()) else {
            continue;
        };
        // A double spelling (top-level + nested under `metadata:`) leaves the field
        // alone on this entry, reports `spelled_twice`, and moves nothing.
        if is_spelled_twice(fm_map, field) {
            acc.warnings.push(format!(
                "entry '{eid}': field '{field}' is spelled_twice (both top-level and under 'metadata.{field}'); leaving untouched"
            ));
            continue;
        }
        let mut moved = Vec::new();
        if emit_whole_field_records(field, val, entry_ts, &mut moved) == 0 {
            continue;
        }
        if ledger.is_none() {
            ledger = Some(read_ledger()?);
        }
        let held = ledger.as_deref().unwrap_or_default();
        if !whole_field_reads_back(held, &moved, field, val) {
            acc.warnings.push(format!(
                "entry '{eid}': field '{field}' differs from the value its records in .kb/meta/ give, and moving it would mix the two; leaving it in the file, whose value is the one read"
            ));
            continue;
        }
        acc.records.append(&mut moved);
        *acc.moved_counts.entry(field.clone()).or_insert(0) += 1;
        acc.clean_fields.remove(field);
        acc.patch_ops.push(PatchOp::Unset {
            field: field.clone(),
        });
    }
    Ok(())
}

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

type ListStripPlan = (String, BTreeMap<usize, BTreeSet<String>>, Vec<Value>);

struct SplitAccum<'a> {
    clean_fields: &'a mut BTreeMap<String, Value>,
    patch_ops: &'a mut Vec<PatchOp>,
    list_strip_plans: &'a mut Vec<ListStripPlan>,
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
    let mut key_counts: BTreeMap<String, usize> = BTreeMap::new();
    for item in items {
        if let Some(k) = extract_list_item_key(field, item) {
            *key_counts.entry(k).or_insert(0) += 1;
        }
    }
    let mut new_items = items.clone();
    let mut removals: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();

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
        // Refuse migrating split sub-keys on duplicate-key items because ambiguous keys cannot
        // reattach cleanly on rebuild; require explicit disambiguating `id:` (ADR-0055 §3a.6).
        if key_counts.get(&item_key).copied().unwrap_or(0) > 1 {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "entry '{eid}': duplicate key '{item_key}' in '{field}' prevents safely moving split meta sub-keys; add explicit unique 'id:' to each duplicate item first"
                ),
            ));
        }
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
                removals.entry(idx).or_default().insert(sk.clone());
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

    if !removals.is_empty() {
        let new_val = Value::Array(new_items.clone());
        acc.clean_fields.insert(field.to_owned(), new_val);
        acc.list_strip_plans
            .push((field.to_owned(), removals, new_items));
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
    eid: &str,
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
        // An explicit null is not a value to record, so it stays in the file.
        if get_nested_key(&remaining, path).is_none_or(Value::is_null) {
            continue;
        }
        if let Some(val) = remove_nested_key(&mut remaining, path) {
            extracted.push((path.join("."), val));
        }
    }
    if extracted.is_empty() {
        return Ok(());
    }
    if remaining.as_object().is_some_and(serde_json::Map::is_empty) {
        acc.warnings.push(format!(
            "entry '{eid}': every key of '{field}' is declared meta; moving them would leave an empty mapping that its records could not be checked against, so '{field}' stays in the file"
        ));
        return Ok(());
    }
    let value_hash = compute_field_value_hash(field, &remaining)?;
    let target = format!("field:{field}");
    for (sub_joined, val) in extracted {
        let full_key = format!("{field}.{sub_joined}");
        let data = mapping_record_data(field, &sub_joined, val);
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
    acc.clean_fields.insert(field.to_owned(), remaining.clone());
    acc.patch_ops.push(PatchOp::Set {
        field: field.to_owned(),
        value: remaining,
    });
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
    } else if matches!(
        key,
        "work_log" | "updates" | "qa_notes" | "fact_check" | "status_change_log"
    ) {
        MetaKind::WorkLog
    } else {
        MetaKind::PassLog
    };
    let before = records.len();
    match val {
        Value::Array(items) => {
            for item in items {
                if let Some(rec) = build_whole_record(key, item, kind, true, entry_ts) {
                    records.push(rec);
                }
            }
        }
        Value::Object(_) | Value::String(_) | Value::Bool(_) | Value::Number(_) => {
            if let Some(rec) = build_whole_record(key, val, kind, false, entry_ts) {
                records.push(rec);
            }
        }
        Value::Null => {}
    }
    records.len().saturating_sub(before)
}

/// Builds a whole-field meta record (see ADR-0055 §3.2):
/// - List fields write one record per item: `data = {"source_key": key, "value": item}`.
///   An empty item is recorded too, because the whole list leaves the file.
/// - Non-list values mark `shape: "value"`: `data = {"source_key": key, "value": item, "shape": "value"}`.
fn build_whole_record(
    key: &str,
    item: &Value,
    kind: MetaKind,
    from_list: bool,
    entry_ts: Option<DateTime<Utc>>,
) -> Option<MetaRecord> {
    let (note, rec_ts) = match item {
        Value::Object(map) => {
            if map.is_empty() && !from_list {
                return None;
            }
            let ts = object_timestamp(map, LOG_TS_KEYS).or(entry_ts);
            (format!("Moved declared {key}"), ts)
        }
        Value::String(s) => {
            if s.trim().is_empty() && !from_list {
                return None;
            }
            (format!("Moved declared {key}: {}", s.trim()), entry_ts)
        }
        Value::Bool(b) => (format!("Moved declared {key}: {b}"), entry_ts),
        Value::Number(n) => (format!("Moved declared {key}: {n}"), entry_ts),
        Value::Array(arr) => {
            if arr.is_empty() && !from_list {
                return None;
            }
            (
                format!("Moved declared {key} ({} items)", arr.len()),
                entry_ts,
            )
        }
        Value::Null if from_list => (format!("Moved declared {key}"), entry_ts),
        Value::Null => return None,
    };
    let mut data = BTreeMap::new();
    data.insert("source_key".to_owned(), Value::String(key.to_owned()));
    data.insert("value".to_owned(), item.clone());
    if !from_list {
        data.insert("shape".to_owned(), Value::String("value".to_owned()));
    }
    Some(make_meta_record(NewMetaSpec {
        kind,
        target: "entry",
        quote: None,
        value_hash: None,
        source_ref: None,
        verdict: None,
        data,
        note,
        ts: rec_ts,
    }))
}
