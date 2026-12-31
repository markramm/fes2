//! Drops check values that `fes patch --set` would only copy from an old record into the file.
//!
//! A caller reads `meta_fields`, edits an item and writes the list back, perhaps more than once.
//! The list still has the check the item had before the edit. In the file it would look like a new
//! check of the edited item, so it is removed from the payload with a warning.

use crate::write::meta::{effective_match_key, is_record_of_field};
use fes2_model::{
    compute_item_value_hash, extract_source_ref, find_record_item, live_meta_records, may_be_about,
    ItemKeys, MetaRecord, RecordItem,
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

/// Removes from `incoming` each check value that a record gave, unless the file has a value there or
/// the readers would give this one now. Other values are the caller's own and stay.
pub(crate) fn drop_copied_checks(
    before: &BeforePatch<'_>,
    incoming: &mut Value,
    warnings: &mut Vec<String>,
) {
    let Value::Array(items) = incoming else {
        return;
    };
    let records = classify_records(before, items);
    for (idx, item) in items.iter_mut().enumerate() {
        let copied: Vec<&String> = before
            .split_keys
            .iter()
            .filter(|sk| {
                item.get(sk.as_str()).is_some_and(|v| {
                    !v.is_null()
                        && current_value(&records, idx, sk) != Some(v)
                        && !file_has_check(before, item, sk)
                        && records.iter().any(|r| {
                            r.rec.data.get(sk.as_str()) == Some(v) && r.may_be_about(before, item)
                        })
                })
            })
            .collect();
        if copied.is_empty() {
            continue;
        }
        warnings.push(format!(
            "did not write {copied:?} of {}[{idx}]: it looks like a copy of an earlier check, because a record in .kb/meta/ that is not in force for this item gave the same value; record a new check with MCP `kb_meta_append`",
            before.field
        ));
        if let Some(obj) = item.as_object_mut() {
            obj.retain(|k, _| !copied.contains(&k));
        }
    }
}

/// The value the readers give for `subkey` of the new item at `idx`: that of the last record.
fn current_value<'a>(records: &[Classified<'a>], idx: usize, subkey: &str) -> Option<&'a Value> {
    records
        .iter()
        .rev()
        .filter(|r| r.live && r.new_item == Some(idx))
        .find_map(|r| r.rec.data.get(subkey).filter(|v| !v.is_null()))
}

struct Classified<'a> {
    rec: &'a MetaRecord,
    live: bool,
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
                live: live.contains(rec.id.as_str()),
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
