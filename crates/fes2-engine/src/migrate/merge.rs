//! Merges the records a migration makes into a ledger that already holds some.

use crate::meta::inline_ledger::{is_restatement, restate_changed_mappings, source_key, Change};
use fes2_model::{
    closed_split_keys_for_field, extract_record_item_key, is_inlined_marker, live_meta_records,
    mapping_record_data, rebuild_kb_meta, rebuild_meta_fields, same_record_item, MappingRecord,
    MetaFieldDecl, MetaRecord,
};
use fes2_patch::parse_entry_lenient;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Copies into `existing` the records of `incoming`, another copy of the same ledger, that it
/// lacks. Returns how many were added, and whether an existing record changed.
pub(crate) fn merge_ledger_copies(
    existing: &mut Vec<MetaRecord>,
    incoming: &[MetaRecord],
) -> (usize, bool) {
    let incoming_ids: BTreeSet<&str> = incoming.iter().map(|r| r.id.as_str()).collect();
    let incoming_live = live_ids(incoming);
    let mut updated = drop_later_inlines(existing, &incoming_ids, &incoming_live);
    let by_id: BTreeMap<String, usize> = existing
        .iter()
        .enumerate()
        .map(|(pos, r)| (r.id.clone(), pos))
        .collect();
    let live = live_ids(existing);
    // Only a record in force under an id the other copy lacks can be the same move under another id.
    let mut unpaired: Vec<usize> = (0..existing.len())
        .filter(|&pos| {
            let id = existing[pos].id.as_str();
            live.contains(id) && !incoming_ids.contains(id)
        })
        .collect();

    let mut added = 0usize;
    for rec in incoming {
        let found = by_id.get(&rec.id).copied().or_else(|| {
            let may_pair = incoming_live.contains(&rec.id);
            let at = unpaired
                .iter()
                .position(|&pos| may_pair && is_same_move(&existing[pos], rec))?;
            Some(unpaired.remove(at))
        });
        match found {
            Some(pos) => updated |= take_hash(&mut existing[pos], rec),
            None => {
                existing.push(rec.clone());
                added += 1;
            }
        }
    }
    (added, updated)
}

/// Puts back in force the records that an inline or a migrate retired in `existing` only.
///
/// The caller replaces the entry file of `existing` with the one of the other copy. So a value that
/// was written back there is out of the file again, and only the retired record still gives it.
fn drop_later_inlines(
    existing: &mut Vec<MetaRecord>,
    incoming_ids: &BTreeSet<&str>,
    incoming_live: &BTreeSet<String>,
) -> bool {
    let live_before = live_ids(existing);
    let mut changed = false;
    let mut in_force = incoming_live.clone();
    existing.retain_mut(|rec| {
        if incoming_ids.contains(rec.id.as_str()) {
            return true;
        }
        if is_restatement(rec)
            && rec
                .supersedes
                .as_ref()
                .is_some_and(|s| in_force.contains(s))
        {
            in_force.insert(rec.id.clone());
            changed = true;
            return false;
        }
        if !is_inlined_marker(rec) {
            return true;
        }
        let Some(Value::Array(named)) = rec.data.get_mut("inlined") else {
            return true;
        };
        let before = named.len();
        named.retain(|id| !id.as_str().is_some_and(|id| in_force.contains(id)));
        changed |= named.len() != before;
        !named.is_empty() || before == 0
    });
    if !changed {
        return false;
    }
    // A migrate after that inline recorded the same move again under a new id. The record put back
    // in force already stands for it, so keeping both would repeat a list item.
    let live = live_ids(existing);
    let reopened: Vec<MetaRecord> = existing
        .iter()
        .filter(|r| live.contains(&r.id) && !live_before.contains(&r.id))
        .cloned()
        .collect();
    for back in &reopened {
        let again = existing.iter().position(|r| {
            live_before.contains(&r.id)
                && !incoming_ids.contains(r.id.as_str())
                && is_same_move(r, back)
        });
        if let Some(pos) = again {
            existing.remove(pos);
        }
    }
    true
}

/// Adds the records one migration makes for an entry it changes from `before` to `after`.
///
/// A record already there is reused only while it is in force and is the one that gives the value.
/// Any other move is a new record, so a value that returns is not lost behind an older record.
pub(crate) fn add_moved_records(
    existing: &mut Vec<MetaRecord>,
    incoming: &[MetaRecord],
    entry_id: &str,
    (before, after): (&[u8], &[u8]),
) -> (usize, bool) {
    let restated = {
        let fields = |raw: &[u8]| {
            let text = std::str::from_utf8(raw).ok()?;
            Some(parse_entry_lenient(text, entry_id).ok()?.fields)
        };
        match (fields(before), fields(after)) {
            (Some(b), Some(a)) => {
                restate_changed_mappings(&b, &a, Change::Ahead, &live_meta_records(existing))
            }
            _ => Vec::new(),
        }
    };
    let restated_count = restated.len();
    existing.extend(restated);
    let (added, updated) = append_moves(existing, incoming);
    (restated_count + added, updated)
}

/// `true` when every reader gives `value` for the whole field `field` once the records `moved` are
/// in the ledger `existing` and the field is out of the file.
///
/// List items carry no mark of the list they came from, so a reader adds them to the items already
/// in force, and ignores them behind a value that is not a list.
pub(crate) fn whole_field_reads_back(
    existing: &[MetaRecord],
    moved: &[MetaRecord],
    field: &str,
    value: &Value,
) -> bool {
    if existing.is_empty() {
        return true;
    }
    let mut ledger = existing.to_vec();
    append_moves(&mut ledger, moved);
    let (file, declared) = (BTreeMap::new(), [MetaFieldDecl::Whole(field.to_owned())]);
    rebuild_meta_fields(&file, &ledger, &declared)
        .fields
        .get(field)
        == Some(value)
        && rebuild_kb_meta(&file, "", &ledger, &declared)
            .fields
            .get(field)
            == Some(value)
}

/// Adds each record of `incoming` that no record in force already stands for.
fn append_moves(existing: &mut Vec<MetaRecord>, incoming: &[MetaRecord]) -> (usize, bool) {
    let live = live_ids(existing);
    let mut last_in_slot: BTreeMap<Slot, usize> = BTreeMap::new();
    for (pos, rec) in existing.iter().enumerate() {
        if live.contains(&rec.id) {
            last_in_slot.extend(slots(rec).into_iter().map(|slot| (slot, pos)));
        }
    }
    let mut reusable: Vec<usize> = (0..existing.len())
        .filter(|&pos| {
            live.contains(&existing[pos].id)
                && slots(&existing[pos])
                    .iter()
                    .all(|s| last_in_slot.get(s) == Some(&pos))
        })
        .collect();
    let mut ids: BTreeSet<String> = existing.iter().map(|r| r.id.clone()).collect();

    let (mut added, mut updated) = (0usize, false);
    for rec in incoming {
        let same = reusable.iter().position(|&pos| {
            is_same_move(&existing[pos], rec)
                && !existing[pos + 1..]
                    .iter()
                    .any(|later| live.contains(&later.id) && gives_same_item(later, rec))
        });
        if let Some(at) = same {
            let pos = reusable.remove(at);
            updated |= take_hash(&mut existing[pos], rec);
            continue;
        }
        let mut new = rec.clone();
        let mut n = 2usize;
        while ids.contains(&new.id) {
            new.id = format!("{}-r{n}", rec.id);
            n += 1;
        }
        ids.insert(new.id.clone());
        existing.push(new);
        added += 1;
    }
    (added, updated)
}

/// `true` when both give values for one list item. They can name it in different ways, which
/// [`slots`] cannot see: Pyrite names a source only by its URL, also when it has an `id:`.
fn gives_same_item(a: &MetaRecord, b: &MetaRecord) -> bool {
    source_key(a).is_some_and(|field| {
        source_key(b) == Some(field)
            && !closed_split_keys_for_field(field).is_empty()
            && same_record_item(field, a, b)
    })
}

/// The value a record gives, for records where a later one replaces an earlier one.
type Slot = (String, Option<String>, Option<String>);

fn slots(rec: &MetaRecord) -> Vec<Slot> {
    if let Some(record) = MappingRecord::parse(rec) {
        let field = record.field.to_owned();
        // Only a field with a split list holds items; a mapping may have a sub-key `item_id`.
        if !closed_split_keys_for_field(record.field).is_empty() {
            let item = extract_record_item_key(record.field, rec);
            return vec![(field, item, None)];
        }
        return record
            .subkeys()
            .into_iter()
            .map(|sub| (field.clone(), None, Some(sub.to_owned())))
            .collect();
    }
    let whole = rec.data.get("shape").and_then(Value::as_str) == Some("value");
    source_key(rec)
        .filter(|_| whole)
        .map(|key| (key.to_owned(), None, None))
        .into_iter()
        .collect()
}

fn live_ids(records: &[MetaRecord]) -> BTreeSet<String> {
    live_meta_records(records)
        .into_iter()
        .map(|r| r.id.clone())
        .collect()
}

fn take_hash(existing: &mut MetaRecord, rec: &MetaRecord) -> bool {
    if rec.value_hash.is_none() || existing.value_hash == rec.value_hash {
        return false;
    }
    existing.value_hash.clone_from(&rec.value_hash);
    true
}

/// `true` when both records were written by `fes migrate` for the same value at the same place.
fn is_same_move(a: &MetaRecord, b: &MetaRecord) -> bool {
    let content = |r: &MetaRecord| MetaRecord {
        id: String::new(),
        ts: chrono::DateTime::UNIX_EPOCH,
        value_hash: None,
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        data: data_in_shared_shape(r),
        ..r.clone()
    };
    a.author == "fes-migrate" && content(a) == content(b)
}

/// The `data` this release writes for the same value, so a record of an earlier one still matches.
fn data_in_shared_shape(rec: &MetaRecord) -> BTreeMap<String, Value> {
    MappingRecord::parse(rec)
        .and_then(|m| {
            let sub = m.dotted_subkey?;
            let value = rec.data.get("value")?.clone();
            Some(mapping_record_data(m.field, sub, value))
        })
        .unwrap_or_else(|| rec.data.clone())
}
