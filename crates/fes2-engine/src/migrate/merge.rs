//! Merges the records a migration makes into a ledger that already holds some.

use crate::meta::inline_ledger::{is_restatement, restate_changed_mappings, source_key, Change};
use fes2_model::{extract_record_item_key, is_inlined_marker, live_meta_records, MetaRecord};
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
    let mut added = restated.len();
    existing.extend(restated);

    let live = live_ids(existing);
    let mut last_in_slot: BTreeMap<Slot, usize> = BTreeMap::new();
    for (pos, rec) in existing.iter().enumerate() {
        if let (true, Some(slot)) = (live.contains(&rec.id), slot(rec)) {
            last_in_slot.insert(slot, pos);
        }
    }
    let mut reusable: Vec<usize> = (0..existing.len())
        .filter(|&pos| {
            live.contains(&existing[pos].id)
                && slot(&existing[pos]).is_none_or(|s| last_in_slot.get(&s) == Some(&pos))
        })
        .collect();
    let mut ids: BTreeSet<String> = existing.iter().map(|r| r.id.clone()).collect();

    let mut updated = false;
    for rec in incoming {
        let same = reusable
            .iter()
            .position(|&pos| is_same_move(&existing[pos], rec));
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

/// The value a record gives, for records where a later one replaces an earlier one.
type Slot = (String, Option<String>, Option<String>);

fn slot(rec: &MetaRecord) -> Option<Slot> {
    let key = source_key(rec)?.to_owned();
    let text = |name: &str| rec.data.get(name).and_then(Value::as_str);
    if rec.value_hash.is_some() {
        let root = key.split_once('.').map_or(key.as_str(), |(f, _)| f);
        let item = extract_record_item_key(root, rec);
        return Some((key, item, text("subkey").map(str::to_owned)));
    }
    (text("shape") == Some("value")).then_some((key, None, None))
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
        ..r.clone()
    };
    a.author == "fes-migrate" && content(a) == content(b)
}
