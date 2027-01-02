//! `fes claims <id>`: lists an entry's claims with the verification state of each.
//!
//! Joins the frontmatter `claims[]` items with their active verification records in `.kb/meta/`,
//! falling back to keys written inline in the claim. Results can be filtered by outcome, read
//! status and claim type.

use crate::authz::ScopedLibrary;
use crate::migrate::records::object_timestamp;
use crate::read::locate_entry;
use crate::read::meta::format_skipped_meta_warning;
use fes2_index::epistemic::is_migrated_meta_record;
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    extract_item_id, extract_record_item_key, is_internal_meta_record, item_value_hashes,
    Capability, ClaimItem, ClaimVerificationState, ClaimsOutcome, ClaimsRequest, EntryId, FesError,
    MetaKind, MetaRecord,
};
use fes2_patch::{parse_entry_lenient, resolve_strict_jcs_field_value};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub fn exec_claims(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &ClaimsRequest,
) -> Result<ClaimsOutcome, FesError> {
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Read)?;
    let raw = handle.read_entry_raw(&rel_path)?;
    let parsed = parse_entry_lenient(&raw, &clean_id)?;
    let eid = EntryId::parse_lenient(&clean_id)?;

    let mut warnings: Vec<String> = handle
        .schema()
        .unsupported_meta_format_warning(handle.name())
        .into_iter()
        .collect();

    let records_by_item = if handle.schema().has_unsupported_meta_format() {
        BTreeMap::new()
    } else {
        let ledger = handle.read_meta_ledger(&eid)?;
        if let Some(warn) = format_skipped_meta_warning(&eid, &ledger.skipped_lines) {
            warnings.push(warn);
        }
        group_active_claim_meta_records(&ledger.active_records)
    };

    let raw_items = match parsed.fields.get("claims") {
        Some(Value::Array(items)) => items.as_slice(),
        None | Some(Value::Null) => &[],
        Some(_) => {
            warnings.push(
                "frontmatter 'claims' field is not a list; ignoring non-list value".to_owned(),
            );
            &[]
        }
    };
    let duplicate_ids = collect_duplicate_claim_ids(raw_items, &mut warnings);
    let total_claims = raw_items.len();

    let from_text = resolve_strict_jcs_field_value(&parsed, "claims")
        .ok()
        .flatten();
    let hashes = item_value_hashes("claims", raw_items, from_text.as_ref());

    let mut claims = Vec::with_capacity(total_claims);
    for (index_pos, (item, hashes)) in raw_items.iter().zip(&hashes).enumerate() {
        let claim_item =
            build_claim_item((index_pos, item), hashes, &records_by_item, &duplicate_ids);
        if matches_filters(&claim_item, req) {
            claims.push(claim_item);
        }
    }

    let scope = scoped.read_scope();
    let epistemic = compute_epistemic_summary(index, handle.name(), &clean_id, &scope)?;
    let matched_claims = claims.len();

    Ok(ClaimsOutcome {
        library: scoped.library_name().to_owned(),
        entry_ref: format!("{}:{clean_id}", handle.name()),
        kb: handle.name().to_owned(),
        id: clean_id,
        total_claims,
        matched_claims,
        claims,
        epistemic,
        warnings,
    })
}

fn collect_duplicate_claim_ids(items: &[Value], warnings: &mut Vec<String>) -> BTreeSet<String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for item in items {
        if let Some(cid) = extract_item_id(item) {
            *counts.entry(cid).or_insert(0) += 1;
        }
    }
    let mut dupes = BTreeSet::new();
    for (cid, count) in counts {
        if count > 1 {
            warnings.push(format!(
                "ambiguous duplicate claim id '{cid}' in 'claims'; skipping .kb/meta/ join for duplicate items"
            ));
            dupes.insert(cid);
        }
    }
    dupes
}

fn record_source_key(rec: &MetaRecord) -> Option<&str> {
    if let Some(sk) = rec.data.get("source_key").and_then(Value::as_str) {
        return Some(sk);
    }
    rec.target.strip_prefix("field:")
}

fn group_active_claim_meta_records(active: &[MetaRecord]) -> BTreeMap<String, Vec<MetaRecord>> {
    let superseded: BTreeSet<&str> = active
        .iter()
        .filter_map(|r| r.supersedes.as_deref())
        .collect();
    let mut by_item: BTreeMap<String, Vec<MetaRecord>> = BTreeMap::new();
    for rec in active {
        if is_internal_meta_record(rec) || superseded.contains(rec.id.as_str()) {
            continue;
        }
        if record_source_key(rec) != Some("claims") {
            continue;
        }
        if let Some(item_key) = extract_record_item_key("claims", rec) {
            by_item.entry(item_key).or_default().push(rec.clone());
        }
    }
    by_item
}

fn value_as_string(val: &Value) -> Option<String> {
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

fn build_claim_item(
    (index, item): (usize, &Value),
    current_hashes: &[String],
    records_by_item: &BTreeMap<String, Vec<MetaRecord>>,
    duplicate_ids: &BTreeSet<String>,
) -> ClaimItem {
    let item_id = extract_item_id(item);
    let obj = item.as_object();
    let claim_type = obj.and_then(|o| o.get("type")).and_then(value_as_string);

    let mut state = match item_id.as_deref() {
        Some(k) if !duplicate_ids.contains(k) => records_by_item
            .get(k)
            .map(|recs| resolve_claim_meta_state(recs, current_hashes))
            .unwrap_or_default(),
        _ => ClaimVerificationState::default(),
    };

    if let Some(map) = obj {
        if state.outcome.is_none() {
            state.outcome = map.get("outcome").and_then(value_as_string);
        }
        if state.read.is_none() {
            state.read = map.get("read").and_then(value_as_string);
        }
        if state.checked.is_none() {
            state.checked = map.get("checked").and_then(value_as_string);
        }
        if state.verifier.is_none() {
            state.verifier = map.get("verified_by").and_then(value_as_string);
        }
        if state.found_by.is_none() {
            state.found_by = map.get("found_by").and_then(value_as_string);
        }
    }

    // A moved record gives no check time, but the item it came from may.
    if state.record_id.is_some() && state.verified_at.is_none() {
        state.verified_at = obj.and_then(|o| object_timestamp(o, &["verified_at", "reviewed_at"]));
    }

    ClaimItem {
        index,
        id: item_id,
        claim_type,
        claim: item.clone(),
        verification: state,
    }
}

/// Resolves active `.kb/meta/` records for one claim item by partitioning fresh vs stale
/// records so a stale `outcome`/`verifier` from an outdated `value_hash` never bleeds into
/// `stale: false` when followed by a non-outcome or unhashed record (e.g. `read` or `Comment`).
fn resolve_claim_meta_state(
    recs: &[MetaRecord],
    current_hashes: &[String],
) -> ClaimVerificationState {
    let mut fresh_recs = Vec::new();
    let mut stale_recs = Vec::new();
    for rec in recs {
        let is_stale = rec
            .value_hash
            .as_ref()
            .is_some_and(|vh| !current_hashes.contains(vh));
        if is_stale {
            stale_recs.push(rec);
        } else {
            fresh_recs.push(rec);
        }
    }

    let mut fresh_state = ClaimVerificationState::default();
    for rec in &fresh_recs {
        apply_meta_record_fields(rec, &mut fresh_state);
    }

    if stale_recs.is_empty() || fresh_state.outcome.is_some() {
        return fresh_state;
    }

    let mut stale_state = ClaimVerificationState::default();
    for rec in &stale_recs {
        apply_meta_record_fields(rec, &mut stale_state);
    }
    let has_stale_verification = stale_state.outcome.is_some()
        || stale_recs
            .iter()
            .any(|r| r.kind == MetaKind::Verification && !r.resolved);

    if !has_stale_verification && fresh_state.record_id.is_some() {
        return fresh_state;
    }

    // `verified_at` is the time of the record that `record_id` names.
    let verified_at = if stale_state.record_id.is_some() {
        stale_state.verified_at
    } else {
        fresh_state.verified_at
    };
    ClaimVerificationState {
        outcome: stale_state.outcome,
        read: fresh_state.read.or(stale_state.read),
        checked: fresh_state.checked.or(stale_state.checked),
        verifier: stale_state.verifier.or(fresh_state.verifier),
        found_by: fresh_state.found_by.or(stale_state.found_by),
        stale: true,
        record_id: stale_state.record_id.or(fresh_state.record_id),
        verified_at,
        source_ref: stale_state.source_ref.or(fresh_state.source_ref),
        note: stale_state.note.or(fresh_state.note),
    }
}

fn apply_meta_record_fields(rec: &MetaRecord, state: &mut ClaimVerificationState) {
    let migrated = is_migrated_meta_record(rec);
    let allow_verif_fallback = !migrated && rec.kind == MetaKind::Verification && !rec.resolved;

    let outcome_opt = rec
        .data
        .get("outcome")
        .and_then(value_as_string)
        .or_else(|| {
            allow_verif_fallback
                .then(|| {
                    rec.verdict
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                })
                .flatten()
        });
    let read_opt = rec.data.get("read").and_then(value_as_string);
    let checked_opt = rec.data.get("checked").and_then(value_as_string);
    let verifier_opt = rec
        .data
        .get("verified_by")
        .and_then(value_as_string)
        .or_else(|| {
            allow_verif_fallback
                .then(|| {
                    let trimmed = rec.author.trim();
                    (!trimmed.is_empty()).then(|| trimmed.to_owned())
                })
                .flatten()
        });
    let found_by_opt = rec.data.get("found_by").and_then(value_as_string);

    let sets_any = outcome_opt.is_some()
        || read_opt.is_some()
        || checked_opt.is_some()
        || verifier_opt.is_some()
        || found_by_opt.is_some()
        || allow_verif_fallback;
    if !sets_any {
        return;
    }

    state.record_id = Some(rec.id.clone());
    // The time of a move is not the time of a check.
    state.verified_at = (!migrated).then_some(rec.ts);
    if let Some(out) = outcome_opt {
        state.outcome = Some(out);
    }
    if let Some(read) = read_opt {
        state.read = Some(read);
    }
    if let Some(checked) = checked_opt {
        state.checked = Some(checked);
    }
    if let Some(verifier) = verifier_opt {
        state.verifier = Some(verifier);
    }
    if let Some(found_by) = found_by_opt {
        state.found_by = Some(found_by);
    }
    if let Some(sref) = rec
        .source_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        state.source_ref = Some(sref.to_owned());
    }
    let note_trimmed = rec.note.trim();
    if !note_trimmed.is_empty() {
        state.note = Some(note_trimmed.to_owned());
    }
}

fn matches_filters(item: &ClaimItem, req: &ClaimsRequest) -> bool {
    if let Some(outcome_filter) = req.outcome.as_deref() {
        let f = outcome_filter.trim().to_ascii_lowercase();
        let matched = if f == "stale" {
            item.verification.stale
                || item
                    .verification
                    .outcome
                    .as_deref()
                    .is_some_and(|o| o.eq_ignore_ascii_case("stale"))
        } else if matches!(f.as_str(), "unverified" | "unchecked" | "none" | "unset") {
            item.verification.outcome.is_none()
                || (!item.verification.stale
                    && item
                        .verification
                        .outcome
                        .as_deref()
                        .is_some_and(|o| o.eq_ignore_ascii_case(&f)))
        } else {
            !item.verification.stale
                && item
                    .verification
                    .outcome
                    .as_deref()
                    .is_some_and(|o| o.eq_ignore_ascii_case(&f))
        };
        if !matched {
            return false;
        }
    }
    if let Some(read_filter) = req.read.as_deref() {
        let f = read_filter.trim().to_ascii_lowercase();
        let matched = if matches!(f.as_str(), "unread" | "none" | "unset") {
            item.verification.read.is_none()
                || item
                    .verification
                    .read
                    .as_deref()
                    .is_some_and(|r| r.eq_ignore_ascii_case(&f))
        } else {
            item.verification
                .read
                .as_deref()
                .is_some_and(|r| r.eq_ignore_ascii_case(&f))
        };
        if !matched {
            return false;
        }
    }
    if let Some(type_filter) = req.claim_type.as_deref() {
        let f = type_filter.trim();
        if !item
            .claim_type
            .as_deref()
            .is_some_and(|t| t.eq_ignore_ascii_case(f))
        {
            return false;
        }
    }
    true
}
