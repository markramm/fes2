//! Drops check values that `fes patch --set` would only copy from an old record into the file.
//!
//! A caller reads `meta_fields`, edits an item and writes the list back, perhaps more than once.
//! The list still has the check the item had before the edit. In the file it would look like a new
//! check of the edited item, so it is removed from the payload with a warning.

use crate::write::meta::{effective_match_key, is_record_of_field};
use fes2_model::{
    compute_item_value_hash, extract_source_ref, find_record_item, jcs_serialize,
    live_meta_records, may_be_about, ErrorCode, FesError, ItemKeys, MetaRecord, RecordItem,
};
use serde_json::Value;
use std::collections::BTreeSet;

/// What a list was before a patch: its items in the file, and the entry's active records.
pub(crate) struct BeforePatch<'a> {
    pub field: &'a str,
    pub split_keys: &'a BTreeSet<String>,
    pub items: &'a [Value],
    pub records: &'a [MetaRecord],
}

/// Removes from `incoming` the check values that are only a copy of an earlier check.
///
/// This is decided for each item as a whole. One value that no record of the item gave, and that
/// the file does not hold, makes it a new check, and then all its values stay: `verified` has two
/// values, so a new check often repeats an old one. Without such a value a copy and a new check
/// look the same. Then the copied values are left out, with a warning. The patch is refused if a
/// later check of the unchanged item gives another value, because leaving them out would keep it.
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
        if let Some((sk, in_force)) = copied
            .iter()
            .find_map(|sk| Some((sk, later_value(before, &records, idx, item, sk)?)))
        {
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
    for sk in before.split_keys {
        let Some(value) = item.get(sk.as_str()).filter(|v| !v.is_null()) else {
            continue;
        };
        if current_value(records, idx, sk).is_some_and(|(_, v)| same_value(v, value)) {
            continue;
        }
        let in_file = file_check(before, item, sk);
        if in_file.is_some_and(|v| same_value(v, value)) {
            continue;
        }
        if last_record_with(before, records, item, sk).is_none() {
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
            "'{subkey}' of {field}[{idx}] has the value of an earlier check, but a later check that is in force says {in_force}"
        ),
    )
    .with_suggestion(format!(
        "If the list was read before the later check, read meta_fields again. If this is a new check, record it with MCP `kb_meta_append`, or include in {field}[{idx}] a check value that no earlier check had, such as who made it."
    ))
}

/// The position in the ledger of the last record that may be about `item` and gave its value for
/// `subkey`.
fn last_record_with(
    before: &BeforePatch<'_>,
    records: &[Classified<'_>],
    item: &Value,
    subkey: &str,
) -> Option<usize> {
    let value = item.get(subkey)?;
    records.iter().rposition(|r| {
        let given = r.rec.data.get(subkey);
        given.is_some_and(|v| same_value(v, value)) && r.may_be_about(before, item)
    })
}

/// The value in force for `subkey`, if it is of a later check than the one `item` repeats. `None`
/// when the patch edits the item: the list then is not old, and going back to content that was
/// checked before puts the check of that content in force again.
fn later_value<'a>(
    before: &BeforePatch<'_>,
    records: &[Classified<'a>],
    idx: usize,
    item: &Value,
    subkey: &str,
) -> Option<&'a Value> {
    same_items_in_file(before, item).next()?;
    let (at, value) = current_value(records, idx, subkey)?;
    (Some(at) > last_record_with(before, records, item, subkey)).then_some(value)
}

/// The value the readers give for `subkey` of the new item at `idx`, that of the last record, and
/// the position of the record in the ledger.
fn current_value<'a>(
    records: &[Classified<'a>],
    idx: usize,
    subkey: &str,
) -> Option<(usize, &'a Value)> {
    records
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, r)| r.gives_values && r.new_item == Some(idx))
        .find_map(|(at, r)| Some((at, r.rec.data.get(subkey).filter(|v| !v.is_null())?)))
}

struct Classified<'a> {
    rec: &'a MetaRecord,
    /// The readers take values from it: it is in force and names the list in `data.source_key`.
    gives_values: bool,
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
    let find_old = item_finder(field, before.items);
    let find_new = item_finder(field, new_items);
    let live: BTreeSet<&str> = live_meta_records(before.records)
        .into_iter()
        .map(|r| r.id.as_str())
        .collect();
    before
        .records
        .iter()
        .filter(|r| is_record_of_field(field, r))
        .map(|rec| {
            let new_item = find_new(rec);
            let item = find_old(rec)
                .map(|i| &before.items[i])
                .or_else(|| new_item.map(|i| &new_items[i]));
            Classified {
                rec,
                gives_values: live.contains(rec.id.as_str())
                    && rec.data.get("source_key").and_then(Value::as_str) == Some(field),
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

/// Returns a function that finds the one item with a record's key and content.
fn item_finder<'a>(
    field: &'a str,
    items: &[Value],
) -> impl Fn(&MetaRecord) -> Option<usize> + use<'a> {
    let keys: Vec<ItemKeys> = items.iter().map(|it| ItemKeys::of(field, it)).collect();
    let hashes: Vec<Option<String>> = items
        .iter()
        .map(|it| compute_item_value_hash(field, it).ok())
        .collect();
    move |rec| {
        let has_hash = |i: usize| rec.value_hash.is_some() && hashes[i] == rec.value_hash;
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
