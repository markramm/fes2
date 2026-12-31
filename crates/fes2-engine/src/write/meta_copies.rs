//! Drops check values that `fes patch --set` would only copy from an old record into the file.
//!
//! A caller reads `meta_fields`, edits an item and writes the list back, perhaps more than once.
//! The list still has the check the item had before the edit. In the file it would look like a new
//! check of the edited item, so it is removed from the payload with a warning.

use crate::write::meta::{effective_match_key, is_record_of_field};
use fes2_model::{
    compute_item_value_hash, find_record_item, live_meta_records, may_be_about, ItemKeys,
    MetaRecord, RecordItem,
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

/// Removes from `incoming` each check value that the file does not have, that no record in force
/// gives the item, and that an older record gave. Other values are the caller's own and stay.
pub(crate) fn drop_copied_checks(
    before: &BeforePatch<'_>,
    incoming: &mut Value,
    warnings: &mut Vec<String>,
) {
    let Value::Array(items) = incoming else {
        return;
    };
    let records = records_with_their_item(before, items);
    for (idx, item) in items.iter_mut().enumerate() {
        let keys = ItemKeys::of(before.field, item);
        let is_copy = |subkey: &str, val: &Value| {
            let gives = |r: &MetaRecord| r.data.get(subkey) == Some(val);
            let in_force = records
                .iter()
                .any(|r| r.live && r.item == Some(idx) && gives(r.rec));
            !in_force
                && records.iter().any(|r| {
                    r.item.is_none_or(|i| i == idx)
                        && may_be_about(before.field, r.rec, &keys)
                        && gives(r.rec)
                })
        };
        let copied: Vec<&String> = before
            .split_keys
            .iter()
            .filter(|sk| {
                item.get(sk.as_str())
                    .is_some_and(|v| !v.is_null() && is_copy(sk, v))
                    && !file_has_check(before, item, sk)
            })
            .collect();
        if copied.is_empty() {
            continue;
        }
        warnings.push(format!(
            "did not write {copied:?} of {}[{idx}]: the value is that of an earlier check in .kb/meta/ that is no longer in force for this item; record a new check with MCP `kb_meta_append`",
            before.field
        ));
        if let Some(obj) = item.as_object_mut() {
            obj.retain(|k, _| !copied.contains(&k));
        }
    }
}

struct RecordWithItem<'a> {
    rec: &'a MetaRecord,
    live: bool,
    /// The item of the new list whose key and content the record has.
    item: Option<usize>,
}

fn records_with_their_item<'a>(
    before: &BeforePatch<'a>,
    items: &[Value],
) -> Vec<RecordWithItem<'a>> {
    let field = before.field;
    let keys: Vec<ItemKeys> = items.iter().map(|it| ItemKeys::of(field, it)).collect();
    let hashes: Vec<Option<String>> = items
        .iter()
        .map(|it| compute_item_value_hash(field, it).ok())
        .collect();
    let live: BTreeSet<&str> = live_meta_records(before.records)
        .into_iter()
        .map(|r| r.id.as_str())
        .collect();
    before
        .records
        .iter()
        .filter(|r| is_record_of_field(field, r))
        .map(|rec| {
            let has_hash = |i: usize| rec.value_hash.is_some() && hashes[i] == rec.value_hash;
            RecordWithItem {
                rec,
                live: live.contains(rec.id.as_str()),
                item: match find_record_item(field, rec, &keys, has_hash) {
                    RecordItem::Found(i) => Some(i),
                    RecordItem::NoKey
                    | RecordItem::Missing
                    | RecordItem::Changed(_)
                    | RecordItem::Duplicates(_) => None,
                },
            }
        })
        .collect()
}

/// `true` when the file has a value for `subkey` in the same item with the same content.
fn file_has_check(before: &BeforePatch<'_>, item: &Value, subkey: &str) -> bool {
    let key = effective_match_key(before.field, item);
    let hash = compute_item_value_hash(before.field, item).ok();
    before.items.iter().any(|old| {
        old.get(subkey).is_some()
            && effective_match_key(before.field, old) == key
            && compute_item_value_hash(before.field, old).ok() == hash
    })
}
