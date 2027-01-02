//! Plans the records a migration adds to a ledger that already holds some.

use crate::meta::file_fields::FileFields;
use crate::meta::inline_ledger::{restate_changed_mappings, source_key, unused_id, Change};
use fes2_model::{
    closed_split_keys_for_field, extract_record_item_key, live_meta_records, mapping_record_data,
    rebuild_kb_meta, rebuild_meta_fields, same_record_item, MappingRecord, MetaFieldDecl,
    MetaRecord, ParsedMetaLedger,
};
use fes2_patch::parse_entry_lenient;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Returns the records to append to `ledger` for one migration that changes an entry from `before`
/// to `after` and moves the values in `incoming`.
///
/// A record already there is reused only while it is in force and is the one that gives the value.
/// Any other move is a new record, so a value that returns is not lost behind an older record.
pub(crate) fn records_to_append(
    ledger: &ParsedMetaLedger,
    incoming: &[MetaRecord],
    entry_id: &str,
    (before, after): (&[u8], &[u8]),
) -> Vec<MetaRecord> {
    // `active_records` starts after the last deletion marker, also when that line is damaged.
    let mut all = ledger.active_records.clone();
    let held = all.len();
    let live = live_meta_records(&all);
    let fields = |raw: &[u8]| {
        let text = std::str::from_utf8(raw).ok()?;
        let mappings = live.iter().filter_map(|r| MappingRecord::parse(r));
        let entry = parse_entry_lenient(text, entry_id).ok()?;
        Some(FileFields::new(entry, mappings.map(|m| m.field)))
    };
    if let (Some(b), Some(a)) = (fields(before), fields(after)) {
        let restated = restate_changed_mappings(&b, &a, Change::Ahead, &live);
        all.extend(restated);
    }
    let ids = ledger.all_records.iter().map(|r| r.id.clone()).collect();
    append_moves(&mut all, incoming, ids);
    all.split_off(held)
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
    append_moves(&mut ledger, moved, BTreeSet::new());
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

/// Adds each record of `incoming` that no record in force already stands for. One that is in force
/// under another hash, or that a later record of the same item follows, is superseded. `ids` holds
/// the ids used in the ledger before `existing`.
fn append_moves(
    existing: &mut Vec<MetaRecord>,
    incoming: &[MetaRecord],
    mut ids: BTreeSet<String>,
) {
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
    ids.extend(existing.iter().map(|r| r.id.clone()));

    for rec in incoming {
        let mut new = rec.clone();
        let same = reusable.iter().position(|&pos| {
            is_same_move(&existing[pos], rec)
                && !existing[pos + 1..]
                    .iter()
                    .any(|later| live.contains(&later.id) && gives_same_item(later, rec))
        });
        if let Some(at) = same {
            let held = &existing[reusable.remove(at)];
            if rec.value_hash.is_none() || held.value_hash == rec.value_hash {
                continue;
            }
            new.supersedes = Some(held.id.clone());
        } else if let Some(held) = existing
            .iter()
            .rev()
            .find(|r| live.contains(&r.id) && is_same_move(r, rec) && gives_same_item(r, rec))
        {
            // A later record follows it. The link lets another copy of the ledger retire both.
            new.supersedes = Some(held.id.clone());
        }
        new.id = unused_id(&mut ids, new.id);
        existing.push(new);
    }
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
pub(crate) type Slot = (String, Option<String>, Option<String>);

pub(crate) fn slots(rec: &MetaRecord) -> Vec<Slot> {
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

pub(crate) fn live_ids(records: &[MetaRecord]) -> BTreeSet<String> {
    live_meta_records(records)
        .into_iter()
        .map(|r| r.id.clone())
        .collect()
}

/// `true` when both records were written by `fes migrate` for the same value at the same place.
pub(crate) fn is_same_move(a: &MetaRecord, b: &MetaRecord) -> bool {
    let content = |r: &MetaRecord| MetaRecord {
        id: String::new(),
        ts: chrono::DateTime::UNIX_EPOCH,
        value_hash: None,
        supersedes: None,
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        data: data_in_shared_shape(r),
        ..r.clone()
    };
    a.author == "fes-migrate" && content(a) == content(b)
}

/// The `data` this release writes for the same value, so a record of an earlier one still matches.
pub(crate) fn data_in_shared_shape(rec: &MetaRecord) -> BTreeMap<String, Value> {
    MappingRecord::parse(rec)
        .and_then(|m| {
            let sub = m.dotted_subkey?;
            let value = rec.data.get("value")?.clone();
            Some(mapping_record_data(m.field, sub, value))
        })
        .unwrap_or_else(|| rec.data.clone())
}
