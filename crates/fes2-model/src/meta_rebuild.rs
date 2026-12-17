//! Canonical meta-field rebuild, delete-boundary slicing, tolerant JSONL parsing, and
//! list-item key extraction for `.kb/meta/<encoded-id>.jsonl` (ADR-0055).

use crate::error::FesError;
use crate::jcs::{compute_item_value_hash, jcs_sha256_value_hash};
use crate::meta::{MetaKind, MetaRecord};
use crate::meta_decl::MetaFieldDecl;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// One skipped malformed line from tolerant `.kb/meta/` JSONL parsing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SkippedMetaLine {
    pub line_number: usize,
    pub error: String,
}

/// Result of tolerant `.kb/meta/<encoded>.jsonl` parsing with delete-boundary slicing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedMetaLedger {
    /// All valid records parsed from the file (including before any `deleted` boundary).
    pub all_records: Vec<MetaRecord>,
    /// Active records strictly AFTER the latest `work_log` record with `verdict == "deleted"`.
    pub active_records: Vec<MetaRecord>,
    /// Malformed non-blank JSON lines skipped during tolerant parsing.
    pub skipped_lines: Vec<SkippedMetaLine>,
}

/// Diagnostic entry for a stale or orphaned meta record encountered during rebuild.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MetaRebuildDiagnostic {
    pub record_id: String,
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_key: Option<String>,
    pub reason: String,
}

/// Result of canonical `rebuild_meta_fields` over frontmatter + `.kb/meta/` records.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RebuiltMetaFields {
    pub fields: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_records: Vec<MetaRebuildDiagnostic>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orphaned_records: Vec<MetaRebuildDiagnostic>,
}

/// Returns `true` when `record` marks a deletion boundary (`work_log` with `verdict: "deleted"` or `data.tombstone: true`).
pub fn is_delete_boundary_record(record: &MetaRecord) -> bool {
    record.kind == MetaKind::WorkLog
        && (record
            .verdict
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case("deleted"))
            || record.data.get("tombstone") == Some(&Value::Bool(true)))
}

/// Slices `records` to only those strictly AFTER the latest delete boundary, so a re-created
/// entry with the same ID never reads historical records from before deletion.
pub fn active_records_after_delete(records: &[MetaRecord]) -> &[MetaRecord] {
    match records.iter().rposition(is_delete_boundary_record) {
        Some(idx) => &records[idx + 1..],
        None => records,
    }
}

/// Tolerantly parses `.kb/meta/<encoded>.jsonl`: skips blank lines and malformed lines (recording
/// them in `skipped_lines`) and slices `active_records` after the latest `deleted` boundary.
pub fn parse_meta_jsonl_tolerant(raw: &str) -> ParsedMetaLedger {
    let mut all_records = Vec::new();
    let mut skipped_lines = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match serde_json::from_str::<MetaRecord>(trimmed) {
            Ok(rec) => all_records.push(rec),
            Err(err) => skipped_lines.push(SkippedMetaLine {
                line_number: idx + 1,
                error: err.to_string(),
            }),
        }
    }
    let active_records = active_records_after_delete(&all_records).to_vec();
    ParsedMetaLedger {
        all_records,
        active_records,
        skipped_lines,
    }
}

/// Extracts a trimmed non-empty string key from a JSON scalar (`String` or `Number`).
pub fn value_as_key_str(val: &Value) -> Option<String> {
    match val {
        Value::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_owned())
        }
        Value::Number(n) => Some(n.to_string()),
        Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    }
}

/// Extracts the canonical `source_ref` record key for a `sources[]` item (`url`, or `title` if no `url`).
pub fn extract_source_ref(item: &Value) -> Option<String> {
    let obj = item.as_object()?;
    obj.get("url")
        .and_then(value_as_key_str)
        .or_else(|| obj.get("title").and_then(value_as_key_str))
}

/// Extracts the canonical `item_id` record key (`id`) for `claims[]` or any non-source list item.
pub fn extract_item_id(item: &Value) -> Option<String> {
    item.as_object()?.get("id").and_then(value_as_key_str)
}

/// Extracts the canonical list-item key for `field`:
/// - For `sources`: prefers explicit `id:` when present (enabling duplicate-URL disambiguation),
///   otherwise falls back to `source_ref` (`url`, or `title` when no `url`).
/// - For `claims` and other lists: explicit `id:`.
pub fn extract_list_item_key(field: &str, item: &Value) -> Option<String> {
    if field.eq_ignore_ascii_case("sources") {
        extract_item_id(item).or_else(|| extract_source_ref(item))
    } else {
        extract_item_id(item)
    }
}

/// Returns `true` for internal/snapshot meta records that must never be rebuilt into user fields.
pub fn is_internal_meta_record(rec: &MetaRecord) -> bool {
    if is_delete_boundary_record(rec) {
        return true;
    }
    rec.data
        .get("source_key")
        .and_then(Value::as_str)
        .is_some_and(|k| k == "v1_snapshot" || k.starts_with('_'))
}

/// Rebuilds all declared `meta_fields` from `frontmatter` and `records` per ADR-0055:
/// - Stops at latest `work_log` record with `verdict: "deleted"`.
/// - Ignores internal snapshot records (`source_key: "v1_snapshot"` or `_`-prefixed).
/// - Rebuilds whole fields (list ordered by `pass_index`/`source_index`, mapping, string/scalar,
///   restoring lifted `verdict`).
/// - Rebuilds split list-item sub-keys (`sources[]` by `source_ref`, `claims[]`/others by
///   `data.item_id`) ONLY when RFC 8785 JCS `sha256:` `value_hash` matches current item;
///   reports stale & orphaned records; omits absent sub-keys (unknown != `false`).
/// - Rebuilds dotted object sub-keys (`provenance.agent_confidence`) with JCS `sha256:` check.
pub fn rebuild_meta_fields(
    frontmatter: &BTreeMap<String, Value>,
    records: &[MetaRecord],
    declared: &[MetaFieldDecl],
) -> RebuiltMetaFields {
    let mut out = RebuiltMetaFields::default();
    if declared.is_empty() {
        return out;
    }
    let active = active_records_after_delete(records);
    let superseded: BTreeSet<&str> = active
        .iter()
        .filter_map(|r| r.supersedes.as_deref())
        .collect();
    let live: Vec<&MetaRecord> = active
        .iter()
        .filter(|r| !is_internal_meta_record(r) && !superseded.contains(r.id.as_str()))
        .collect();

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

    for field in &whole_fields {
        rebuild_whole_field(field, frontmatter, &live, &mut out);
    }
    for (field, subkeys) in &list_splits {
        rebuild_list_split_field(field, subkeys, frontmatter, &live, &mut out);
    }
    for (field, subkey_paths) in &obj_splits {
        rebuild_object_split_field(field, subkey_paths, frontmatter, &live, &mut out);
    }
    out
}

fn record_source_key(rec: &MetaRecord) -> Option<&str> {
    if let Some(sk) = rec.data.get("source_key").and_then(Value::as_str) {
        return Some(sk);
    }
    rec.target.strip_prefix("field:")
}

fn record_list_index(rec: &MetaRecord) -> Option<u64> {
    rec.data
        .get("pass_index")
        .or_else(|| rec.data.get("source_index"))
        .and_then(Value::as_u64)
}

fn rebuild_whole_field(
    field: &str,
    frontmatter: &BTreeMap<String, Value>,
    live: &[&MetaRecord],
    out: &mut RebuiltMetaFields,
) {
    let mut matched: Vec<(usize, &MetaRecord)> = Vec::new();
    for (pos, rec) in live.iter().enumerate() {
        if record_source_key(rec) != Some(field) {
            continue;
        }
        if let Some(expected_fm_val) = frontmatter.get(field) {
            if let Some(vh) = rec.value_hash.as_deref() {
                if let Ok(cur_hash) = jcs_sha256_value_hash(expected_fm_val) {
                    if vh != cur_hash {
                        out.stale_records.push(MetaRebuildDiagnostic {
                            record_id: rec.id.clone(),
                            field: field.to_owned(),
                            item_key: None,
                            reason: format!(
                                "value_hash mismatch (recorded {vh}, current {cur_hash})"
                            ),
                        });
                        continue;
                    }
                }
            }
        }
        matched.push((pos, *rec));
    }
    if matched.is_empty() {
        return;
    }

    let is_list = matched.iter().any(|(_, r)| record_list_index(r).is_some());
    if is_list {
        matched.sort_by_key(|(pos, r)| (record_list_index(r).unwrap_or(u64::MAX), *pos));
        let mut by_idx: BTreeMap<u64, Value> = BTreeMap::new();
        let mut unindexed: Vec<Value> = Vec::new();
        for (_, rec) in matched {
            let val = reconstruct_whole_record_value(rec);
            if let Some(idx) = record_list_index(rec) {
                by_idx.insert(idx, val);
            } else {
                unindexed.push(val);
            }
        }
        let mut items: Vec<Value> = by_idx.into_values().collect();
        items.extend(unindexed);
        out.fields.insert(field.to_owned(), Value::Array(items));
    } else if let Some((_, latest)) = matched.last() {
        out.fields
            .insert(field.to_owned(), reconstruct_whole_record_value(latest));
    }
}

fn reconstruct_whole_record_value(rec: &MetaRecord) -> Value {
    const ENVELOPE_META_KEYS: &[&str] = &[
        "source_key",
        "pass_index",
        "source_index",
        "item_id",
        "v1_claim_id",
        "claim_index",
        "item_index",
    ];
    let mut payload = Map::new();
    for (k, v) in &rec.data {
        if ENVELOPE_META_KEYS.contains(&k.as_str()) {
            continue;
        }
        payload.insert(k.clone(), v.clone());
    }
    for (backup, orig) in [
        ("v1_source_key", "source_key"),
        ("v1_pass_index", "pass_index"),
        ("v1_source_index", "source_index"),
        ("v1_item_id", "item_id"),
    ] {
        if let Some(v) = payload.remove(backup) {
            payload.insert(orig.to_owned(), v);
        }
    }

    if payload.len() == 1 && rec.verdict.is_none() {
        if let Some(Value::String(s)) = payload.get("raw_text") {
            return Value::String(s.clone());
        }
        if let Some(v) = payload.get("value") {
            return v.clone();
        }
        if let Some(Value::Array(arr)) = payload.get("items") {
            return Value::Array(arr.clone());
        }
    }

    if let Some(verdict) = &rec.verdict {
        let already_represented = payload.contains_key("verdict")
            || payload.get("decision").and_then(Value::as_str) == Some(verdict.as_str())
            || payload.get("outcome").and_then(Value::as_str) == Some(verdict.as_str());
        if !already_represented {
            payload.insert("verdict".to_owned(), Value::String(verdict.clone()));
        }
    }
    Value::Object(payload)
}

fn rebuild_list_split_field(
    field: &str,
    subkeys: &BTreeSet<String>,
    frontmatter: &BTreeMap<String, Value>,
    live: &[&MetaRecord],
    out: &mut RebuiltMetaFields,
) {
    let matching_recs: Vec<&MetaRecord> = live
        .iter()
        .copied()
        .filter(|r| record_source_key(r) == Some(field))
        .collect();

    let Some(Value::Array(items)) = frontmatter.get(field) else {
        for rec in matching_recs {
            let item_key = extract_record_item_key(field, rec);
            out.orphaned_records.push(MetaRebuildDiagnostic {
                record_id: rec.id.clone(),
                field: field.to_owned(),
                item_key,
                reason: format!("parent list field '{field}' is absent from frontmatter"),
            });
        }
        return;
    };

    let mut key_positions: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut item_hashes: Vec<Option<String>> = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        if let Some(k) = extract_list_item_key(field, item) {
            key_positions.entry(k).or_default().push(idx);
        }
        item_hashes.push(compute_item_value_hash(field, item).ok());
    }

    let mut rebuilt_items = items.clone();
    for rec in matching_recs {
        let Some(item_key) = extract_record_item_key(field, rec) else {
            out.orphaned_records.push(MetaRebuildDiagnostic {
                record_id: rec.id.clone(),
                field: field.to_owned(),
                item_key: None,
                reason: format!("record for '{field}' has no item key (source_ref/item_id)"),
            });
            continue;
        };
        let Some(positions) = key_positions.get(&item_key) else {
            out.orphaned_records.push(MetaRebuildDiagnostic {
                record_id: rec.id.clone(),
                field: field.to_owned(),
                item_key: Some(item_key),
                reason: format!("item not found in current '{field}' list"),
            });
            continue;
        };
        if positions.len() > 1 {
            out.orphaned_records.push(MetaRebuildDiagnostic {
                record_id: rec.id.clone(),
                field: field.to_owned(),
                item_key: Some(item_key),
                reason: format!("ambiguous duplicate key in '{field}'; add explicit 'id:'"),
            });
            continue;
        }
        let idx = positions[0];
        let expected_hash = item_hashes[idx].as_deref();
        match (rec.value_hash.as_deref(), expected_hash) {
            (Some(recorded), Some(current)) if recorded == current => {
                if let Some(obj) = rebuilt_items[idx].as_object_mut() {
                    for subkey in subkeys {
                        if let Some(val) = rec.data.get(subkey) {
                            if !val.is_null() {
                                obj.insert(subkey.clone(), val.clone());
                            }
                        }
                    }
                }
            }
            (recorded, current) => {
                out.stale_records.push(MetaRebuildDiagnostic {
                    record_id: rec.id.clone(),
                    field: field.to_owned(),
                    item_key: Some(item_key),
                    reason: format!(
                        "value_hash mismatch (recorded {}, current {})",
                        recorded.unwrap_or("none"),
                        current.unwrap_or("unhashable")
                    ),
                });
            }
        }
    }

    out.fields
        .insert(field.to_owned(), Value::Array(rebuilt_items));
}

/// Extracts the canonical record item key for a list-item meta record:
/// - For `sources`: prefers explicit `data.item_id` (when disambiguating duplicate-URL sources),
///   otherwise falls back to `source_ref`.
/// - For `claims` and other lists: `data.item_id`.
pub fn extract_record_item_key(field: &str, rec: &MetaRecord) -> Option<String> {
    if field.eq_ignore_ascii_case("sources") {
        rec.data
            .get("item_id")
            .and_then(value_as_key_str)
            .or_else(|| {
                rec.source_ref
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            })
    } else {
        rec.data.get("item_id").and_then(value_as_key_str)
    }
}

/// Computes the canonical remaining-object hash for an object field with declared dotted sub-keys
/// stripped (so adding/editing declared sub-keys stays stable).
pub fn compute_object_split_value_hash(
    obj_val: Option<&Value>,
    subkey_paths: &[Vec<String>],
) -> Result<String, FesError> {
    let mut base = match obj_val {
        Some(Value::Object(map)) => Value::Object(map.clone()),
        _ => Value::Object(Map::new()),
    };
    for path in subkey_paths {
        remove_nested_key(&mut base, path);
    }
    jcs_sha256_value_hash(&base)
}

fn rebuild_object_split_field(
    field: &str,
    subkey_paths: &[Vec<String>],
    frontmatter: &BTreeMap<String, Value>,
    live: &[&MetaRecord],
    out: &mut RebuiltMetaFields,
) {
    let expected_hash = compute_object_split_value_hash(frontmatter.get(field), subkey_paths).ok();
    let mut rebuilt = match frontmatter.get(field) {
        Some(Value::Object(map)) => Value::Object(map.clone()),
        _ => Value::Object(Map::new()),
    };
    let mut merged_any = false;

    for path in subkey_paths {
        let joined = path.join(".");
        let full_key = format!("{field}.{joined}");
        for rec in live {
            let matches_full = record_source_key(rec) == Some(full_key.as_str());
            let matches_split = record_source_key(rec) == Some(field)
                && rec.data.get("subkey").and_then(Value::as_str) == Some(joined.as_str());
            if !matches_full && !matches_split {
                continue;
            }
            if let Some(vh) = rec.value_hash.as_deref() {
                if expected_hash.as_deref() != Some(vh) {
                    out.stale_records.push(MetaRebuildDiagnostic {
                        record_id: rec.id.clone(),
                        field: full_key.clone(),
                        item_key: None,
                        reason: format!(
                            "value_hash mismatch (recorded {vh}, current {})",
                            expected_hash.as_deref().unwrap_or("unhashable")
                        ),
                    });
                    continue;
                }
            }
            let leaf = path.last().map(String::as_str).unwrap_or("");
            if let Some(val) = rec.data.get("value").or_else(|| rec.data.get(leaf)) {
                if !val.is_null() {
                    insert_nested_key(&mut rebuilt, path, val.clone());
                    merged_any = true;
                }
            }
        }
    }

    if merged_any || frontmatter.contains_key(field) {
        out.fields.insert(field.to_owned(), rebuilt);
    }
}

/// Inserts `val` into nested JSON objects along `path`, creating intermediate objects as needed.
pub fn insert_nested_key(root: &mut Value, path: &[String], val: Value) {
    let Some((first, rest)) = path.split_first() else {
        return;
    };
    if !root.is_object() {
        *root = Value::Object(Map::new());
    }
    let Some(map) = root.as_object_mut() else {
        return;
    };
    if rest.is_empty() {
        map.insert(first.clone(), val);
    } else {
        let child = map
            .entry(first.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        insert_nested_key(child, rest, val);
    }
}

/// Removes a nested key along `path` from a JSON object, returning the removed value if present.
pub fn remove_nested_key(root: &mut Value, path: &[String]) -> Option<Value> {
    let (first, rest) = path.split_first()?;
    let map = root.as_object_mut()?;
    if rest.is_empty() {
        return map.remove(first);
    }
    let removed = remove_nested_key(map.get_mut(first)?, rest);
    if map
        .get(first)
        .and_then(Value::as_object)
        .is_some_and(Map::is_empty)
    {
        map.remove(first);
    }
    removed
}

/// Reads a nested key along `path` from a JSON object.
pub fn get_nested_key<'a>(root: &'a Value, path: &[String]) -> Option<&'a Value> {
    let mut cur = root;
    for seg in path {
        cur = cur.as_object()?.get(seg)?;
    }
    Some(cur)
}

/// Filters `items` for `PatchOp::Remove`: matches exact value equality first, then falls back to
/// item-level key matching (`id` / `item_id`, or `source_ref` on `sources`) when `value` is a
/// non-empty string targeting an array of objects. Returns `Some(filtered)` if at least one item
/// was removed, or `None` if nothing matched.
pub fn filter_list_items_for_remove(
    field: &str,
    items: &[Value],
    value: &Value,
) -> Option<Vec<Value>> {
    if items.contains(value) {
        return Some(items.iter().filter(|&v| v != value).cloned().collect());
    }
    let key = value.as_str().map(str::trim).filter(|s| !s.is_empty())?;
    if !items.iter().any(Value::is_object) {
        return None;
    }
    let any_explicit_id = items
        .iter()
        .any(|item| extract_item_id(item).as_deref() == Some(key));
    let filtered: Vec<Value> = items
        .iter()
        .filter(|item| {
            if any_explicit_id {
                extract_item_id(item).as_deref() != Some(key)
            } else {
                extract_list_item_key(field, item).as_deref() != Some(key)
            }
        })
        .cloned()
        .collect();
    (filtered.len() < items.len()).then_some(filtered)
}
