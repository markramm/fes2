//! Drops check values that `fes patch --set` would only copy from an old record into the file.
//!
//! A caller reads `meta_fields`, edits an item and writes the list back, perhaps more than once.
//! The list still has the check the item had before the edit. In the file it would look like a new
//! check of the edited item, so it is removed from the payload with a warning.

use crate::write::meta::effective_match_key;
use fes2_model::{
    compute_item_value_hash, extract_source_ref, find_record_item, item_hash_with_times_in_utc,
    jcs_serialize, live_meta_records, may_be_about, ErrorCode, FesError, ItemKeys, MetaRecord,
    RecordItem,
};
use serde_json::Value;
use std::collections::BTreeSet;

/// What a list was before a patch: its items in the file, and the entry's active records.
pub(crate) struct BeforePatch<'a> {
    pub field: &'a str,
    pub split_keys: &'a BTreeSet<String>,
    pub items: &'a [Value],
    /// The hashes a record of each item may hold, the one over the parsed item last.
    pub item_hashes: &'a [Vec<String>],
    pub records: &'a [MetaRecord],
}

/// Removes from `incoming` the check values that are only a copy of an earlier check.
///
/// This is decided for each item as a whole. One value that no record of the item gave, and that
/// the file does not hold, makes it a new check, and then all its values stay: `verified` has two
/// values, so a new check often repeats an old one. Without such a value a copy and a new check
/// look the same. Then the copied values are left out, with a warning. The patch is refused if the
/// item is unchanged and another value is in force, because leaving them out would keep that one.
pub(crate) fn drop_copied_checks(
    before: &BeforePatch<'_>,
    incoming: &mut Value,
    warnings: &mut Vec<String>,
) -> Result<(), FesError> {
    let Value::Array(items) = incoming else {
        return Ok(());
    };
    let records = classify_records(before, items);
    for (idx, item) in items.iter_mut().enumerate() {
        let copied = copied_checks(before, &records, idx, item);
        if copied.is_empty() {
            continue;
        }
        if let Some((sk, in_force)) = other_value_in_force(before, &records, idx, item, &copied) {
            return Err(replaced_check_error(before.field, idx, sk, in_force));
        }
        warnings.push(format!(
            "did not write {copied:?} of {}[{idx}]: it looks like a copy of an earlier check, because a record in .kb/meta/ that is not in force for this item gave the same value; if it is a new check, record it with MCP `kb_meta_append`, or include a check value that no earlier check had, such as who made it",
            before.field
        ));
        if let Some(obj) = item.as_object_mut() {
            obj.retain(|k, _| !copied.contains(&k));
        }
    }
    Ok(())
}

/// Keys kept with the checks that do not say that someone checked the item. A new value for one of
/// them does not make the values beside it a new check.
const NOT_A_CHECK: &[&str] = &["archive_url", "found_by"];

/// Compares as the ledger's hashes do, so that `1.0` and the `1` a client sends back are equal.
fn same_value(a: &Value, b: &Value) -> bool {
    a == b || matches!((jcs_serialize(a), jcs_serialize(b)), (Ok(a), Ok(b)) if a == b)
}

/// The check keys of `item` whose values only a record that is not in force gave. Empty when the
/// item holds a new check.
fn copied_checks<'a>(
    before: &BeforePatch<'a>,
    records: &[Classified<'_>],
    idx: usize,
    item: &Value,
) -> Vec<&'a String> {
    let mut copied = Vec::new();
    if is_check_before_quotes(before, records, idx, item) {
        return copied;
    }
    for sk in before.split_keys {
        let Some(value) = item.get(sk.as_str()).filter(|v| !v.is_null()) else {
            continue;
        };
        if current_value(records, idx, sk).is_some_and(|v| same_value(v, value)) {
            continue;
        }
        let in_file = file_check(before, item, sk);
        if in_file.is_some_and(|v| same_value(v, value)) {
            continue;
        }
        if !an_earlier_check_gave(before, records, item, sk, value) {
            if NOT_A_CHECK.contains(&sk.as_str()) {
                continue;
            }
            return Vec::new();
        }
        if in_file.is_none() {
            copied.push(sk);
        }
    }
    copied
}

fn replaced_check_error(field: &str, idx: usize, subkey: &str, in_force: &Value) -> FesError {
    FesError::new(
        ErrorCode::MetaItemUnmatched,
        format!(
            "'{subkey}' of {field}[{idx}] has the value of an earlier check, but the check in force says {in_force}"
        ),
    )
    .with_suggestion(format!(
        "If the list was read earlier, read meta_fields again. If this is a new check, record it with MCP `kb_meta_append`, or include in {field}[{idx}] a check value that no earlier check had, such as who made it."
    ))
}

/// `true` when a record that may be about `item` gave `value` for `subkey`.
fn an_earlier_check_gave(
    before: &BeforePatch<'_>,
    records: &[Classified<'_>],
    item: &Value,
    subkey: &str,
    value: &Value,
) -> bool {
    records.iter().any(|r| {
        let given = r.rec.data.get(subkey);
        given.is_some_and(|v| same_value(v, value)) && r.may_be_about(before, item)
    })
}

/// A check key for which `item` differs from the value in force, with that value: of the ledger for
/// a `copied` key, and of the file for the others. `None` when the patch edits the item: going back
/// to content that was checked before puts the check of that content in force again, which is what
/// the edit asks for. The order of the records does not matter, because a later one may be about
/// other content or another source.
fn other_value_in_force<'a>(
    before: &BeforePatch<'a>,
    records: &[Classified<'a>],
    idx: usize,
    item: &Value,
    copied: &[&'a String],
) -> Option<(&'a String, &'a Value)> {
    same_items_in_file(before, item).next()?;
    before.split_keys.iter().find_map(|sk| {
        let other = if copied.contains(&sk) {
            current_value(records, idx, sk)
        } else if NOT_A_CHECK.contains(&sk.as_str()) {
            None
        } else {
            let given = item.get(sk.as_str()).filter(|v| !v.is_null())?;
            file_check(before, item, sk).filter(|v| !v.is_null() && !same_value(v, given))
        };
        Some((sk, other?))
    })
}

/// The value the readers give for `subkey` of the new item at `idx`: that of the last record.
fn current_value<'a>(records: &[Classified<'a>], idx: usize, subkey: &str) -> Option<&'a Value> {
    records
        .iter()
        .rev()
        .filter(|r| r.in_force && r.new_item == Some(idx))
        .find_map(|r| r.rec.data.get(subkey).filter(|v| !v.is_null()))
}

/// `true` when `item` has exactly the check it had before a patch put its times in quotes. After
/// that no reader gives the check, but the content it is about is still there.
///
/// This holds for the whole check or not at all, so that no part of it is written alone. It does
/// not hold when the patch edits the item, when the file has another value or a null for one of
/// the keys, or when readers take a record as about the item.
fn is_check_before_quotes(
    before: &BeforePatch<'_>,
    records: &[Classified<'_>],
    idx: usize,
    item: &Value,
) -> bool {
    let field = before.field;
    let about_item = |r: &Classified<'_>| r.in_force && r.new_item == Some(idx);
    if same_items_in_file(before, item).next().is_none() || records.iter().any(about_item) {
        return false;
    }
    let Some(in_utc) = item_hash_with_times_in_utc(field, item) else {
        return false;
    };
    let keys = [ItemKeys::of(field, item)];
    let earlier: Vec<&MetaRecord> = records
        .iter()
        .rev()
        .filter(|r| r.in_force && r.new_item.is_none())
        .map(|r| r.rec)
        .filter(|rec| {
            let has_hash = |_| rec.value_hash.as_ref() == Some(&in_utc);
            find_record_item(field, rec, &keys, has_hash) == RecordItem::Found(0)
        })
        .collect();
    let set = |v: &&Value| !v.is_null();
    before.split_keys.iter().all(|sk| {
        let was = earlier.iter().find_map(|r| r.data.get(sk).filter(set));
        let same = match (was, item.get(sk).filter(set)) {
            (Some(was), Some(given)) => same_value(was, given),
            (was, given) => was.is_none() && given.is_none(),
        };
        same && file_check(before, item, sk)
            .is_none_or(|v| was.is_some_and(|was| same_value(v, was)))
    })
}

struct Classified<'a> {
    rec: &'a MetaRecord,
    in_force: bool,
    /// The item of the new list that has the record's key and content.
    new_item: Option<usize>,
    /// The key of the item that has them in the file or in the new list.
    item_key: Option<String>,
    /// When the record names only a URL and the source at its position in the file has that URL:
    /// the key of that source.
    key_at_position: Option<String>,
}

impl Classified<'_> {
    /// `true` when the record is about `item`, or was before an edit as far as anyone can tell.
    fn may_be_about(&self, before: &BeforePatch<'_>, item: &Value) -> bool {
        let field = before.field;
        if self.item_key.is_some() {
            return self.item_key == effective_match_key(field, item);
        }
        // An item that lost its `id:` in this patch still has the URL it had in the file.
        let source_ref = extract_source_ref(item);
        // The position decides no match. It only clears a source with another URL of suspicion.
        if self.key_at_position.is_some()
            && self.key_at_position != effective_match_key(field, item)
            && source_ref.as_deref() != record_source_ref(self.rec)
        {
            return false;
        }
        let in_file = before
            .items
            .iter()
            .filter(|old| source_ref.is_some() && extract_source_ref(old) == source_ref);
        std::iter::once(item)
            .chain(in_file)
            .any(|it| may_be_about(field, self.rec, &ItemKeys::of(field, it)))
    }
}

fn classify_records<'a>(before: &BeforePatch<'a>, new_items: &[Value]) -> Vec<Classified<'a>> {
    let field = before.field;
    let find_old = item_finder(field, before.items, before.item_hashes.to_vec());
    let new_hashes = new_items.iter().map(|it| hashes_of_new(before, it));
    let find_new = item_finder(field, new_items, new_hashes.collect());
    let live: BTreeSet<&str> = live_meta_records(before.records)
        .into_iter()
        .map(|r| r.id.as_str())
        .collect();
    before
        .records
        .iter()
        // No reader takes a value from a record that does not name the list in `source_key`.
        .filter(|r| r.data.get("source_key").and_then(Value::as_str) == Some(field))
        .map(|rec| {
            let new_item = find_new(rec);
            let item = find_old(rec)
                .map(|i| &before.items[i])
                .or_else(|| new_item.map(|i| &new_items[i]));
            Classified {
                rec,
                in_force: live.contains(rec.id.as_str()),
                new_item,
                item_key: item.and_then(|it| effective_match_key(field, it)),
                key_at_position: key_at_position(field, rec, before.items),
            }
        })
        .collect()
}

fn record_source_ref(rec: &MetaRecord) -> Option<&str> {
    rec.source_ref.as_deref().map(str::trim)
}

fn key_at_position(field: &str, rec: &MetaRecord, items: &[Value]) -> Option<String> {
    if rec.data.contains_key("item_id") {
        return None;
    }
    let index = rec.data.get("source_index").and_then(Value::as_u64)?;
    let item = items.get(usize::try_from(index).ok()?)?;
    let source_ref = extract_source_ref(item)?;
    (Some(source_ref.as_str()) == record_source_ref(rec))
        .then(|| effective_match_key(field, item))
        .flatten()
}

/// The hashes a record of `item` in the new list may hold. The caller gives a time as the parsed
/// file has it, so an item the patch does not edit also keeps the hash over the file's text.
fn hashes_of_new(before: &BeforePatch<'_>, item: &Value) -> Vec<String> {
    let Ok(hash) = compute_item_value_hash(before.field, item) else {
        return Vec::new();
    };
    let unchanged = |old: &&Vec<String>| old.last() == Some(&hash);
    let mut hashes: Vec<String> = before
        .item_hashes
        .iter()
        .filter(unchanged)
        .flatten()
        .cloned()
        .collect();
    hashes.push(hash);
    hashes
}

/// Returns a function that finds the one item with a record's key and content.
fn item_finder<'a>(
    field: &'a str,
    items: &[Value],
    hashes: Vec<Vec<String>>,
) -> impl Fn(&MetaRecord) -> Option<usize> + use<'a> {
    let keys: Vec<ItemKeys> = items.iter().map(|it| ItemKeys::of(field, it)).collect();
    move |rec| {
        let has_hash = |i: usize| {
            rec.value_hash
                .as_ref()
                .is_some_and(|h| hashes[i].contains(h))
        };
        match find_record_item(field, rec, &keys, has_hash) {
            RecordItem::Found(i) => Some(i),
            RecordItem::NoKey
            | RecordItem::Missing
            | RecordItem::Changed(_)
            | RecordItem::Duplicates(_) => None,
        }
    }
}

/// The value, also an explicit null, that the file has for `subkey` in the same item with the same
/// content.
fn file_check<'a>(before: &BeforePatch<'a>, item: &Value, subkey: &str) -> Option<&'a Value> {
    same_items_in_file(before, item).find_map(|old| old.get(subkey))
}

/// The items in the file with the key and the content of `item`.
fn same_items_in_file<'a>(
    before: &BeforePatch<'a>,
    item: &Value,
) -> impl Iterator<Item = &'a Value> + use<'a> {
    let field = before.field;
    let key = effective_match_key(before.field, item);
    let hash = compute_item_value_hash(before.field, item).ok();
    before.items.iter().filter(move |old| {
        effective_match_key(field, old) == key && compute_item_value_hash(field, old).ok() == hash
    })
}
