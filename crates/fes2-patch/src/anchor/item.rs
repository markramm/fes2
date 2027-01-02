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
    /// The item at this position. It may have changed since the record was made.
    At(usize),
    /// One of these items, which share a key. None has the recorded hash, so it is not certain which.
    OneOf(Vec<usize>, Option<String>),
    /// An item that is no longer in the list: its key and the recorded hash.
    Gone(String, Option<String>),
}

struct ListItems {
    keys: Vec<ItemKeys>,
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
        match find_record_item(&field, rec, &list.keys, has_hash) {
            RecordItem::NoKey => None,
            RecordItem::Missing => Some(ItemAnchor::Gone(key, rec.value_hash.clone())),
            RecordItem::Found(idx) => Some(ItemAnchor::At(idx)),
            // The items are equal, so a check of one is a check of each.
            RecordItem::Duplicates(equal) => equal.first().copied().map(ItemAnchor::At),
            RecordItem::Changed(with_key) => Some(match with_key.as_slice() {
                [one] => ItemAnchor::At(*one),
                _ => ItemAnchor::OneOf(with_key, rec.value_hash.clone()),
            }),
        }
    }
}

/// `false` for a record of `sources` whose `source_ref` is only the evidence for a check of the
/// whole list.
pub(super) fn may_name_item(field: &str, rec: &MetaRecord) -> bool {
    !field.eq_ignore_ascii_case("sources")
        || ["item_id", "source_key", "source_index"]
            .iter()
            .any(|k| rec.data.contains_key(*k))
}

/// Reads the list `field`. A missing one has no items.
fn read_list(doc: &ParsedEntry, field: &str) -> Option<ListItems> {
    let value = resolve_strict_jcs_field_value(doc, field)
        .ok()
        .flatten()
        // A value that cannot be hashed still has items with keys.
        .or_else(|| resolve_doc_field_value(doc, field).cloned());
    let items = match &value {
        Some(value) => value.as_array()?.as_slice(),
        None => &[],
    };
    Some(ListItems {
        keys: items.iter().map(|it| ItemKeys::of(field, it)).collect(),
        hashes: items
            .iter()
            .map(|it| fes2_model::compute_item_value_hash(field, it).ok())
            .collect(),
    })
}
