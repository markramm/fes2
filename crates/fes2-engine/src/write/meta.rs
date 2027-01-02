//! Keeps meta records attached when `fes patch` replaces a whole list field whose items have
//! sub-keys stored in `.kb/meta/`.
//!
//! When a caller performs a whole-field `PatchOp::Set` on a list field that has declared split
//! sub-keys (e.g. `sources[].verified`, `claims[].outcome`) or existing active meta records:
//! - Items matched by `source_ref` / `item_id` with an identical JCS `sha256:` hash keep their
//!   split sub-keys.
//! - Items whose JCS `sha256:` hash changed have old check keys moved out into a stale meta
//!   record in `.kb/meta/<encoded>.jsonl` with a reported warning.
//! - A check value copied from a record that is no longer in force is not written (`meta_copies`).
//! - Existing items with meta that are missing from the incoming payload, or ambiguous same-key
//!   duplicates without explicit `id:`, are refused with `ErrorCode::MetaItemUnmatched`.
//!
//! See ADR-0055.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::meta::{append_meta_record_line, next_meta_record_id};
use crate::read::read_meta_with_status;
use crate::write::meta_copies::{drop_copied_checks, BeforePatch};
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    closed_split_keys_for_field, compute_item_value_hash, extract_item_id, extract_list_item_key,
    extract_record_item_key, extract_source_ref, find_record_item, item_value_hashes,
    live_meta_records, EntryId, EpistemicState, ErrorCode, FesError, ItemKeys, MetaFieldDecl,
    MetaKind, MetaRecord, PatchOp, RecordItem, VerificationStatus,
};
use fes2_patch::{resolve_strict_jcs_field_value, ParsedEntry};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct ReconciledPatchMeta {
    pub ops: Vec<PatchOp>,
    pub stale_records: Vec<MetaRecord>,
    pub warnings: Vec<String>,
}

/// Reconciles whole-field `PatchOp::Set` operations against declared split sub-keys and existing
/// active `.kb/meta/` item records.
pub(crate) fn reconcile_patch_split_meta(
    handle: &KbHandle,
    clean_id: &str,
    entry_type: &str,
    actor: &str,
    before_entry: &ParsedEntry,
    ops: &[PatchOp],
) -> Result<ReconciledPatchMeta, FesError> {
    let declared = handle.schema().effective_meta_fields(Some(entry_type));
    let mut declared_list_splits: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for decl in &declared {
        if let MetaFieldDecl::ListItemSubKey { field, subkey } = decl {
            declared_list_splits
                .entry(field.clone())
                .or_default()
                .insert(subkey.clone());
        }
    }

    let active_records = if handle.schema().has_unsupported_meta_format() {
        Vec::new()
    } else if let Ok(eid) = EntryId::parse_lenient(clean_id) {
        handle.read_active_meta_records(&eid)?
    } else {
        Vec::new()
    };

    let mut reconciled_ops = Vec::with_capacity(ops.len());
    let mut stale_records = Vec::new();
    let mut warnings = Vec::new();

    for op in ops {
        let PatchOp::Set { field, value } = op else {
            reconciled_ops.push(op.clone());
            continue;
        };
        let split_keys = collect_protected_split_keys(field, &declared_list_splits);
        let field_meta_keys = collect_active_item_meta_keys(field, &active_records);
        let has_protection = !split_keys.is_empty() || !field_meta_keys.is_empty();
        if !has_protection {
            reconciled_ops.push(op.clone());
            continue;
        }
        let existing_items = before_entry
            .fields
            .get(field)
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let item_hashes = hashes_in_file(before_entry, field, existing_items);
        let mut updated_val = if existing_items.is_empty() {
            value.clone()
        } else {
            reconcile_list_field_set(
                &ListReconcileCtx {
                    field,
                    actor,
                    split_keys: &split_keys,
                    field_meta_keys: &field_meta_keys,
                    items_of_records: &items_of_records(
                        field,
                        existing_items,
                        &item_hashes,
                        &active_records,
                    ),
                },
                existing_items,
                value,
                &mut stale_records,
                &mut warnings,
            )?
        };
        let before = BeforePatch {
            field,
            split_keys: &split_keys,
            items: existing_items,
            item_hashes: &item_hashes,
            records: &active_records,
        };
        drop_copied_checks(&before, &mut updated_val, &mut warnings)?;
        reconciled_ops.push(PatchOp::Set {
            field: field.clone(),
            value: updated_val,
        });
    }

    if !stale_records.is_empty() {
        if let Some(msg) = handle
            .schema()
            .unsupported_meta_format_warning(handle.name())
        {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "{msg}; refusing patch that would drop split check keys without writing .kb/meta/"
                ),
            ));
        }
    }

    Ok(ReconciledPatchMeta {
        ops: reconciled_ops,
        stale_records,
        warnings,
    })
}

fn collect_protected_split_keys(
    field: &str,
    declared_list_splits: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeSet<String> {
    let mut keys = declared_list_splits.get(field).cloned().unwrap_or_default();
    if !keys.is_empty() {
        for closed in closed_split_keys_for_field(field) {
            keys.insert((*closed).to_owned());
        }
    }
    keys
}

fn collect_active_item_meta_keys(field: &str, records: &[MetaRecord]) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for rec in records.iter().filter(|r| is_record_of_field(field, r)) {
        if let Some(k) = extract_record_item_key(field, rec) {
            keys.insert(k);
        }
    }
    keys
}

pub(crate) fn is_record_of_field(field: &str, rec: &MetaRecord) -> bool {
    rec.data.get("source_key").and_then(Value::as_str) == Some(field)
        || rec.target.strip_prefix("field:") == Some(field)
}

struct ListReconcileCtx<'a> {
    field: &'a str,
    actor: &'a str,
    split_keys: &'a BTreeSet<String>,
    field_meta_keys: &'a BTreeSet<String>,
    /// The existing items a record in force is about, by the rule the readers use.
    items_of_records: &'a BTreeSet<usize>,
}

fn reconcile_list_field_set(
    ctx: &ListReconcileCtx<'_>,
    existing_items: &[Value],
    incoming_val: &Value,
    stale_records: &mut Vec<MetaRecord>,
    warnings: &mut Vec<String>,
) -> Result<Value, FesError> {
    let Value::Array(incoming_items) = incoming_val else {
        if existing_items
            .iter()
            .enumerate()
            .any(|(i, it)| item_has_meta(ctx, i, it))
        {
            return Err(FesError::new(
                ErrorCode::MetaItemUnmatched,
                format!(
                    "cannot replace list field '{}' containing items with verification/meta state with a non-list value",
                    ctx.field
                ),
            )
            .with_suggestion(format!(
                "Use item-level --remove {}=<key> to remove items explicitly.",
                ctx.field
            )));
        }
        return Ok(incoming_val.clone());
    };

    check_duplicate_keys(ctx, existing_items, incoming_items)?;
    let mut updated_incoming = incoming_items.clone();

    for (e_idx, e_item) in existing_items.iter().enumerate() {
        let has_meta = item_has_meta(ctx, e_idx, e_item);
        if !has_meta {
            continue;
        }
        let Some(match_key) = effective_match_key(ctx.field, e_item) else {
            if !incoming_items.contains(e_item) {
                return Err(FesError::new(
                    ErrorCode::MetaItemUnmatched,
                    format!(
                        "existing item {}[{e_idx}] has split meta keys but no key (url/title or id:) and cannot be matched in whole-field set",
                        ctx.field
                    ),
                )
                .with_suggestion(format!(
                    "Add an explicit 'id:' to the item or remove it explicitly with --remove {}=<item>.",
                    ctx.field
                )));
            }
            continue;
        };

        let matched_indices: Vec<usize> = incoming_items
            .iter()
            .enumerate()
            .filter_map(|(i, inc)| {
                (effective_match_key(ctx.field, inc).as_deref() == Some(match_key.as_str()))
                    .then_some(i)
            })
            .collect();

        match matched_indices.as_slice() {
            [] => {
                return Err(FesError::new(
                    ErrorCode::MetaItemUnmatched,
                    format!(
                        "existing item '{match_key}' in '{}' has verification/meta state and is missing from whole-field set; use --remove {}={match_key} to remove it explicitly",
                        ctx.field, ctx.field
                    ),
                )
                .with_suggestion(format!(
                    "Remove it explicitly with --remove {}={match_key}, or include the item in the --set payload.",
                    ctx.field
                )));
            }
            [inc_idx] => {
                reconcile_matched_item(
                    ctx,
                    MatchedItemRef {
                        idx: e_idx,
                        key: &match_key,
                        existing: e_item,
                    },
                    &mut updated_incoming[*inc_idx],
                    stale_records,
                    warnings,
                )?;
            }
            _ => {
                return Err(FesError::new(
                    ErrorCode::MetaItemUnmatched,
                    format!(
                        "ambiguous duplicate key '{match_key}' in incoming '{}' payload",
                        ctx.field
                    ),
                )
                .with_suggestion(format!(
                    "Add an explicit 'id:' to each duplicate item or use item-level --remove {}={match_key}.",
                    ctx.field
                )));
            }
        }
    }

    Ok(Value::Array(updated_incoming))
}

fn check_duplicate_keys(
    ctx: &ListReconcileCtx<'_>,
    existing_items: &[Value],
    incoming_items: &[Value],
) -> Result<(), FesError> {
    let mut existing_counts: BTreeMap<String, (usize, bool)> = BTreeMap::new();
    for (idx, item) in existing_items.iter().enumerate() {
        if let Some(k) = effective_match_key(ctx.field, item) {
            let entry = existing_counts.entry(k).or_insert((0, false));
            entry.0 += 1;
            if item_has_meta(ctx, idx, item) {
                entry.1 = true;
            }
        }
    }
    for (key, (count, any_meta)) in existing_counts {
        if count > 1 && any_meta {
            return Err(FesError::new(
                ErrorCode::MetaItemUnmatched,
                format!(
                    "ambiguous duplicate key '{key}' in existing '{}' list (multiple items share the same key without distinct 'id:')",
                    ctx.field
                ),
            )
            .with_suggestion(format!(
                "Add an explicit 'id:' to each duplicate item, or remove one explicitly with --remove {}={key}.",
                ctx.field
            )));
        }
    }
    let mut incoming_counts: BTreeMap<String, usize> = BTreeMap::new();
    for item in incoming_items {
        if let Some(k) = effective_match_key(ctx.field, item) {
            *incoming_counts.entry(k).or_insert(0) += 1;
        }
    }
    for (key, count) in incoming_counts {
        if count > 1 && ctx.field_meta_keys.contains(&key) {
            return Err(FesError::new(
                ErrorCode::MetaItemUnmatched,
                format!(
                    "ambiguous duplicate key '{key}' in incoming '{}' list; add explicit 'id:' to each item",
                    ctx.field
                ),
            )
            .with_suggestion(format!(
                "Add an explicit 'id:' to each item sharing '{key}', or use --remove {}={key}.",
                ctx.field
            )));
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct MatchedItemRef<'a> {
    idx: usize,
    key: &'a str,
    existing: &'a Value,
}

fn reconcile_matched_item(
    ctx: &ListReconcileCtx<'_>,
    matched: MatchedItemRef<'_>,
    inc_item: &mut Value,
    stale_records: &mut Vec<MetaRecord>,
    warnings: &mut Vec<String>,
) -> Result<(), FesError> {
    let old_hash = compute_item_value_hash(ctx.field, matched.existing)?;
    let new_hash = compute_item_value_hash(ctx.field, inc_item)?;
    let existing_split_vals = extract_in_file_split_keys(matched.existing, ctx.split_keys);

    if old_hash == new_hash {
        // Value unchanged: preserve any in-file split sub-keys omitted by bounded-read writeback.
        if let Some(inc_obj) = inc_item.as_object_mut() {
            for (sk, val) in existing_split_vals {
                inc_obj.entry(sk).or_insert(val);
            }
        }
        return Ok(());
    }

    // Value changed: strip ALL declared split keys from incoming payload unconditionally
    // (prevents writing stale check keys back after a --with-meta-fields read + edit).
    // When only a record that names the URL protects the item, `drop_copied_checks` drops the
    // copies and leaves new values.
    let has_own_meta = item_has_own_meta(ctx, matched.existing);
    if let Some(inc_obj) = inc_item.as_object_mut().filter(|_| has_own_meta) {
        for sk in ctx.split_keys {
            inc_obj.remove(sk);
        }
    }
    if !existing_split_vals.is_empty() {
        stale_records.push(build_stale_split_record(
            ctx,
            matched,
            &old_hash,
            &existing_split_vals,
        ));
    }
    warnings.push(format!(
        "item '{}' in '{}' changed (value_hash {old_hash} -> {new_hash}); prior check keys are now stale in .kb/meta/",
        matched.key, ctx.field
    ));
    Ok(())
}

/// Appends stale split-meta records generated by a whole-field content edit.
pub(crate) fn append_patch_stale_records(
    handle: &KbHandle,
    clean_id: &str,
    records: &[MetaRecord],
) -> Result<(), FesError> {
    if records.is_empty() {
        return Ok(());
    }
    if let Some(msg) = handle
        .schema()
        .unsupported_meta_format_warning(handle.name())
    {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("{msg}; refusing .kb/meta/ write"),
        ));
    }
    let eid = EntryId::parse_lenient(clean_id)?;
    for rec in records {
        append_meta_record_line(handle, &eid, rec)?;
    }
    Ok(())
}

pub(crate) fn simulate_dry_run_epistemic(
    scoped: &ScopedLibrary<'_>,
    handle: &KbHandle,
    index: &SqliteIndex,
    clean_id: &str,
    patched_doc: &fes2_patch::ParsedEntry,
) -> Result<EpistemicState, FesError> {
    let scope = scoped.read_scope();
    let current = compute_epistemic_summary(index, handle.name(), clean_id, &scope)?;
    if patched_doc
        .fields
        .get("status")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| {
            matches!(
                s.to_ascii_lowercase().as_str(),
                "refuted" | "retracted" | "rejected"
            )
        })
    {
        return Ok(EpistemicState::Refuted);
    }
    if current.open_challenges > 0 || !current.contradicted_by.is_empty() {
        return Ok(EpistemicState::Contested);
    }
    let eid = EntryId::parse_lenient(clean_id)?;
    let policy = &handle.schema().epistemic;
    let known_kbs = scoped.all_library_kb_names();
    let meta = read_meta_with_status(handle, &eid, patched_doc, &known_kbs)?;
    if meta.iter().any(|m| {
        fes2_index::epistemic::is_promoting_verification_with_kbs(
            &m.record,
            policy,
            Some(&known_kbs),
        ) && matches!(
            m.verification_status,
            Some(VerificationStatus::Stale { .. })
        )
    }) {
        return Ok(EpistemicState::Stale);
    }
    Ok(current.state)
}

fn build_stale_split_record(
    ctx: &ListReconcileCtx<'_>,
    matched: MatchedItemRef<'_>,
    old_hash: &str,
    old_split_vals: &BTreeMap<String, Value>,
) -> MetaRecord {
    let (now, rec_id) = next_meta_record_id();
    let mut data = BTreeMap::new();
    data.insert("source_key".to_owned(), Value::String(ctx.field.to_owned()));
    data.insert("source_index".to_owned(), Value::Number(matched.idx.into()));
    let source_ref = if ctx.field.eq_ignore_ascii_case("sources") {
        if let Some(explicit_id) = extract_item_id(matched.existing) {
            data.insert("item_id".to_owned(), Value::String(explicit_id));
        }
        extract_source_ref(matched.existing).or_else(|| Some(matched.key.to_owned()))
    } else {
        data.insert("item_id".to_owned(), Value::String(matched.key.to_owned()));
        None
    };
    for (k, v) in old_split_vals {
        data.insert(k.clone(), v.clone());
    }
    MetaRecord {
        id: rec_id,
        ts: now,
        author: ctx.actor.to_owned(),
        kind: MetaKind::Verification,
        target: format!("field:{}", ctx.field),
        quote: None,
        value_hash: Some(old_hash.to_owned()),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref,
        scope: None,
        verdict: Some("unconfirmed".to_owned()),
        resolved: false,
        supersedes: None,
        data,
        note: format!(
            "Preserved prior split check keys for {}[{}] after content edit (stale)",
            ctx.field, matched.key
        ),
    }
}

fn item_has_meta(ctx: &ListReconcileCtx<'_>, idx: usize, item: &Value) -> bool {
    ctx.items_of_records.contains(&idx) || item_has_own_meta(ctx, item)
}

/// `true` when the item has a check in the file, or a record names it by its own key.
fn item_has_own_meta(ctx: &ListReconcileCtx<'_>, item: &Value) -> bool {
    if !extract_in_file_split_keys(item, ctx.split_keys).is_empty() {
        return true;
    }
    if let Some(k) = extract_list_item_key(ctx.field, item) {
        if ctx.field_meta_keys.contains(&k) {
            return true;
        }
    }
    if let Some(id) = extract_item_id(item) {
        if ctx.field_meta_keys.contains(&id) {
            return true;
        }
    }
    false
}

/// The hashes a record of each of the `items` of `field` in the file may hold, as the readers take
/// them.
fn hashes_in_file(entry: &ParsedEntry, field: &str, items: &[Value]) -> Vec<Vec<String>> {
    let from_text = resolve_strict_jcs_field_value(entry, field).ok().flatten();
    item_value_hashes(field, items, from_text.as_ref())
}

/// The indexes of the `items` that a record in force is about, also when it names a source with an
/// `id:` only by its URL. A record whose item changed counts for every item with its key: a caller
/// may still hold the values it gave before the edit, and they must not be written back.
fn items_of_records(
    field: &str,
    items: &[Value],
    hashes: &[Vec<String>],
    records: &[MetaRecord],
) -> BTreeSet<usize> {
    let keys: Vec<ItemKeys> = items.iter().map(|it| ItemKeys::of(field, it)).collect();
    live_meta_records(records)
        .into_iter()
        .filter(|r| is_record_of_field(field, r))
        .flat_map(|r| {
            let has_hash = |i: usize| r.value_hash.as_ref().is_some_and(|h| hashes[i].contains(h));
            match find_record_item(field, r, &keys, has_hash) {
                RecordItem::Found(i) => vec![i],
                RecordItem::Changed(with_key) | RecordItem::Duplicates(with_key) => with_key,
                RecordItem::NoKey | RecordItem::Missing => Vec::new(),
            }
        })
        .collect()
}

pub(crate) fn effective_match_key(field: &str, item: &Value) -> Option<String> {
    if field.eq_ignore_ascii_case("sources") {
        extract_item_id(item).or_else(|| extract_list_item_key(field, item))
    } else {
        extract_list_item_key(field, item)
    }
}

fn extract_in_file_split_keys(
    item: &Value,
    split_keys: &BTreeSet<String>,
) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let Some(obj) = item.as_object() else {
        return out;
    };
    for sk in split_keys {
        if let Some(val) = obj.get(sk) {
            if !val.is_null() {
                out.insert(sk.clone(), val.clone());
            }
        }
    }
    out
}
