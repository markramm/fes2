//! The records `fes meta inline` appends to a ledger once values are back in the entry file.
//!
//! An `inlined` marker names each record that gave a value now in the file. A value such a record
//! still gives, or one whose mapping changed its hash, is restated in a new record whose
//! `supersedes` names the old one. See ADR-0055 3.2, rules 2 and 4.

use crate::meta::file_fields::{Fields, FileFields};
use crate::meta::next_meta_record_id;
use fes2_model::{
    closed_split_keys_for_field, extract_record_item_key, get_nested_key, live_meta_records,
    FesError, MappingRecord, MetaAttachment, MetaFieldDecl, MetaKind, MetaRecord,
    RESTATED_ID_PREFIX,
};
use fes2_patch::encode_meta_jsonl_line;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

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
    base: &FileFields,
    after: &FileFields,
    change: Change,
    records: &[MetaRecord],
    declared: &[MetaFieldDecl],
) -> Vec<MetaRecord> {
    let attachments = base.rebuild(records, declared).attachments;
    let back: BTreeMap<&str, &MetaAttachment> = attachments
        .iter()
        .filter(|a| value_at(after.parsed(), a).is_some())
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
    let lists: BTreeSet<&str> = back
        .values()
        .filter(|a| a.item_index.is_some())
        .map(|a| a.field.as_str())
        .collect();
    for field in lists {
        out.extend(restate_item_rests(field, (base, after), &retired, &live));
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
    file: &FileFields,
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
    before: &FileFields,
    after: &FileFields,
    change: Change,
    live: &[&MetaRecord],
) -> Vec<MetaRecord> {
    let mut out = Vec::new();
    for rec in live {
        // A verdict on the whole mapping has no `source_key`, so it is not one of these. It goes
        // stale, because a tool must not vouch for the changed mapping.
        let Some(record) = MappingRecord::parse(rec) else {
            continue;
        };
        let field = record.field;
        let new_hashes = after.mapping_hashes(field);
        let (Some(new), Some(new_hash)) = (after.get(field), new_hashes.first()) else {
            continue;
        };
        if !holds_one_of(rec, &before.mapping_hashes(field)) || holds_one_of(rec, &new_hashes) {
            continue;
        }
        // An explicit null is not the value, so what it hides is kept.
        let in_file =
            |sub: &str| get_nested_key(new, &split_path(sub)).is_some_and(|v| !v.is_null());
        let stands = |sub: &str| {
            change == Change::Done
                && live.iter().any(|r| {
                    holds_one_of(r, &new_hashes)
                        && given_value(r, field, &split_path(sub)).is_some()
                })
        };
        let (gone, kept): (BTreeSet<&str>, BTreeSet<&str>) = record
            .subkeys()
            .into_iter()
            .partition(|k| in_file(k) || stands(k));
        if !kept.is_empty() {
            out.push(restated(rec, new_hash.clone(), &gone));
        }
    }
    out
}

/// Returns `raw` with `records` added after it. The bytes already there stay as they are.
pub(crate) fn ledger_with(raw: &[u8], records: &[MetaRecord]) -> Result<Vec<u8>, FesError> {
    let mut out = raw.to_vec();
    end_last_line(&mut out);
    for rec in records {
        out.extend_from_slice(encode_meta_jsonl_line(rec)?.as_bytes());
    }
    Ok(out)
}

/// Adds the newline a ledger's last line lacks, so that a record can follow it.
pub(crate) fn end_last_line(ledger: &mut Vec<u8>) {
    if ledger.last().is_some_and(|b| *b != b'\n') {
        ledger.push(b'\n');
    }
}

/// Returns `base`, or `base` with a number after it when `ids` has it already, and adds it to `ids`.
pub(crate) fn unused_id(ids: &mut BTreeSet<String>, base: String) -> String {
    let mut id = base.clone();
    let mut n = 2usize;
    while !ids.insert(id.clone()) {
        id = format!("{base}-r{n}");
        n += 1;
    }
    id
}

pub(crate) fn inlined_marker(retired: &[&str]) -> MetaRecord {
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

/// Restates what the records of each item of the list `field` still give once `retired` are marked.
///
/// Writing a list again puts a plain timestamp in quotes, which gives its item another hash though
/// it says the same. Then every check and value of that item is restated, in ledger order, so that
/// none goes stale and none outranks a later one.
fn restate_item_rests(
    field: &str,
    (before, after): (&FileFields, &FileFields),
    retired: &[&str],
    live: &[&MetaRecord],
) -> Vec<MetaRecord> {
    let (old, new) = (before.item_hashes(field), after.item_hashes(field));
    let items = after.get(field).and_then(Value::as_array);
    let mut out = Vec::new();
    for (idx, item) in items.into_iter().flatten().enumerate() {
        let (Some(old_hashes), Some(new_hashes)) = (old.get(idx), new.get(idx)) else {
            continue;
        };
        if old[..idx].contains(old_hashes) {
            continue;
        }
        let about: Vec<&MetaRecord> = live
            .iter()
            .copied()
            .filter(|r| source_key(r) == Some(field) && holds_one_of(r, old_hashes))
            .collect();
        let rehashed = about.iter().any(|r| !holds_one_of(r, new_hashes));
        for (pos, rec) in about.iter().enumerate() {
            let hash = if rehashed {
                new_hashes.first()
            } else {
                rec.value_hash.as_ref()
            };
            let Some(hash) = hash.cloned() else {
                continue;
            };
            let held = closed_split_keys_for_field(field)
                .iter()
                .copied()
                .filter(|k| rec.data.contains_key(*k));
            if !retired.contains(&rec.id.as_str()) {
                // A copy of an open challenge would count as a second one.
                let needed = rec.kind == MetaKind::Verification || held.count() > 0;
                if rehashed && needed {
                    out.push(restated(rec, hash, &BTreeSet::new()));
                }
                continue;
            }
            // A restatement goes to the end of the ledger, so it must not outrank a later record.
            let given_later = |sub: &str| {
                about[pos + 1..].iter().any(|r| {
                    extract_record_item_key(field, r) == extract_record_item_key(field, rec)
                        && r.data.get(sub).is_some_and(|v| !v.is_null())
                })
            };
            let (kept, gone): (BTreeSet<&str>, BTreeSet<&str>) = held.partition(|k| {
                item.get(k).is_none_or(Value::is_null) && (rehashed || !given_later(k))
            });
            if !kept.is_empty() {
                out.push(restated(rec, hash, &gone));
            }
        }
    }
    out
}

fn holds_one_of(rec: &MetaRecord, hashes: &[String]) -> bool {
    rec.value_hash.as_ref().is_some_and(|h| hashes.contains(h))
}

/// `file` without each declared value that is equal to the one the ledger gives for it.
fn without_values_already_back(
    file: &FileFields,
    records: &[MetaRecord],
    declared: &[MetaFieldDecl],
) -> FileFields {
    let mut bare = file.clone();
    for decl in declared {
        match decl {
            MetaFieldDecl::Whole(field) => {
                bare.remove(field);
            }
            MetaFieldDecl::ListItemSubKey { field, subkey } => {
                for idx in 0..list_len(file, field) {
                    bare.remove_subkey(field, Some(idx), std::slice::from_ref(subkey));
                }
            }
            MetaFieldDecl::SubKey { .. } => {}
        }
    }
    let given = bare.rebuild(records, declared).fields;
    let live = live_meta_records(records);
    let mut base = file.clone();
    for decl in declared {
        match decl {
            MetaFieldDecl::Whole(field) => {
                if file.get(field).is_some() && file.get(field) == given.get(field) {
                    base.remove(field);
                }
            }
            MetaFieldDecl::ListItemSubKey { field, subkey } => {
                for idx in 0..list_len(file, field) {
                    let ours = file.get(field).and_then(|v| v.get(idx)?.get(subkey));
                    let theirs = given.get(field).and_then(|v| v.get(idx)?.get(subkey));
                    if ours.is_some() && ours == theirs {
                        base.remove_subkey(field, Some(idx), std::slice::from_ref(subkey));
                    }
                }
            }
            MetaFieldDecl::SubKey { field, subkeys } => {
                let theirs = live
                    .iter()
                    .rev()
                    .find_map(|r| given_value(r, field, subkeys));
                let ours = file.get(field).and_then(|v| get_nested_key(v, subkeys));
                if ours.is_some_and(|v| !v.is_null()) && ours == theirs {
                    base.remove_subkey(field, None, subkeys);
                }
            }
        }
    }
    base
}

fn list_len(file: &FileFields, field: &str) -> usize {
    file.get(field)
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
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

/// The value `rec` gives for the sub-key of the mapping `field` at `path`, unless it is null.
fn given_value<'a>(rec: &'a MetaRecord, field: &str, path: &[String]) -> Option<&'a Value> {
    MappingRecord::parse(rec)
        .filter(|m| m.field == field)?
        .value(path)
        .filter(|v| !v.is_null())
}

pub(crate) fn root(key: &str) -> &str {
    key.split_once('.').map_or(key, |(field, _)| field)
}

fn split_path(sub: &str) -> Vec<String> {
    sub.split('.').map(str::to_owned).collect()
}
