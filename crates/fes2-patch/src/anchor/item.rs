//! Which item of a list a verification record is about, so that a check of one item is not taken
//! for a check of another. Every item of `sources` has the one target `field:sources`.

use super::{resolve_doc_field_value, resolve_strict_jcs_field_value};
use crate::document::ParsedEntry;
use fes2_model::{find_record_item, ItemKeys, MetaAnchorTarget, MetaRecord, RecordItem};
use std::cell::RefCell;
use std::collections::BTreeMap;

/// The list item a record is about, in the entry as it is now. Two records with equal anchors are
/// about one item.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ItemAnchor {
    /// The item at `index`. It may have changed since the record was made.
    ///
    /// Sources can share a URL, so for a record that names one by URL, `recorded` is the position it
    /// gives. Two such records with different positions may be about two sources, one of which has
    /// another URL now or is gone.
    At { index: usize, recorded: Option<u64> },
    /// One of these items, which share a key. None has the recorded hash, so it is not certain which.
    OneOf(Vec<usize>, Option<String>),
    /// An item that is no longer in the list under this key, with the recorded hash.
    Gone(String, Option<String>),
}

struct ListItems {
    keys: Vec<ItemKeys>,
    ids: Vec<Option<String>>,
    urls: Vec<Option<String>>,
    hashes: Vec<Option<String>>,
}

/// Finds the items that records of one entry are about. Reads each list only once.
pub struct ItemAnchors<'a> {
    doc: &'a ParsedEntry,
    /// `None` for a field that is not a list.
    lists: RefCell<BTreeMap<String, Option<ListItems>>>,
}

impl<'a> ItemAnchors<'a> {
    pub fn new(doc: &'a ParsedEntry) -> Self {
        Self {
            doc,
            lists: RefCell::default(),
        }
    }

    /// `None` when `rec` is not about one list item.
    pub fn of(&self, rec: &MetaRecord) -> Option<ItemAnchor> {
        self.find(rec, |key, list, found| {
            let at = |index: usize| {
                let by_id = list.ids[index].as_ref() == Some(&key);
                let recorded = (!by_id).then(|| recorded_position(rec)).flatten();
                ItemAnchor::At { index, recorded }
            };
            match found {
                RecordItem::NoKey => None,
                RecordItem::Missing => Some(ItemAnchor::Gone(key, rec.value_hash.clone())),
                RecordItem::Found(index) => Some(at(index)),
                // The items are equal, so a check of one is a check of each.
                RecordItem::Duplicates(equal) => equal.first().map(|&index| at(index)),
                RecordItem::Changed(with_key) => Some(match with_key.as_slice() {
                    [one] => at(*one),
                    _ => ItemAnchor::OneOf(with_key, rec.value_hash.clone()),
                }),
            }
        })
    }

    /// The items that still have the content `rec` was made for: more than one when they are equal.
    pub fn unchanged(&self, rec: &MetaRecord) -> Vec<usize> {
        self.find(rec, |_, _, found| match found {
            RecordItem::Found(index) => Some(vec![index]),
            RecordItem::Duplicates(equal) => Some(equal),
            RecordItem::NoKey | RecordItem::Missing | RecordItem::Changed(_) => None,
        })
        .unwrap_or_default()
    }

    /// `true` when `rec` names by its URL the source at `index`, which has an `id:` now, and no other
    /// source has that URL.
    pub fn named_before_id(&self, rec: &MetaRecord, index: usize) -> bool {
        self.find(rec, |key, list, found| {
            let mut with_url =
                (0..list.urls.len()).filter(|&i| list.urls[i].as_ref() == Some(&key));
            let only = with_url.next() == Some(index) && with_url.next().is_none();
            (only && found == RecordItem::Missing).then_some(())
        })
        .is_some()
    }

    fn find<T>(
        &self,
        rec: &MetaRecord,
        then: impl FnOnce(String, &ListItems, RecordItem) -> Option<T>,
    ) -> Option<T> {
        let Ok(MetaAnchorTarget::Field(field)) = MetaAnchorTarget::parse(&rec.target) else {
            return None;
        };
        if !may_name_item(&field, rec) {
            return None;
        }
        let key = fes2_model::extract_record_item_key(&field, rec)?;
        let mut lists = self.lists.borrow_mut();
        let list = lists
            .entry(field.clone())
            .or_insert_with(|| read_list(self.doc, &field))
            .as_ref()?;
        let has_hash = |i: usize| rec.value_hash.is_some() && list.hashes[i] == rec.value_hash;
        let found = find_record_item(&field, rec, &list.keys, has_hash);
        then(key, list, found)
    }
}

/// The position in the list that `rec` gives for its item.
pub fn recorded_position(rec: &MetaRecord) -> Option<u64> {
    rec.data.get("source_index")?.as_u64()
}

/// `false` for a record of `sources` whose `source_ref` is only the evidence for a check of the
/// whole list.
pub(super) fn may_name_item(field: &str, rec: &MetaRecord) -> bool {
    !is_sources(field)
        || ["item_id", "source_key", "source_index"]
            .iter()
            .any(|k| rec.data.contains_key(*k))
}

fn is_sources(field: &str) -> bool {
    field.eq_ignore_ascii_case("sources")
}

/// Reads the list `field`. A missing or empty one has no items.
fn read_list(doc: &ParsedEntry, field: &str) -> Option<ListItems> {
    let value = resolve_strict_jcs_field_value(doc, field)
        .ok()
        .flatten()
        // A value that cannot be hashed still has items with keys.
        .or_else(|| resolve_doc_field_value(doc, field).cloned());
    let items = match &value {
        None | Some(serde_json::Value::Null) => &[],
        Some(value) => value.as_array()?.as_slice(),
    };
    Some(ListItems {
        keys: items.iter().map(|it| ItemKeys::of(field, it)).collect(),
        ids: items.iter().map(fes2_model::extract_item_id).collect(),
        urls: items
            .iter()
            .map(|it| fes2_model::extract_source_ref(it).filter(|_| is_sources(field)))
            .collect(),
        hashes: items
            .iter()
            .map(|it| fes2_model::compute_item_value_hash(field, it).ok())
            .collect(),
    })
}
