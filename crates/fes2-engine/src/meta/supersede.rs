//! Finds the earlier verification that a new one replaces.

use crate::library::KbHandle;
use fes2_index::epistemic::{
    active_verification_indices_with_kbs, is_migrated_meta_record,
    is_promoting_verification_with_kbs, normalize_anchor_quote, verification_anchor,
};
use fes2_model::{records_retired_by_inline, EntryId, ErrorCode, FesError, MetaKind, MetaRecord};
use fes2_patch::{ItemAnchor, ItemAnchors, ParsedEntry};
use std::collections::BTreeSet;

/// Gives the id of the record that `new` replaces: the one `explicit` names, or else the newest
/// check of the same anchor. Only a passed check replaces another.
pub(super) fn find_superseded_verification_id(
    handle: &KbHandle,
    eid: &EntryId,
    parsed: &ParsedEntry,
    new: &MetaRecord,
    explicit: Option<&str>,
    known_kbs: &[String],
) -> Result<Option<String>, FesError> {
    if new.kind != MetaKind::Verification {
        return Ok(None);
    }
    if let Some(id) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return require_verification(handle, eid, id).map(Some);
    }
    let is_positive = new
        .verdict
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none_or(|v| v.eq_ignore_ascii_case("verified"))
        && new.data.get("verified") != Some(&serde_json::Value::Bool(false));
    if !is_positive {
        return Ok(None);
    }
    let records = handle.read_active_meta_records(eid)?;
    let policy = &handle.schema().epistemic;
    let items = ItemAnchors::new(parsed);
    if let Some(item) = items.of(new) {
        let active =
            active_verification_indices_with_kbs(&records, &items, policy, Some(known_kbs));
        let checks: Vec<&MetaRecord> = active
            .into_iter()
            .map(|idx| &records[idx])
            .filter(|r| !is_migrated_meta_record(r))
            .collect();
        return Ok(find_check_of_item(&checks, &items, new, &item).map(|r| r.id.clone()));
    }
    let inlined = records_retired_by_inline(&records);
    let anchor = verification_anchor(new, &items);
    let quote = normalize_anchor_quote(new.quote.as_deref());
    let prev = records.iter().enumerate().rev().find(|(idx, r)| {
        if r.kind != MetaKind::Verification
            || inlined.contains_key(idx)
            || r.resolved
            || r.target != new.target
            || is_migrated_meta_record(r)
            || !is_promoting_verification_with_kbs(r, policy, Some(known_kbs))
        {
            return false;
        }
        if new.target == "quote" {
            let hash_matches = new.value_hash.is_some() && r.value_hash == new.value_hash;
            let quote_matches =
                quote.is_some() && normalize_anchor_quote(r.quote.as_deref()) == quote;
            hash_matches || quote_matches
        } else {
            verification_anchor(r, &items) == anchor
        }
    });
    Ok(prev.map(|(_, r)| r.id.clone()))
}

fn require_verification(handle: &KbHandle, eid: &EntryId, id: &str) -> Result<String, FesError> {
    let existing = handle.read_active_meta_records(eid)?;
    let Some(found) = existing.iter().find(|r| r.id == id) else {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!(
                "verification record '{id}' not found on '{}:{}'",
                handle.name(),
                eid.as_str()
            ),
        ));
    };
    if found.kind != MetaKind::Verification {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "meta record '{id}' has kind '{}'; --supersedes expects a verification record",
                found.kind.as_str()
            ),
        ));
    }
    Ok(id.to_owned())
}

/// Finds the check in force that `new`, a check of `item`, replaces.
///
/// When items share a key and were edited, no hash says which of them an old check was about. It is
/// then taken to be about `item` if its `source_index` says so, or if every other item it could be
/// about has a check of its own. Otherwise it stays, because a stale check must not be hidden.
fn find_check_of_item<'r>(
    checks: &[&'r MetaRecord],
    items: &ItemAnchors<'_>,
    new: &MetaRecord,
    item: &ItemAnchor,
) -> Option<&'r MetaRecord> {
    let anchor = verification_anchor(new, items);
    let same = |r: &MetaRecord| verification_anchor(r, items) == anchor;
    if let Some(found) = checks.iter().rev().find(|r| same(r)) {
        return Some(found);
    }
    let &ItemAnchor::At(at) = item else {
        return None;
    };
    let mut checked = BTreeSet::new();
    let mut unsure = Vec::new();
    for rec in checks.iter().rev().filter(|r| r.target == new.target) {
        match items.of(rec) {
            Some(ItemAnchor::At(idx)) => {
                checked.insert(idx);
            }
            Some(ItemAnchor::OneOf(with_key, _))
                if with_key.contains(&at)
                    && normalize_anchor_quote(rec.quote.as_deref()) == anchor.quote =>
            {
                unsure.push((*rec, with_key));
            }
            Some(ItemAnchor::OneOf(..) | ItemAnchor::Gone(..)) | None => {}
        }
    }
    let index_is_at = |rec: &MetaRecord| {
        let index = rec.data.get("source_index");
        index.and_then(serde_json::Value::as_u64) == u64::try_from(at).ok()
    };
    let only_at = |with_key: &[usize]| with_key.iter().all(|i| *i == at || checked.contains(i));
    unsure
        .iter()
        .find(|(rec, _)| index_is_at(rec))
        .or_else(|| unsure.iter().find(|(_, with_key)| only_at(with_key)))
        .map(|(rec, _)| *rec)
}
