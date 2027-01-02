//! Rebuilds the values of an entry's declared `meta_fields` from its `.kb/meta/` records, and
//! reports records whose hash no longer matches the file (stale) or whose target is gone
//! (orphaned). See ADR-0055.

use crate::meta::decl::MetaFieldDecl;
use crate::meta::hashed::{field_value_hashes, item_value_hashes, HashedValue};
use crate::meta::kb_meta::live_meta_records;
pub use crate::meta::ledger::{
    active_records_after_delete, is_delete_boundary_record, parse_meta_jsonl_bytes_tolerant,
    parse_meta_jsonl_tolerant, ParsedMetaLedger, SkippedMetaLine,
};
use crate::meta::mapping::MappingRecord;
use crate::meta::MetaRecord;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Diagnostic entry for a stale or orphaned meta record encountered during rebuild.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MetaRebuildDiagnostic {
    pub record_id: String,
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_key: Option<String>,
    pub reason: String,
}

/// One declared value that a record in force gives, whether or not a later record replaces it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaAttachment {
    pub record_id: String,
    pub field: String,
    /// The item's position, for a value that belongs to a list item.
    pub item_index: Option<usize>,
    /// The path of the sub-key, empty for a whole field.
    pub subkey: Vec<String>,
}

/// Result of canonical `rebuild_meta_fields` over frontmatter + `.kb/meta/` records.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RebuiltMetaFields {
    pub fields: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_records: Vec<MetaRebuildDiagnostic>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orphaned_records: Vec<MetaRebuildDiagnostic>,
    /// Which records gave the rebuilt values. Internal: never serialized.
    #[serde(skip)]
    #[schemars(skip)]
    pub attachments: Vec<MetaAttachment>,
}

impl RebuiltMetaFields {
    fn attach(&mut self, rec: &MetaRecord, field: &str, item: Option<usize>, subkey: &[String]) {
        self.attachments.push(MetaAttachment {
            record_id: rec.id.clone(),
            field: field.to_owned(),
            item_index: item,
            subkey: subkey.to_vec(),
        });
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

/// Rebuilds all declared `meta_fields` from `frontmatter` and `records` (see ADR-0055):
/// - Stops at latest `work_log` record with `verdict: "deleted"`.
/// - Ignores internal snapshot records (`source_key: "v1_snapshot"` or `_`-prefixed).
/// - Rebuilds whole fields (list ordered by `pass_index`/`source_index`, mapping, string/scalar,
///   restoring lifted `verdict`).
/// - Rebuilds split list-item sub-keys (`sources[]` by `source_ref`, `claims[]`/others by
///   `data.item_id`) ONLY when RFC 8785 JCS `sha256:` `value_hash` matches current item;
///   reports stale & orphaned records; omits absent sub-keys (unknown != `false`).
/// - Rebuilds dotted object sub-keys (`provenance.agent_confidence`) with JCS `sha256:` check.
///
/// Without the file's text, a record over a timestamp with an offset reads as stale. Use
/// [`rebuild_meta_fields_with_text`] when the text is at hand.
pub fn rebuild_meta_fields(
    frontmatter: &BTreeMap<String, Value>,
    records: &[MetaRecord],
    declared: &[MetaFieldDecl],
) -> RebuiltMetaFields {
    rebuild_meta_fields_with_text(frontmatter, records, declared, None)
}

/// [`rebuild_meta_fields`], accepting also the hash of a value as the file's text gives it.
pub fn rebuild_meta_fields_with_text(
    frontmatter: &BTreeMap<String, Value>,
    records: &[MetaRecord],
    declared: &[MetaFieldDecl],
    hashed_value: Option<HashedValue<'_>>,
) -> RebuiltMetaFields {
    let mut out = RebuiltMetaFields::default();
    if declared.is_empty() {
        return out;
    }
    let live = live_meta_records(records);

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
        let file = (frontmatter.get(field), hashed_value.and_then(|f| f(field)));
        rebuild_list_split_field(field, subkeys, file, &live, &mut out);
    }
    for (field, subkey_paths) in &obj_splits {
        let file = (frontmatter.get(field), hashed_value.and_then(|f| f(field)));
        rebuild_object_split_field(field, subkey_paths, file, &live, &mut out);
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
    if frontmatter.contains_key(field) {
        return;
    }
    let mut matched: Vec<(usize, &MetaRecord)> = Vec::new();
    for (pos, rec) in live.iter().enumerate() {
        if record_source_key(rec) != Some(field) {
            continue;
        }
        if rec.value_hash.is_some() {
            continue;
        }
        matched.push((pos, *rec));
    }
    if matched.is_empty() {
        return;
    }
    for (_, rec) in &matched {
        out.attach(rec, field, None, &[]);
    }

    let has_explicit_indices = matched.iter().any(|(_, r)| record_list_index(r).is_some());
    let all_value_history =
        !has_explicit_indices && matched.iter().all(|(_, r)| r.data.contains_key("value"));
    if all_value_history {
        // Whole-field history (see ADR-0055): `shape: "value"` replaces earlier values;
        // item records without `shape` append to a list and do not overwrite a non-list value.
        let mut rebuilt: Option<Value> = None;
        for (_, r) in &matched {
            let Some(val) = r.data.get("value") else {
                continue;
            };
            if r.data.get("shape").and_then(Value::as_str) == Some("value") {
                rebuilt = Some(val.clone());
            } else {
                match rebuilt.as_mut() {
                    None => rebuilt = Some(Value::Array(vec![val.clone()])),
                    Some(Value::Array(items)) => items.push(val.clone()),
                    Some(_) => {}
                }
            }
        }
        if let Some(val) = rebuilt {
            out.fields.insert(field.to_owned(), val);
        }
    } else if has_explicit_indices {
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
    (file_val, from_text): (Option<&Value>, Option<Value>),
    live: &[&MetaRecord],
    out: &mut RebuiltMetaFields,
) {
    // Only split-item records carrying explicit `data.source_key == field` belong to this split
    // list; whole-field judging records (`target: "field:sources"` with no `data.source_key`) are
    // evaluated as entry/field records rather than orphaned item records (ADR-0055 §3a.4).
    let matching_recs: Vec<&MetaRecord> = live
        .iter()
        .copied()
        .filter(|r| r.data.get("source_key").and_then(Value::as_str) == Some(field))
        .collect();

    let Some(Value::Array(items)) = file_val else {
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
    let item_hashes = item_value_hashes(field, items, from_text.as_ref());
    for (idx, item) in items.iter().enumerate() {
        if let Some(k) = extract_list_item_key(field, item) {
            key_positions.entry(k).or_default().push(idx);
        }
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
        let current_hashes = &item_hashes[idx];
        match rec.value_hash.as_ref() {
            Some(recorded) if current_hashes.contains(recorded) => {
                let file_obj = items[idx].as_object();
                if let Some(obj) = rebuilt_items[idx].as_object_mut() {
                    for subkey in subkeys {
                        // The file wins whenever the key is present in the file item,
                        // including an explicit `null` (`verified: ~`). See ADR-0055.
                        if file_obj.is_some_and(|fo| fo.contains_key(subkey)) {
                            continue;
                        }
                        if let Some(val) = rec.data.get(subkey) {
                            if !val.is_null() {
                                out.attach(rec, field, Some(idx), std::slice::from_ref(subkey));
                                obj.insert(subkey.clone(), val.clone());
                            }
                        }
                    }
                }
            }
            recorded => {
                out.stale_records.push(MetaRebuildDiagnostic {
                    record_id: rec.id.clone(),
                    field: field.to_owned(),
                    item_key: Some(item_key),
                    reason: format!(
                        "value_hash mismatch (recorded {}, current {})",
                        recorded.map_or("none", String::as_str),
                        current_hashes.first().map_or("unhashable", String::as_str)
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

fn rebuild_object_split_field(
    field: &str,
    subkey_paths: &[Vec<String>],
    (file_val, from_text): (Option<&Value>, Option<Value>),
    live: &[&MetaRecord],
    out: &mut RebuiltMetaFields,
) {
    // A mapping has no closed split list, so its hash covers every key in the file (ADR-0055 §3.2).
    let current_hashes = file_val
        .filter(|v| v.is_object())
        .map(|v| field_value_hashes(field, v, from_text.as_ref()))
        .unwrap_or_default();
    let mut rebuilt = match file_val {
        Some(Value::Object(map)) => Value::Object(map.clone()),
        _ => Value::Object(Map::new()),
    };
    let mut merged_any = false;

    for path in subkey_paths {
        // The file wins on presence, including an explicit `null`. See ADR-0055.
        let in_file = file_val.and_then(|v| get_nested_key(v, path)).is_some();
        let full_key = format!("{field}.{}", path.join("."));
        for rec in live {
            let Some(val) = MappingRecord::parse(rec)
                .filter(|m| m.field == field)
                .and_then(|m| m.value(path))
            else {
                continue;
            };
            let recorded = rec.value_hash.as_ref();
            if !recorded.is_some_and(|h| current_hashes.contains(h)) {
                out.stale_records.push(MetaRebuildDiagnostic {
                    record_id: rec.id.clone(),
                    field: full_key.clone(),
                    item_key: None,
                    reason: format!(
                        "value_hash mismatch (recorded {}, current {})",
                        recorded.map_or("none", String::as_str),
                        current_hashes
                            .first()
                            .map_or("absent or unhashable", String::as_str)
                    ),
                });
                continue;
            }
            if !in_file && !val.is_null() {
                out.attach(rec, field, None, path);
                insert_nested_key(&mut rebuilt, path, val.clone());
                merged_any = true;
            }
        }
    }

    // Never return a mapping in place of a file value that is not one: inline would overwrite it.
    if file_val.is_none_or(Value::is_object) && (merged_any || file_val.is_some()) {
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
