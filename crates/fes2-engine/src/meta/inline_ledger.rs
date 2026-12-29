//! The records `fes meta inline` appends to a ledger once values are back in the entry file.
//!
//! An `inlined` marker names each record that gave a value now in the file. A value such a record
//! still gives, or one whose mapping changed its hash, is restated in a new record whose
//! `supersedes` names the old one. See ADR-0055 3.2, rules 2 and 4.

use crate::meta::next_meta_record_id;
use fes2_model::{
    closed_split_keys_for_field, compute_field_value_hash, extract_record_item_key, get_nested_key,
    live_meta_records, rebuild_meta_fields, remove_nested_key, FesError, MetaAttachment,
    MetaFieldDecl, MetaKind, MetaRecord,
};
use fes2_patch::encode_meta_jsonl_line;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

type Fields = BTreeMap<String, Value>;

const RESTATED_ID_PREFIX: &str = "m-rst-";

/// `data` keys that describe a record rather than hold a sub-key's value.
const DESCRIBING_KEYS: &[&str] = &[
    "source_key",
    "source_index",
    "claim_index",
    "item_index",
    "pass_index",
    "item_id",
    "restore",
];

/// Which side of a change the entry file is on when the records are planned.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    /// The caller is about to write it, so readers see the state before it.
    Ahead,
    /// An earlier run wrote it, so readers see the state after it.
    Done,
}

/// Returns the records to append when `after` holds values that `base` lacks and `records` give.
/// Empty when no record gave any of them.
pub(crate) fn settle_values_back(
    base: &Fields,
    after: &Fields,
    change: Change,
    records: &[MetaRecord],
    declared: &[MetaFieldDecl],
) -> Vec<MetaRecord> {
    let attachments = rebuild_meta_fields(base, records, declared).attachments;
    let back: BTreeMap<&str, &MetaAttachment> = attachments
        .iter()
        .filter(|a| value_at(after, a).is_some())
        .map(|a| (a.record_id.as_str(), a))
        .collect();
    let live = live_meta_records(records);
    let retired: Vec<&str> = live
        .iter()
        .map(|r| r.id.as_str())
        .filter(|id| back.contains_key(id))
        .collect();
    if retired.is_empty() {
        return Vec::new();
    }
    let mut out = vec![inlined_marker(&retired)];
    for (pos, rec) in live.iter().enumerate() {
        if let Some(at) = back.get(rec.id.as_str()) {
            out.extend(restate_item_rest(rec, at, after, &live[pos + 1..]));
        }
    }
    let mappings: BTreeSet<&str> = back
        .values()
        .filter(|a| a.item_index.is_none() && !a.subkey.is_empty())
        .map(|a| a.field.as_str())
        .collect();
    out.extend(
        restate_changed_mappings(base, after, change, &live)
            .into_iter()
            .filter(|r| source_key(r).is_some_and(|k| mappings.contains(root(k)))),
    );
    out
}

/// Returns the records to append for values the file already holds just as the ledger gives them.
/// An earlier release wrote no marker for them, or a run stopped before it wrote one.
pub(crate) fn settle_values_already_back(
    file: &Fields,
    records: &[MetaRecord],
    declared: &[MetaFieldDecl],
) -> Vec<MetaRecord> {
    let mut all = records.to_vec();
    // Each pass retires a record, so there are never more passes than records.
    for _ in 0..records.len() {
        let base = without_values_already_back(file, &all, declared);
        let new = settle_values_back(&base, file, Change::Done, &all, declared);
        if new.is_empty() {
            break;
        }
        all.extend(new);
    }
    all.split_off(records.len())
}

/// Restates each record that gives a sub-key of a mapping under the mapping's new hash. The caller
/// changes the mapping from `before` to `after`; without this those records would go stale.
///
/// A restatement goes to the end of the ledger and outranks every record before it. When the change
/// is already done, a record under the new hash gives the value readers see, so that one stands.
pub(crate) fn restate_changed_mappings(
    before: &Fields,
    after: &Fields,
    change: Change,
    live: &[&MetaRecord],
) -> Vec<MetaRecord> {
    let mut out = Vec::new();
    for rec in live {
        let Some(key) = source_key(rec) else { continue };
        let field = root(key);
        let (Some(old @ Value::Object(_)), Some(new @ Value::Object(_))) =
            (before.get(field), after.get(field))
        else {
            continue;
        };
        let (Ok(old_hash), Ok(new_hash)) = (
            compute_field_value_hash(field, old),
            compute_field_value_hash(field, new),
        ) else {
            continue;
        };
        if old_hash == new_hash || rec.value_hash.as_deref() != Some(old_hash.as_str()) {
            continue;
        }
        // An explicit null is not the value, so what it hides is kept.
        let in_file =
            |sub: &str| get_nested_key(new, &split_path(sub)).is_some_and(|v| !v.is_null());
        let stands = |sub: &str| {
            change == Change::Done
                && live.iter().any(|r| {
                    r.value_hash.as_ref().is_none_or(|h| *h == new_hash) && gives(r, field, sub)
                })
        };
        let single = key
            .split_once('.')
            .map(|(_, sub)| sub)
            .or_else(|| rec.data.get("subkey").and_then(Value::as_str));
        if let Some(sub) = single {
            if !in_file(sub) && !stands(sub) && given_value(rec, &split_path(sub)).is_some() {
                out.push(restated(rec, new_hash, &BTreeSet::new()));
            }
            continue;
        }
        // Without `source_key` this is a verdict on the whole mapping. It goes stale, because a
        // tool must not vouch for the changed mapping.
        if !rec.data.contains_key("source_key") {
            continue;
        }
        let (gone, kept): (BTreeSet<&str>, BTreeSet<&str>) = rec
            .data
            .keys()
            .map(String::as_str)
            .filter(|k| !DESCRIBING_KEYS.contains(k))
            .partition(|k| in_file(k) || stands(k));
        if !kept.is_empty() {
            out.push(restated(rec, new_hash, &gone));
        }
    }
    out
}

/// Returns `raw` with `records` added after it. The bytes already there stay as they are.
pub(crate) fn ledger_with(raw: &[u8], records: &[MetaRecord]) -> Result<Vec<u8>, FesError> {
    let mut out = raw.to_vec();
    if out.last().is_some_and(|b| *b != b'\n') {
        out.push(b'\n');
    }
    for rec in records {
        out.extend_from_slice(encode_meta_jsonl_line(rec)?.as_bytes());
    }
    Ok(out)
}

/// `true` for a record [`restated`] made.
pub(crate) fn is_restatement(rec: &MetaRecord) -> bool {
    rec.id.starts_with(RESTATED_ID_PREFIX)
}

fn inlined_marker(retired: &[&str]) -> MetaRecord {
    let (ts, id) = next_meta_record_id();
    let mut marker = MetaRecord::simple(
        id,
        ts,
        "fes-inline".to_owned(),
        MetaKind::WorkLog,
        "Wrote the values of these records back into the entry file".to_owned(),
    );
    marker.verdict = Some("inlined".to_owned());
    marker
        .data
        .insert("inlined".to_owned(), serde_json::json!(retired));
    marker
}

/// Copies `rec` under `value_hash` without the sub-keys in `gone`. `author` and `ts` stay: they say
/// who checked the value and when, and a copy is not a new check.
fn restated(rec: &MetaRecord, value_hash: String, gone: &BTreeSet<&str>) -> MetaRecord {
    let mut new = rec.clone();
    let digest = blake3::hash(format!("{}\n{value_hash}", rec.id).as_bytes()).to_hex();
    new.id = format!("{RESTATED_ID_PREFIX}{}", &digest[..16]);
    new.value_hash = Some(value_hash);
    new.supersedes = Some(rec.id.clone());
    new.data.retain(|k, _| !gone.contains(k.as_str()));
    if let Some(Value::Array(hints)) = new.data.get_mut("restore") {
        hints.retain(|h| {
            h.get("key")
                .and_then(Value::as_str)
                .is_none_or(|k| !gone.contains(k))
        });
    }
    new
}

/// Restates the split sub-keys of a retired item record that the file item does not hold.
fn restate_item_rest(
    rec: &MetaRecord,
    at: &MetaAttachment,
    after: &Fields,
    later: &[&MetaRecord],
) -> Option<MetaRecord> {
    let item = after.get(&at.field)?.get(at.item_index?)?;
    let item_key = extract_record_item_key(&at.field, rec);
    // A restatement goes to the end of the ledger, so it must not outrank a later record.
    let given_later = |sub: &str| {
        later.iter().any(|r| {
            source_key(r) == source_key(rec)
                && r.value_hash == rec.value_hash
                && extract_record_item_key(&at.field, r) == item_key
                && r.data.get(sub).is_some_and(|v| !v.is_null())
        })
    };
    let (kept, gone): (BTreeSet<&str>, BTreeSet<&str>) = closed_split_keys_for_field(&at.field)
        .iter()
        .copied()
        .filter(|k| rec.data.contains_key(*k))
        .partition(|k| item.get(k).is_none_or(Value::is_null) && !given_later(k));
    let hash = rec.value_hash.clone()?;
    (!kept.is_empty()).then(|| restated(rec, hash, &gone))
}

/// `file` without each declared value that is equal to the one the ledger gives for it.
fn without_values_already_back(
    file: &Fields,
    records: &[MetaRecord],
    declared: &[MetaFieldDecl],
) -> Fields {
    let mut bare = file.clone();
    for decl in declared {
        match decl {
            MetaFieldDecl::Whole(field) => {
                bare.remove(field);
            }
            MetaFieldDecl::ListItemSubKey { field, subkey } => {
                for item in items_mut(&mut bare, field) {
                    remove_nested_key(item, std::slice::from_ref(subkey));
                }
            }
            MetaFieldDecl::SubKey { .. } => {}
        }
    }
    let given = rebuild_meta_fields(&bare, records, declared).fields;
    let live = live_meta_records(records);
    let mut base = file.clone();
    for decl in declared {
        match decl {
            MetaFieldDecl::Whole(field) => {
                if file.contains_key(field) && file.get(field) == given.get(field) {
                    base.remove(field);
                }
            }
            MetaFieldDecl::ListItemSubKey { field, subkey } => {
                for (idx, item) in items_mut(&mut base, field).iter_mut().enumerate() {
                    let ours = item.get(subkey);
                    let theirs = given.get(field).and_then(|v| v.get(idx)?.get(subkey));
                    if ours.is_some() && ours == theirs {
                        remove_nested_key(item, std::slice::from_ref(subkey));
                    }
                }
            }
            MetaFieldDecl::SubKey { field, subkeys } => {
                let full = format!("{field}.{}", subkeys.join("."));
                let theirs = live
                    .iter()
                    .rev()
                    .filter(|r| gives_sub_key(r, field, &full))
                    .find_map(|r| given_value(r, subkeys));
                let ours = file.get(field).and_then(|v| get_nested_key(v, subkeys));
                if let (true, Some(mapping)) = (
                    ours.is_some_and(|v| !v.is_null()) && ours == theirs,
                    base.get_mut(field),
                ) {
                    remove_nested_key(mapping, subkeys);
                }
            }
        }
    }
    base
}

fn items_mut<'a>(fields: &'a mut Fields, field: &str) -> &'a mut [Value] {
    match fields.get_mut(field) {
        Some(Value::Array(items)) => items,
        _ => &mut [],
    }
}

fn value_at<'a>(fields: &'a Fields, at: &MetaAttachment) -> Option<&'a Value> {
    let mut value = fields.get(&at.field)?;
    if let Some(idx) = at.item_index {
        value = value.get(idx)?;
    }
    get_nested_key(value, &at.subkey)
}

/// The frontmatter path a record gives a value for, as `rebuild_meta_fields` reads it.
pub(crate) fn source_key(rec: &MetaRecord) -> Option<&str> {
    rec.data
        .get("source_key")
        .and_then(Value::as_str)
        .or_else(|| rec.target.strip_prefix("field:"))
}

fn gives_sub_key(rec: &MetaRecord, field: &str, full: &str) -> bool {
    source_key(rec) == Some(full)
        || (source_key(rec) == Some(field)
            && rec.data.get("subkey").and_then(Value::as_str)
                == full.strip_prefix(field).and_then(|s| s.strip_prefix('.')))
}

/// `true` when `rec` gives a value for `field.sub`, in the shape `fes` or Pyrite writes.
fn gives(rec: &MetaRecord, field: &str, sub: &str) -> bool {
    if gives_sub_key(rec, field, &format!("{field}.{sub}")) {
        return given_value(rec, &split_path(sub)).is_some();
    }
    rec.data.get("source_key").and_then(Value::as_str) == Some(field)
        && !rec.data.contains_key("subkey")
        && rec.data.get(sub).is_some_and(|v| !v.is_null())
}

fn given_value<'a>(rec: &'a MetaRecord, path: &[String]) -> Option<&'a Value> {
    rec.data
        .get("value")
        .or_else(|| rec.data.get(path.last()?))
        .filter(|v| !v.is_null())
}

fn root(key: &str) -> &str {
    key.split_once('.').map_or(key, |(field, _)| field)
}

fn split_path(sub: &str) -> Vec<String> {
    sub.split('.').map(str::to_owned).collect()
}
