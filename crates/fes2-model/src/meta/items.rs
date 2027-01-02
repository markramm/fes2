//! Finds the list item a meta record is about: by the key the record names, then by `value_hash`.
//!
//! Two items may share a key, as when one page is cited twice. The hash then tells them apart, and
//! only items equal in both are duplicates. `meta_fields`, `kb_meta` and the check of a verification
//! all go through [`find_record_item`], so that they give the same answer. See ADR-0055 3a.4.

use crate::meta::rebuild::{extract_item_id, extract_source_ref, value_as_key_str};
use crate::meta::MetaRecord;
use serde_json::Value;

/// The keys a list item answers to.
#[derive(Debug, Clone)]
pub struct ItemKeys {
    id: Option<String>,
    /// The `url`, or else the `title`. Only for `sources`.
    source_ref: Option<String>,
}

impl ItemKeys {
    pub fn of(field: &str, item: &Value) -> Self {
        Self {
            id: extract_item_id(item),
            source_ref: is_sources(field)
                .then(|| extract_source_ref(item))
                .flatten(),
        }
    }
}

/// Which item a record is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordItem {
    /// The record names no item.
    NoKey,
    /// No item has the key.
    Missing,
    /// These items have the key, but none has the record's hash.
    Changed(Vec<usize>),
    Found(usize),
    /// These items are equal in key and in hash, so the record cannot be about one of them.
    Duplicates(Vec<usize>),
}

/// Finds the item of the list `field` that `rec` is about. `has_hash` says whether the item at an
/// index has the record's `value_hash`; it is asked only about items with the right key.
pub fn find_record_item(
    field: &str,
    rec: &MetaRecord,
    items: &[ItemKeys],
    has_hash: impl Fn(usize) -> bool,
) -> RecordItem {
    let (item_id, source_ref) = record_keys(field, rec);
    if item_id.is_none() && source_ref.is_none() {
        return RecordItem::NoKey;
    }
    // Pyrite names a source only by `source_ref`, also when the source has an `id:`.
    let has_key = |keys: &ItemKeys| match item_id.as_deref() {
        Some(id) => keys.id.as_deref().or(keys.source_ref.as_deref()) == Some(id),
        None => keys.source_ref.as_deref() == source_ref,
    };
    let with_key: Vec<usize> = (0..items.len()).filter(|&i| has_key(&items[i])).collect();
    if with_key.is_empty() {
        return RecordItem::Missing;
    }
    let hits: Vec<usize> = with_key.iter().copied().filter(|&i| has_hash(i)).collect();
    match hits.as_slice() {
        [] => RecordItem::Changed(with_key),
        [one] => RecordItem::Found(*one),
        _ => RecordItem::Duplicates(hits),
    }
}

/// `true` when `rec` may have been about `item` before an edit. A source keeps its `id:` when its
/// URL changes, so a record that names only a URL may have been about any source with an `id:`.
pub fn may_be_about(field: &str, rec: &MetaRecord, item: &ItemKeys) -> bool {
    match record_keys(field, rec) {
        (Some(id), _) => item.id.as_deref().or(item.source_ref.as_deref()) == Some(id.as_str()),
        (None, Some(source_ref)) => {
            item.id.is_some() || item.source_ref.as_deref() == Some(source_ref)
        }
        (None, None) => false,
    }
}

/// `true` when two records are about one item of the list `field` as it is now or once was: they
/// name it by a common key and hold the same hash.
pub fn same_record_item(field: &str, a: &MetaRecord, b: &MetaRecord) -> bool {
    if a.value_hash.is_none() || a.value_hash != b.value_hash {
        return false;
    }
    let ((id_a, ref_a), (id_b, ref_b)) = (record_keys(field, a), record_keys(field, b));
    match (id_a.as_deref(), id_b.as_deref()) {
        (Some(a), Some(b)) => a == b,
        (Some(id), None) => ref_b.is_some() && (ref_b == ref_a || ref_b == Some(id)),
        (None, Some(id)) => ref_a.is_some() && (ref_a == ref_b || ref_a == Some(id)),
        (None, None) => ref_a.is_some() && ref_a == ref_b,
    }
}

/// The `data.item_id` and, for `sources`, the `source_ref` of a record.
fn record_keys<'a>(field: &str, rec: &'a MetaRecord) -> (Option<String>, Option<&'a str>) {
    let source_ref = rec.source_ref.as_deref().map(str::trim);
    (
        rec.data.get("item_id").and_then(value_as_key_str),
        source_ref.filter(|s| is_sources(field) && !s.is_empty()),
    )
}

fn is_sources(field: &str) -> bool {
    field.eq_ignore_ascii_case("sources")
}
