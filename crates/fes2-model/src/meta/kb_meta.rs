//! Builds `kb_meta`, the view of what an entry's `.kb/meta/` ledger says about its declared
//! `meta_fields`: the values rebuilt from records, and the ids of the records that are current,
//! history, stale, orphaned or duplicates.
//!
//! The output matches `conformance/ADAPTER.md` (`meta` / `meta_deleted`) and the shared
//! `conformance/meta/rebuild/*.json` vectors byte for byte:
//! - `fields` contains only values rebuilt from `.kb/meta/`, never file values.
//! - A key present in the file wins over ledger records, even when its value is an explicit
//!   `null`; the field is then reported in `both`.
//! - Whole-field records with `data.shape == "value"` replace earlier values; item records without
//!   `shape` append in line order (or read as `history` without replacing a non-list value).
//! - Unattached, stale, orphaned, duplicate, current, history, and unknown states are classified
//!   explicitly without fabricating defaults.
//!
//! See ADR-0055 §3.2 and §3a.4.

use crate::jcs::{
    compute_entry_content_hash, compute_entry_content_hash_from_parts, compute_field_value_hash,
    compute_item_value_hash,
};
use crate::meta::decl::MetaFieldDecl;
use crate::meta::ledger::active_records_after_delete;
use crate::meta::mapping::MappingRecord;
use crate::meta::rebuild::{
    extract_item_id, extract_source_ref, get_nested_key, insert_nested_key,
    is_internal_meta_record, value_as_key_str,
};
use crate::meta::{MetaKind, MetaRecord};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// An entry's meta fields as rebuilt from its frontmatter and its `.kb/meta/` records (`kb_meta`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct KbMetaView {
    pub fields: BTreeMap<String, Value>,
    pub unknown: Vec<String>,
    pub current: Vec<String>,
    pub history: Vec<String>,
    pub stale: Vec<String>,
    pub orphaned: Vec<String>,
    pub duplicates: Vec<String>,
    pub both: Vec<String>,
}

struct PartitionedSpecs {
    whole: BTreeSet<String>,
    list_subkeys: BTreeMap<String, Vec<String>>,
    map_subkeys: BTreeMap<String, Vec<Vec<String>>>,
}

/// An entry's file, for the values parsed frontmatter does not keep. A plain timestamp is hashed
/// in UTC and a quoted one as written, and once parsed both are the same string.
#[derive(Clone, Copy)]
pub struct EntryText<'a> {
    pub raw: &'a str,
    /// Gives the value of a field, or of a dotted path, as `fes meta verify` hashes it.
    pub hashed_value: &'a dyn Fn(&str) -> Option<Value>,
}

/// A list item's primary key, its explicit id, and the hashes a record of it may hold.
type ItemKeyHashes = (Option<String>, Option<String>, Vec<String>);

struct RebuildAcc<'a> {
    frontmatter: &'a BTreeMap<String, Value>,
    body: &'a str,
    text: Option<EntryText<'a>>,
    spec: PartitionedSpecs,
    item_index: BTreeMap<String, Vec<ItemKeyHashes>>,
    rebuilt_items: BTreeMap<String, Vec<Map<String, Value>>>,
    rebuilt_maps: BTreeMap<String, Value>,
    whole_rebuilt: BTreeMap<String, Value>,
    content_hash: Option<Option<String>>,
    out: KbMetaView,
}

/// Returns `true` when `rec` is an `inlined` marker (`kind == "work_log"` and `verdict == "inlined"`).
pub fn is_inlined_marker(rec: &MetaRecord) -> bool {
    rec.kind == MetaKind::WorkLog && rec.verdict.as_deref() == Some("inlined")
}

/// Returns the index in `active` of each record that a later `inlined` marker names in
/// `data.inlined`, with that marker's id. Such a record is history and never stale. Entries of
/// `data.inlined` that are not strings are ignored. See ADR-0055 §3.2.
pub fn records_retired_by_inline(active: &[MetaRecord]) -> BTreeMap<usize, &str> {
    let mut retired = BTreeMap::new();
    for (marker_idx, rec) in active.iter().enumerate() {
        if !is_inlined_marker(rec) {
            continue;
        }
        let Some(Value::Array(ids)) = rec.data.get("inlined") else {
            continue;
        };
        let plain_ids: BTreeSet<&str> = ids.iter().filter_map(Value::as_str).collect();
        if plain_ids.is_empty() {
            continue;
        }
        for (prev_idx, prev) in active[..marker_idx].iter().enumerate() {
            if plain_ids.contains(prev.id.as_str()) {
                retired.entry(prev_idx).or_insert(rec.id.as_str());
            }
        }
    }
    retired
}

/// Returns the records still in force, in line order: those after the latest delete boundary that
/// are not internal, not `inlined` markers, and not retired by a marker or by `supersedes`.
/// See ADR-0055 §3.2.
pub fn live_meta_records(records: &[MetaRecord]) -> Vec<&MetaRecord> {
    let active = active_records_after_delete(records);
    let superseded: BTreeSet<&str> = active
        .iter()
        .filter_map(|r| r.supersedes.as_deref())
        .collect();
    let inlined = records_retired_by_inline(active);
    active
        .iter()
        .enumerate()
        .filter(|(idx, r)| {
            !is_internal_meta_record(r)
                && !is_inlined_marker(r)
                && !inlined.contains_key(idx)
                && !superseded.contains(r.id.as_str())
        })
        .map(|(_, r)| r)
        .collect()
}

fn partition_specs(declared: &[MetaFieldDecl]) -> PartitionedSpecs {
    let mut whole = BTreeSet::new();
    let mut list_subkeys: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut map_subkeys: BTreeMap<String, Vec<Vec<String>>> = BTreeMap::new();
    for decl in declared {
        match decl {
            MetaFieldDecl::Whole(f) => {
                whole.insert(f.clone());
            }
            MetaFieldDecl::ListItemSubKey { field, subkey } => {
                let entry = list_subkeys.entry(field.clone()).or_default();
                if !entry.contains(subkey) {
                    entry.push(subkey.clone());
                }
            }
            MetaFieldDecl::SubKey { field, subkeys } => {
                let entry = map_subkeys.entry(field.clone()).or_default();
                if !entry.contains(subkeys) {
                    entry.push(subkeys.clone());
                }
            }
        }
    }
    PartitionedSpecs {
        whole,
        list_subkeys,
        map_subkeys,
    }
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if !list.contains(&value) {
        list.push(value);
    }
}

fn adr0055_record_item_key(field: &str, rec: &MetaRecord) -> Option<(String, bool)> {
    if field.eq_ignore_ascii_case("sources") {
        if let Some(id_key) = rec.data.get("item_id").and_then(value_as_key_str) {
            return Some((id_key, true));
        }
        return rec
            .source_ref
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| (s.to_owned(), false));
    }
    rec.data
        .get("item_id")
        .and_then(value_as_key_str)
        .map(|k| (k, true))
}

fn index_file_list_items(
    field: &str,
    items: &[Value],
    text: Option<EntryText<'_>>,
) -> (Vec<ItemKeyHashes>, Vec<Map<String, Value>>) {
    let from_text = text.and_then(|t| (t.hashed_value)(field));
    let from_text = from_text.as_ref().and_then(Value::as_array);
    let indexed = items
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let explicit_id = extract_item_id(item);
            let primary_key = if field.eq_ignore_ascii_case("sources") {
                extract_source_ref(item)
            } else {
                explicit_id.clone()
            };
            let hashes = [Some(item), from_text.and_then(|arr| arr.get(idx))]
                .into_iter()
                .flatten()
                .filter_map(|v| compute_item_value_hash(field, v).ok())
                .collect();
            (primary_key, explicit_id, hashes)
        })
        .collect();
    let slots = vec![Map::new(); items.len()];
    (indexed, slots)
}

/// Rebuilds the `KbMetaView` from file frontmatter, body, ledger records,
/// and the type's declared `meta_fields`. See ADR-0055.
///
/// Without the file's text, a record over a timestamp with an offset reads as stale. Use
/// [`rebuild_kb_meta_with_text`] when the text is at hand.
pub fn rebuild_kb_meta(
    frontmatter: &BTreeMap<String, Value>,
    body: &str,
    records: &[MetaRecord],
    declared: &[MetaFieldDecl],
) -> KbMetaView {
    rebuild_kb_meta_with_text(frontmatter, body, records, declared, None)
}

/// [`rebuild_kb_meta`], with hashes taken over the file's `text` as `fes meta verify` takes them.
pub fn rebuild_kb_meta_with_text(
    frontmatter: &BTreeMap<String, Value>,
    body: &str,
    records: &[MetaRecord],
    declared: &[MetaFieldDecl],
    text: Option<EntryText<'_>>,
) -> KbMetaView {
    let spec = partition_specs(declared);
    let mut item_index = BTreeMap::new();
    let mut rebuilt_items = BTreeMap::new();
    for field in spec.list_subkeys.keys() {
        if let Some(Value::Array(items)) = frontmatter.get(field) {
            let (idx, slots) = index_file_list_items(field, items, text);
            item_index.insert(field.clone(), idx);
            rebuilt_items.insert(field.clone(), slots);
        }
    }

    let mut acc = RebuildAcc {
        frontmatter,
        body,
        text,
        spec,
        item_index,
        rebuilt_items,
        rebuilt_maps: BTreeMap::new(),
        whole_rebuilt: BTreeMap::new(),
        content_hash: None,
        out: KbMetaView::default(),
    };

    let active = active_records_after_delete(records);
    // A superseded or inlined record is always history, never stale, current, orphaned,
    // duplicate, or attached to rebuilt fields. See ADR-0055 §3.2.
    let superseded: BTreeSet<&str> = active
        .iter()
        .filter_map(|r| r.supersedes.as_deref())
        .collect();
    let inlined = records_retired_by_inline(active);

    for (idx, rec) in active.iter().enumerate() {
        if is_internal_meta_record(rec) {
            continue;
        }
        if is_inlined_marker(rec)
            || inlined.contains_key(&idx)
            || superseded.contains(rec.id.as_str())
        {
            push_unique(&mut acc.out.history, rec.id.clone());
            continue;
        }
        process_single_record(&mut acc, rec);
    }

    finalize_kb_meta(acc)
}

fn process_single_record(acc: &mut RebuildAcc<'_>, rec: &MetaRecord) {
    let source_key = rec.data.get("source_key").and_then(Value::as_str);
    let has_hash = rec.value_hash.is_some();

    if let Some(sk) = source_key {
        if acc.spec.whole.contains(sk) && !has_hash {
            process_whole_record(acc, sk, rec);
            return;
        }
        if acc.spec.list_subkeys.contains_key(sk) {
            process_list_split_record(acc, sk, rec);
            return;
        }
        if let Some(record) = MappingRecord::parse(rec) {
            if let Some(paths) = acc.spec.map_subkeys.get(record.field).cloned() {
                process_map_split_record(acc, record, &paths, rec);
                return;
            }
        }
        acc.out.history.push(rec.id.clone());
        return;
    }

    process_entry_or_field_record(acc, rec);
}

fn process_whole_record(acc: &mut RebuildAcc<'_>, sk: &str, rec: &MetaRecord) {
    if acc.frontmatter.contains_key(sk) {
        push_unique(&mut acc.out.both, sk.to_owned());
        push_unique(&mut acc.out.history, rec.id.clone());
    } else if let Some(val) = rec.data.get("value") {
        // Optional `data.shape == "value"` replaces any earlier value for the field;
        // list item records omit `shape` and append to a list (or read as `history` without
        // replacing a non-list whole value). See ADR-0055 §3.2.
        if rec.data.get("shape").and_then(Value::as_str) == Some("value") {
            acc.whole_rebuilt.insert(sk.to_owned(), val.clone());
        } else {
            match acc.whole_rebuilt.get_mut(sk) {
                None => {
                    acc.whole_rebuilt
                        .insert(sk.to_owned(), Value::Array(vec![val.clone()]));
                }
                Some(Value::Array(items)) => items.push(val.clone()),
                Some(_) => push_unique(&mut acc.out.history, rec.id.clone()),
            }
        }
    } else {
        push_unique(&mut acc.out.history, rec.id.clone());
    }
}

fn process_list_split_record(acc: &mut RebuildAcc<'_>, sk: &str, rec: &MetaRecord) {
    let Some(recorded_hash) = rec.value_hash.as_deref() else {
        acc.out.history.push(rec.id.clone());
        return;
    };
    let Some((key, is_explicit_id)) = adr0055_record_item_key(sk, rec) else {
        return;
    };
    let Some(items) = acc.item_index.get(sk) else {
        acc.out.orphaned.push(rec.id.clone());
        return;
    };
    let with_key: Vec<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(i, (primary, explicit_id, _))| {
            let matched = if is_explicit_id {
                explicit_id.as_deref() == Some(key.as_str())
            } else {
                primary.as_deref() == Some(key.as_str())
            };
            matched.then_some(i)
        })
        .collect();
    if with_key.is_empty() {
        acc.out.orphaned.push(rec.id.clone());
        return;
    }
    let hits: Vec<usize> = with_key
        .into_iter()
        .filter(|&i| items[i].2.iter().any(|h| h == recorded_hash))
        .collect();
    if hits.is_empty() {
        acc.out.stale.push(rec.id.clone());
        return;
    }
    if hits.len() > 1 {
        acc.out.duplicates.push(rec.id.clone());
        return;
    }

    let idx = hits[0];
    let file_item_obj = acc
        .frontmatter
        .get(sk)
        .and_then(Value::as_array)
        .and_then(|arr| arr.get(idx))
        .and_then(Value::as_object);
    let Some(declared_subs) = acc.spec.list_subkeys.get(sk) else {
        return;
    };
    let Some(slot_list) = acc.rebuilt_items.get_mut(sk) else {
        return;
    };
    let mut overridden = false;
    for sub in declared_subs {
        let Some(val) = rec.data.get(sub) else {
            continue;
        };
        if file_item_obj.is_some_and(|fo| fo.contains_key(sub)) {
            push_unique(&mut acc.out.both, format!("{sk}[{idx}].{sub}"));
            overridden = true;
            continue;
        }
        slot_list[idx].insert(sub.clone(), val.clone());
    }
    if overridden {
        push_unique(&mut acc.out.history, rec.id.clone());
    }
}

fn process_map_split_record(
    acc: &mut RebuildAcc<'_>,
    record: MappingRecord<'_>,
    paths: &[Vec<String>],
    rec: &MetaRecord,
) {
    let sk = record.field;
    // A dotted `source_key` names one sub-key. When that one is not declared, nothing reads it.
    if record.dotted_subkey.is_some() && !paths.iter().any(|p| record.value(p).is_some()) {
        acc.out.history.push(rec.id.clone());
        return;
    }
    let Some(file_val @ Value::Object(_)) = acc.frontmatter.get(sk) else {
        acc.out.stale.push(rec.id.clone());
        return;
    };
    // Pyrite and `fes migrate` hash a plain timestamp in UTC. A record may instead hold the hash of
    // the time as written, which `rebuild_meta_fields` accepts. Each is a hash of what the file
    // says now, so either one lets the values attach.
    let from_text = acc.text.and_then(|t| (t.hashed_value)(sk));
    let fresh = [Some(file_val), from_text.as_ref()]
        .into_iter()
        .flatten()
        .any(|v| compute_field_value_hash(sk, v).ok() == rec.value_hash);
    if !fresh {
        acc.out.stale.push(rec.id.clone());
        return;
    }
    let mut overridden = false;
    for path in paths {
        let Some(val) = record.value(path) else {
            continue;
        };
        if get_nested_key(file_val, path).is_some() {
            push_unique(&mut acc.out.both, format!("{sk}.{}", path.join(".")));
            overridden = true;
            continue;
        }
        let target_map = acc
            .rebuilt_maps
            .entry(sk.to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        insert_nested_key(target_map, path, val.clone());
    }
    if overridden {
        push_unique(&mut acc.out.history, rec.id.clone());
    }
}

/// The value of the field called `name`, or else the one at the dotted path `name`.
fn field_or_dotted_value<'a>(
    frontmatter: &'a BTreeMap<String, Value>,
    name: &str,
) -> Option<&'a Value> {
    if let Some(value) = frontmatter.get(name) {
        return Some(value);
    }
    let (root, rest) = name.split_once('.')?;
    let path: Vec<String> = rest.split('.').map(str::to_owned).collect();
    get_nested_key(frontmatter.get(root)?, &path)
}

fn process_entry_or_field_record(acc: &mut RebuildAcc<'_>, rec: &MetaRecord) {
    let judges = rec.target.starts_with("field:")
        || (rec.target == "entry"
            && matches!(
                rec.kind,
                MetaKind::Review | MetaKind::Verification | MetaKind::Challenge
            ));
    let Some(recorded_hash) = rec.value_hash.as_deref() else {
        acc.out.history.push(rec.id.clone());
        return;
    };
    if !judges {
        acc.out.history.push(rec.id.clone());
        return;
    }
    let current_hash = if let Some(fname) = rec.target.strip_prefix("field:") {
        let value = match acc.text {
            Some(text) => (text.hashed_value)(fname),
            None => field_or_dotted_value(acc.frontmatter, fname).cloned(),
        };
        value.and_then(|v| compute_field_value_hash(fname, &v).ok())
    } else {
        if acc.content_hash.is_none() {
            let hash = match acc.text {
                Some(text) => compute_entry_content_hash(text.raw),
                None => compute_entry_content_hash_from_parts(acc.frontmatter, acc.body),
            };
            acc.content_hash = Some(hash.ok());
        }
        acc.content_hash.as_ref().and_then(Clone::clone)
    };
    if current_hash.as_deref() == Some(recorded_hash) {
        acc.out.current.push(rec.id.clone());
    } else {
        acc.out.stale.push(rec.id.clone());
    }
}

fn finalize_kb_meta(mut acc: RebuildAcc<'_>) -> KbMetaView {
    for (name, val) in acc.whole_rebuilt {
        acc.out.fields.insert(name, val);
    }
    for (name, slots) in acc.rebuilt_items {
        if slots.iter().any(|m| !m.is_empty()) {
            let arr = slots.into_iter().map(Value::Object).collect();
            acc.out.fields.insert(name, Value::Array(arr));
        }
    }
    for (name, map_val) in acc.rebuilt_maps {
        acc.out.fields.insert(name, map_val);
    }

    for (field, subs) in &acc.spec.list_subkeys {
        let Some(Value::Array(items)) = acc.frontmatter.get(field) else {
            continue;
        };
        let rebuilt_arr = acc.out.fields.get(field).and_then(Value::as_array);
        for (idx, item) in items.iter().enumerate() {
            let Some(file_obj) = item.as_object() else {
                continue;
            };
            let rebuilt_obj = rebuilt_arr
                .and_then(|a| a.get(idx))
                .and_then(Value::as_object);
            for sub in subs {
                let in_file = file_obj.contains_key(sub);
                let in_ledger = rebuilt_obj.is_some_and(|ro| ro.contains_key(sub));
                if !in_file && !in_ledger {
                    acc.out.unknown.push(format!("{field}[{idx}].{sub}"));
                }
            }
        }
    }
    for (field, paths) in &acc.spec.map_subkeys {
        let Some(file_val @ Value::Object(_)) = acc.frontmatter.get(field) else {
            continue;
        };
        let rebuilt_val = acc.out.fields.get(field);
        for path in paths {
            let in_file = get_nested_key(file_val, path).is_some();
            let in_ledger = rebuilt_val.is_some_and(|rv| get_nested_key(rv, path).is_some());
            if !in_file && !in_ledger {
                acc.out.unknown.push(format!("{field}.{}", path.join(".")));
            }
        }
    }

    acc.out
}
