//! `--with-meta-fields` hydration for `exec_get` and `exec_query` (ADR-0055).

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use fes2_model::{
    rebuild_meta_fields, Capability, EntryHit, EntryId, EntryProjection, FesError,
    MetaRecordWithStatus, SkippedMetaLine,
};
use fes2_patch::{
    compute_stale_anchor_diff, evaluate_verification_with_superseded_layers, parse_entry_lenient,
};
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

fn mark_hash_truncated(hash: &mut String) {
    if !hash.is_empty() && !hash.starts_with("truncated:") {
        *hash = format!("truncated:{hash}");
    }
}

/// Prefixes non-empty `content_hash` and `body_hash` with `"truncated:"` whenever
/// `proj.body_truncated` is `true`, leaving `frontmatter_hash` real for disjoint
/// frontmatter-only CAS patches (`expect_frontmatter_hash`).
pub(crate) fn mark_projection_hashes_truncated(proj: &mut EntryProjection) {
    if proj.body_truncated {
        mark_hash_truncated(&mut proj.content_hash);
        mark_hash_truncated(&mut proj.body_hash);
    }
}

pub(crate) fn is_resolvable_challenge_record(rec: &fes2_model::MetaRecord) -> bool {
    use fes2_model::MetaKind;
    rec.kind == MetaKind::Challenge
        || (rec.kind == MetaKind::Sweep
            && rec.verdict.as_deref().is_some_and(|v| {
                matches!(
                    v.to_ascii_lowercase().as_str(),
                    "contradicts" | "falsifies" | "refutes"
                )
            }))
        || (matches!(rec.kind, MetaKind::Verification | MetaKind::Review)
            && rec
                .verdict
                .as_deref()
                .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "wrong" | "overstated")))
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
    let declared = handle
        .schema()
        .effective_meta_fields(Some(&proj.entry_type));
    if declared.is_empty() {
        proj.meta_fields = Some(BTreeMap::new());
        return Ok(());
    }
    let ledger = handle.read_meta_ledger(eid)?;
    if let Some(warn) = format_skipped_meta_warning(eid, &ledger.skipped_lines) {
        push_unique_warning(&mut proj.warnings, warn);
    }
    let records = ledger.active_records;
    let rebuilt = rebuild_meta_fields(&proj.fields, &records, &declared);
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
        if rec.resolved
            || fes2_index::epistemic::is_promoting_verification_with_kbs(
                rec,
                policy,
                Some(known_kbs),
            )
        {
            if let Some(old_id) = &rec.supersedes {
                superseded_by.insert(old_id.clone(), rec.id.clone());
            }
        }
    }
    let mut latest_promoting_by_anchor: std::collections::HashMap<
        (String, Option<String>, Option<String>),
        String,
    > = std::collections::HashMap::new();
    for rec in &recs {
        if rec.resolved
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
        let key = fes2_index::epistemic::verification_anchor_key(rec);
        if let Some(prev_id) = latest_promoting_by_anchor.insert(key, rec.id.clone()) {
            superseded_by
                .entry(prev_id)
                .or_insert_with(|| rec.id.clone());
        }
    }
    let superseded_layers = crate::ops_artifact_store::load_kb_superseded_layers(handle)?;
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
