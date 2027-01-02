//! `--with-meta-fields` for `get` and `query`: rebuilds the fields stored in `.kb/meta/` ledgers
//! and returns them in `meta_fields`, apart from the frontmatter `fields`. See ADR-0055.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use fes2_index::epistemic::settled_by_checks_of_each_item;
use fes2_model::{
    rebuild_kb_meta_with_text, rebuild_meta_fields, records_retired_by_inline, Capability,
    EntryHit, EntryId, EntryProjection, EntryText, FesError, KbMetaView, MetaFieldDecl, MetaRecord,
    MetaRecordWithStatus, SkippedMetaLine,
};
use fes2_patch::{
    compute_blake3_hex, compute_stale_anchor_diff, evaluate_verification_with_superseded_layers,
    parse_entry_lenient, resolve_strict_jcs_field_value, ItemAnchors, ParsedEntry,
};
use std::cell::RefCell;
use std::collections::BTreeMap;

pub(crate) fn truncate_body_lines(
    full_body: &str,
    max_body_lines: Option<usize>,
) -> (String, bool) {
    let Some(max_l) = max_body_lines else {
        return (full_body.to_owned(), false);
    };
    let all_lines: Vec<&str> = full_body.lines().collect();
    if all_lines.len() > max_l {
        (all_lines[..max_l].join("\n"), true)
    } else {
        (full_body.to_owned(), false)
    }
}

pub(crate) fn format_skipped_meta_warning(
    eid: &EntryId,
    skipped: &[SkippedMetaLine],
) -> Option<String> {
    let first = skipped.first()?;
    Some(format!(
        ".kb/meta/{}: skipped {} malformed line(s) (first at line {}: {})",
        eid.encoded_meta_filename(),
        skipped.len(),
        first.line_number,
        first.error
    ))
}

fn push_unique_warning(warnings: &mut Vec<String>, warn: String) {
    if !warnings.contains(&warn) {
        warnings.push(warn);
    }
}

/// Reads the file `proj` was made from. Gives `None` when it cannot be read or has changed since,
/// as it can have after a read from the index.
fn read_projected_file(handle: &KbHandle, proj: &EntryProjection) -> Option<ParsedEntry> {
    let hash = proj.content_hash.as_str();
    let hash = hash.strip_prefix("truncated:").unwrap_or(hash);
    let raw = handle.read_entry_raw(&proj.path).ok()?;
    if compute_blake3_hex(raw.as_bytes()) != hash {
        return None;
    }
    parse_entry_lenient(&raw, &proj.id).ok()
}

fn build_kb_meta(
    handle: &KbHandle,
    proj: &EntryProjection,
    records: &[MetaRecord],
    declared: &[MetaFieldDecl],
) -> KbMetaView {
    let parsed = read_projected_file(handle, proj);
    // Each lookup parses the frontmatter, and many records can be about one field.
    let seen: RefCell<BTreeMap<String, Option<serde_json::Value>>> = RefCell::default();
    let hashed_value = |field: &str| {
        let parsed = parsed.as_ref()?;
        seen.borrow_mut()
            .entry(field.to_owned())
            .or_insert_with(|| resolve_strict_jcs_field_value(parsed, field).ok().flatten())
            .clone()
    };
    let text = parsed.as_ref().map(|p| EntryText {
        raw: &p.raw,
        hashed_value: &hashed_value,
    });
    rebuild_kb_meta_with_text(&proj.fields, &proj.body, records, declared, text)
}

/// Populates `EntryProjection.meta_fields` (and stale/orphan diagnostics + warnings)
/// when `GetRequest.with_meta_fields` is true. Never mixes rebuilt values into `fields`.
pub(crate) fn hydrate_entry_meta_fields(
    handle: &KbHandle,
    eid: &EntryId,
    proj: &mut EntryProjection,
) -> Result<(), FesError> {
    if handle.schema().has_unsupported_meta_format() {
        proj.meta_fields = Some(BTreeMap::new());
        return Ok(());
    }
    for r in &handle.schema().refused_meta_fields {
        push_unique_warning(
            &mut proj.warnings,
            format!(
                "refused meta_fields declaration '{}' in {}: {} (ignored)",
                r.declaration, r.scope, r.reason
            ),
        );
    }
    let declared = handle
        .schema()
        .effective_meta_fields(Some(&proj.entry_type));
    let ledger = handle.read_meta_ledger(eid)?;
    if declared.is_empty() && ledger.active_records.is_empty() {
        proj.meta_fields = Some(BTreeMap::new());
        return Ok(());
    }
    if let Some(warn) = format_skipped_meta_warning(eid, &ledger.skipped_lines) {
        push_unique_warning(&mut proj.warnings, warn);
    }
    let records = ledger.active_records;
    let rebuilt = rebuild_meta_fields(&proj.fields, &records, &declared);
    let kb_meta = build_kb_meta(handle, proj, &records, &declared);
    for st in &rebuilt.stale_records {
        proj.warnings.push(format!(
            "stale meta record '{}' for '{}': {}",
            st.record_id, st.field, st.reason
        ));
    }
    for orph in &rebuilt.orphaned_records {
        proj.warnings.push(format!(
            "orphaned meta record '{}' for '{}': {}",
            orph.record_id, orph.field, orph.reason
        ));
    }
    proj.meta_fields = Some(rebuilt.fields);
    proj.kb_meta = Some(kb_meta);
    proj.meta_field_stale = rebuilt.stale_records;
    proj.meta_field_orphaned = rebuilt.orphaned_records;
    Ok(())
}

/// Hydrates `EntryProjection.meta_fields` for `--from-index --with-meta-fields` using indexed
/// `.kb/meta/` records (and schema `meta_fields` when the KB handle is readable).
pub(crate) fn hydrate_indexed_entry_meta_fields(
    scoped: &ScopedLibrary<'_>,
    index: &fes2_index::SqliteIndex,
    proj: &mut EntryProjection,
) -> Result<(), FesError> {
    let Ok(handle) = scoped.resolve_kb_for(Some(&proj.kb), Capability::Read) else {
        proj.warnings.push(format!(
            "meta_fields unavailable under --from-index: KB '{}' schema is unreadable on disk",
            proj.kb
        ));
        proj.meta_fields = Some(BTreeMap::new());
        return Ok(());
    };
    if handle.schema().has_unsupported_meta_format() {
        proj.meta_fields = Some(BTreeMap::new());
        return Ok(());
    }
    let declared = handle
        .schema()
        .effective_meta_fields(Some(&proj.entry_type));
    if declared.is_empty() {
        proj.meta_fields = Some(BTreeMap::new());
        return Ok(());
    }
    let records = index.list_meta_records_for_entry(&proj.kb, &proj.id)?;
    let rebuilt = rebuild_meta_fields(&proj.fields, &records, &declared);
    let kb_meta = build_kb_meta(handle, proj, &records, &declared);
    for st in &rebuilt.stale_records {
        proj.warnings.push(format!(
            "stale meta record '{}' for '{}': {}",
            st.record_id, st.field, st.reason
        ));
    }
    for orph in &rebuilt.orphaned_records {
        proj.warnings.push(format!(
            "orphaned meta record '{}' for '{}': {}",
            orph.record_id, orph.field, orph.reason
        ));
    }
    proj.meta_fields = Some(rebuilt.fields);
    proj.kb_meta = Some(kb_meta);
    proj.meta_field_stale = rebuilt.stale_records;
    proj.meta_field_orphaned = rebuilt.orphaned_records;
    Ok(())
}

/// Bulk `--with-meta-fields` hydration for `exec_query` hits (for state scripts scanning a KB).
pub(crate) fn hydrate_query_hits_meta_fields(
    scoped: &ScopedLibrary<'_>,
    hits: &mut [EntryHit],
) -> Result<(), FesError> {
    for hit in hits.iter_mut() {
        let Ok(handle) = scoped.resolve_kb_for(Some(&hit.kb), Capability::Read) else {
            hit.meta_fields = Some(BTreeMap::new());
            continue;
        };
        if handle.schema().has_unsupported_meta_format() {
            hit.meta_fields = Some(BTreeMap::new());
            continue;
        }
        let declared = handle.schema().effective_meta_fields(Some(&hit.entry_type));
        if declared.is_empty() {
            hit.meta_fields = Some(BTreeMap::new());
            continue;
        }
        let Ok(eid) = EntryId::parse_lenient(&hit.id) else {
            hit.meta_fields = Some(BTreeMap::new());
            continue;
        };
        let fm_fields = match handle.read_entry_raw(&hit.path) {
            Ok(raw) => match parse_entry_lenient(&raw, &hit.id) {
                Ok(parsed) => parsed.fields,
                Err(_) => hit.fields.clone(),
            },
            Err(_) => hit.fields.clone(),
        };
        let records = handle.read_active_meta_records(&eid)?;
        let rebuilt = rebuild_meta_fields(&fm_fields, &records, &declared);
        hit.meta_fields = Some(rebuilt.fields);
    }
    Ok(())
}

pub(crate) fn read_meta_with_status(
    handle: &KbHandle,
    eid: &EntryId,
    parsed: &fes2_patch::ParsedEntry,
    known_kbs: &[String],
) -> Result<Vec<MetaRecordWithStatus>, FesError> {
    Ok(read_meta_with_status_and_warnings(handle, eid, parsed, known_kbs)?.0)
}

pub(crate) fn read_meta_with_status_and_warnings(
    handle: &KbHandle,
    eid: &EntryId,
    parsed: &fes2_patch::ParsedEntry,
    known_kbs: &[String],
) -> Result<(Vec<MetaRecordWithStatus>, Vec<String>), FesError> {
    let ledger = handle.read_meta_ledger(eid)?;
    if ledger.all_records.is_empty() && ledger.skipped_lines.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let warnings = format_skipped_meta_warning(eid, &ledger.skipped_lines)
        .into_iter()
        .collect();
    let recs = ledger.active_records;
    let mut superseded_by: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let policy = &handle.schema().epistemic;
    for rec in &recs {
        if fes2_index::epistemic::retires_superseded_record(rec, policy, Some(known_kbs)) {
            if let Some(old_id) = &rec.supersedes {
                superseded_by.insert(old_id.clone(), rec.id.clone());
            }
        }
    }
    let inlined = records_retired_by_inline(&recs);
    let items = ItemAnchors::new(parsed);
    let mut latest_promoting_by_anchor = std::collections::HashMap::new();
    for (idx, rec) in recs.iter().enumerate() {
        if rec.resolved
            || inlined.contains_key(&idx)
            || !fes2_index::epistemic::is_promoting_verification_with_kbs(
                rec,
                policy,
                Some(known_kbs),
            )
            || superseded_by.contains_key(&rec.id)
            || fes2_index::epistemic::is_migrated_meta_record(rec)
        {
            continue;
        }
        let key = fes2_index::epistemic::verification_anchor(rec, &items);
        if let Some(prev) = latest_promoting_by_anchor.insert(key, idx) {
            superseded_by
                .entry(recs[prev].id.clone())
                .or_insert_with(|| rec.id.clone());
        }
    }
    let active = latest_promoting_by_anchor.into_values().collect();
    for (idx, by) in settled_by_checks_of_each_item(&recs, &active, &items) {
        superseded_by
            .entry(recs[idx].id.clone())
            .or_insert_with(|| recs[by].id.clone());
    }
    for (idx, marker_id) in inlined {
        superseded_by
            .entry(recs[idx].id.clone())
            .or_insert_with(|| marker_id.to_owned());
    }
    let superseded_layers = crate::artifact::store::load_kb_superseded_layers(handle)?;
    let records_with_status = recs
        .into_iter()
        .map(|record| {
            let verification_status = (record.kind == fes2_model::MetaKind::Verification)
                .then(|| {
                    superseded_by.get(&record.id).map_or_else(
                        || {
                            evaluate_verification_with_superseded_layers(
                                parsed,
                                &record,
                                Some(&superseded_layers),
                            )
                        },
                        |by| {
                            Some(fes2_model::VerificationStatus::Superseded {
                                superseded_by: by.clone(),
                            })
                        },
                    )
                })
                .flatten();
            let stale_diff = verification_status
                .as_ref()
                .and_then(|st| compute_stale_anchor_diff(parsed, &record, st));
            MetaRecordWithStatus {
                record,
                verification_status,
                stale_diff,
            }
        })
        .collect();
    Ok((records_with_status, warnings))
}
