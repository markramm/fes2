//! Standalone entry claims inspection (`Request::Claims` / `fes claims <id>`).
//!
//! Joins frontmatter `claims[]` entries with their active `.kb/meta/` verification state
//! (and falls back to inline claim keys when not split out), supporting filtering by
//! outcome, read status, and claim type.

use crate::authz::ScopedLibrary;
use crate::ops_read::locate_entry;
use crate::ops_read_meta::format_skipped_meta_warning;
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    compute_item_value_hash, extract_item_id, extract_record_item_key, is_internal_meta_record,
    Capability, ClaimItem, ClaimVerificationState, ClaimsOutcome, ClaimsRequest, EntryId, FesError,
    MetaRecord,
};
use fes2_patch::parse_entry_lenient;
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
        _ => &[],
    };
    let total_claims = raw_items.len();

    let mut claims = Vec::with_capacity(total_claims);
    for (index_pos, item) in raw_items.iter().enumerate() {
        let claim_item = build_claim_item(index_pos, item, &records_by_item);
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
    index: usize,
    item: &Value,
    records_by_item: &BTreeMap<String, Vec<MetaRecord>>,
) -> ClaimItem {
    let item_id = extract_item_id(item);
    let obj = item.as_object();
    let claim_type = obj.and_then(|o| o.get("type")).and_then(value_as_string);
    let current_hash = compute_item_value_hash("claims", item).ok();

    let mut state = ClaimVerificationState::default();
    if let Some(recs) = item_id.as_deref().and_then(|k| records_by_item.get(k)) {
        for rec in recs {
            apply_meta_record_to_state(rec, current_hash.as_deref(), &mut state);
        }
    }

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

    ClaimItem {
        index,
        id: item_id,
        claim_type,
        claim: item.clone(),
        verification: state,
    }
}

fn apply_meta_record_to_state(
    rec: &MetaRecord,
    current_hash: Option<&str>,
    state: &mut ClaimVerificationState,
) {
    let is_stale = rec
        .value_hash
        .as_deref()
        .is_some_and(|vh| current_hash != Some(vh));
    state.record_id = Some(rec.id.clone());
    state.verified_at = Some(rec.ts);
    state.stale = is_stale;

    if let Some(out) = rec
        .data
        .get("outcome")
        .and_then(value_as_string)
        .or_else(|| {
            rec.verdict
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
    {
        state.outcome = Some(out);
    }
    if let Some(read) = rec.data.get("read").and_then(value_as_string) {
        state.read = Some(read);
    }
    if let Some(checked) = rec.data.get("checked").and_then(value_as_string) {
        state.checked = Some(checked);
    }
    if let Some(verifier) = rec
        .data
        .get("verified_by")
        .and_then(value_as_string)
        .or_else(|| {
            let trimmed = rec.author.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        })
    {
        state.verifier = Some(verifier);
    }
    if let Some(found_by) = rec.data.get("found_by").and_then(value_as_string) {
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
                || item
                    .verification
                    .outcome
                    .as_deref()
                    .is_some_and(|o| o.eq_ignore_ascii_case(&f))
        } else {
            item.verification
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
