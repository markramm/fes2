//! Appends to and reads the `.kb/meta/*.jsonl` ledgers: verifications, comments, resolutions and stale diffs.

pub(crate) mod file_fields;
pub(crate) mod inline;
pub(crate) mod inline_ledger;
pub(crate) mod proviso;
pub(crate) mod proviso_common;
pub(crate) mod proviso_sweep;

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::read::locate_entry;
use crate::read::meta::{read_meta_with_status, read_meta_with_status_and_warnings};
use crate::write::lock::{acquire_locked_entry_target, LockedEntryTarget};
use chrono::Utc;
use fes2_index::epistemic::{
    entry_level_supersede_key, is_migrated_meta_record, normalize_anchor_quote,
};
use fes2_index::{compute_epistemic_summary, SqliteIndex};
use fes2_model::{
    records_retired_by_inline, Capability, EntryId, ErrorCode, FesError, MetaAnchorTarget,
    MetaAppendRequest, MetaKind, MetaOutcome, MetaRecord, MetaResolveRequest, MetaStaleDiffOutcome,
    MetaStaleDiffRequest, StaleDiffRecord,
};
use fes2_patch::anchor::compute_target_hash_with_data;
use fes2_patch::{
    encode_meta_jsonl_line, extract_target_excerpt, parse_entry_lenient, ParsedEntry,
};
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicU64, Ordering};

static META_REC_SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) fn next_meta_record_id() -> (chrono::DateTime<Utc>, String) {
    let now = Utc::now();
    let seq = META_REC_SEQ.fetch_add(1, Ordering::Relaxed);
    let rec_id = format!("m-{}-{seq}", now.timestamp_millis());
    (now, rec_id)
}

fn is_resolvable_challenge_record(rec: &MetaRecord) -> bool {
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

pub(crate) fn require_supported_meta_format_for_write(handle: &KbHandle) -> Result<(), FesError> {
    if let Some(msg) = handle
        .schema()
        .unsupported_meta_format_warning(handle.name())
    {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("cannot write .kb/meta/: {msg}"),
        ));
    }
    Ok(())
}

pub(crate) fn append_meta_record_line(
    handle: &KbHandle,
    eid: &EntryId,
    record: &MetaRecord,
) -> Result<(), FesError> {
    let mut line = encode_meta_jsonl_line(record)?;
    let mut f = crate::write::paths::open_meta_file_for_append_safe(handle, eid)?;
    if f.seek(SeekFrom::End(-1)).is_ok() {
        let mut last = [0u8; 1];
        if f.read_exact(&mut last).is_ok() && last[0] != b'\n' {
            line.insert(0, '\n');
        }
    }
    f.write_all(line.as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    drop(f);
    crate::files::atomic::sync_dir(&handle.root_dir().join(".kb").join("meta"))?;
    Ok(())
}

pub fn exec_meta_append(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &MetaAppendRequest,
) -> Result<MetaOutcome, FesError> {
    let LockedEntryTarget {
        handle,
        guard: _guard,
        clean_id,
        rel_path,
    } = acquire_locked_entry_target(
        scoped,
        index,
        req.kb.as_deref(),
        &req.id,
        Capability::MetaAppend,
    )?;
    require_supported_meta_format_for_write(handle)?;
    let verdict = validate_meta_append_policy(scoped, handle, req)?;
    let raw = handle.read_entry_raw(&rel_path)?;
    let parsed = parse_entry_lenient(&raw, &clean_id)?;
    let eid = EntryId::parse_lenient(&clean_id)?;

    let parsed_target = MetaAnchorTarget::parse(&req.target)?;
    let value_hash = resolve_anchor_value_hash(
        &parsed,
        &parsed_target,
        req.kind,
        req.quote.as_deref(),
        &req.data,
    )?;
    let (anchored_excerpt, anchored_excerpt_truncated) = if req.kind == MetaKind::Verification {
        let (excerpt, truncated) =
            extract_target_excerpt(&parsed, &parsed_target, req.quote.as_deref())?;
        (Some(excerpt), truncated)
    } else {
        (None, false)
    };

    let actor = if req.author.trim().is_empty() {
        scoped.principal().actor.clone()
    } else {
        req.author.clone()
    };
    let known_kbs = scoped.all_library_kb_names();
    let target_compact = parsed_target.to_compact_string();
    let supersedes = find_superseded_verification_id(
        handle,
        &eid,
        req,
        &SupersedeLookup {
            target_compact: &target_compact,
            value_hash: value_hash.as_deref(),
            known_kbs: &known_kbs,
        },
    )?;
    let (now, rec_id) = next_meta_record_id();
    let record = MetaRecord {
        id: rec_id,
        ts: now,
        author: actor,
        kind: req.kind,
        target: target_compact,
        quote: req.quote.clone(),
        value_hash,
        anchored_excerpt,
        anchored_excerpt_truncated,
        source_ref: req.source_ref.clone(),
        scope: req.scope.clone(),
        verdict,
        resolved: req.resolved,
        supersedes,
        data: req.data.clone(),
        note: req.note.clone(),
    };
    append_meta_record_line(handle, &eid, &record)?;

    index.sync_kb(&handle.as_disk_source())?;
    let (all_records, warnings) =
        read_meta_with_status_and_warnings(handle, &eid, &parsed, &known_kbs)?;
    let scope = scoped.read_scope();
    let epistemic = compute_epistemic_summary(index, handle.name(), &clean_id, &scope)?;

    Ok(MetaOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        records: all_records,
        epistemic,
        warnings,
    })
}

pub fn exec_meta_resolve(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &MetaResolveRequest,
) -> Result<MetaOutcome, FesError> {
    let LockedEntryTarget {
        handle,
        guard: _guard,
        clean_id,
        rel_path,
    } = acquire_locked_entry_target(
        scoped,
        index,
        req.kb.as_deref(),
        &req.id,
        Capability::TransitionApprove,
    )?;
    require_supported_meta_format_for_write(handle)?;
    let raw = handle.read_entry_raw(&rel_path)?;
    let parsed = parse_entry_lenient(&raw, &clean_id)?;
    let eid = EntryId::parse_lenient(&clean_id)?;
    let known_kbs = scoped.all_library_kb_names();
    let existing = read_meta_with_status(handle, &eid, &parsed, &known_kbs)?;

    let target_rec = existing
        .iter()
        .map(|w| &w.record)
        .find(|r| r.id == req.challenge_id)
        .ok_or_else(|| {
            FesError::new(
                ErrorCode::NotFound,
                format!(
                    "meta record '{}' not found on '{clean_id}'",
                    req.challenge_id
                ),
            )
        })?;
    if !is_resolvable_challenge_record(target_rec) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "meta record '{}' ({}) is not an open challenge or contradicting sweep",
                req.challenge_id,
                target_rec.kind.as_str()
            ),
        ));
    }
    let already_resolved = target_rec.resolved
        || existing.iter().any(|w| {
            w.record.resolved && w.record.supersedes.as_deref() == Some(&req.challenge_id)
        });
    if already_resolved {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("meta record '{}' is already resolved", req.challenge_id),
        ));
    }

    let actor = if req.author.trim().is_empty() {
        scoped.principal().actor.clone()
    } else {
        req.author.clone()
    };
    let (now, rec_id) = next_meta_record_id();
    let resolution = MetaRecord {
        id: rec_id,
        ts: now,
        author: actor,
        kind: MetaKind::Comment,
        target: target_rec.target.clone(),
        quote: None,
        value_hash: None,
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: None,
        scope: None,
        verdict: Some("resolved".to_owned()),
        resolved: true,
        supersedes: Some(req.challenge_id.clone()),
        data: std::collections::BTreeMap::new(),
        note: req.note.clone(),
    };
    append_meta_record_line(handle, &eid, &resolution)?;

    index.sync_kb(&handle.as_disk_source())?;
    let (all_records, warnings) =
        read_meta_with_status_and_warnings(handle, &eid, &parsed, &known_kbs)?;
    let scope = scoped.read_scope();
    let epistemic = compute_epistemic_summary(index, handle.name(), &clean_id, &scope)?;

    Ok(MetaOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        records: all_records,
        epistemic,
        warnings,
    })
}

/// Computes structured prior-vs-current anchor diffs for stale verification records on an entry.
pub fn exec_meta_stale_diff(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &MetaStaleDiffRequest,
) -> Result<MetaStaleDiffOutcome, FesError> {
    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Read)?;
    let raw = handle.read_entry_raw(&rel_path)?;
    let parsed = parse_entry_lenient(&raw, &clean_id)?;
    let eid = EntryId::parse_lenient(&clean_id)?;
    let known_kbs = scoped.all_library_kb_names();
    let all_records = read_meta_with_status(handle, &eid, &parsed, &known_kbs)?;

    let filter_id = req
        .record_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(rid) = filter_id {
        if !all_records.iter().any(|item| item.record.id == rid) {
            return Err(FesError::new(
                ErrorCode::NotFound,
                format!("meta record '{rid}' not found on '{clean_id}'"),
            ));
        }
    }

    let diffs: Vec<StaleDiffRecord> = all_records
        .into_iter()
        .filter(|item| filter_id.is_none_or(|rid| item.record.id == rid))
        .filter_map(|item| {
            let diff = item.stale_diff?;
            Some(StaleDiffRecord {
                record_id: item.record.id,
                author: item.record.author,
                ts: item.record.ts,
                target: item.record.target,
                source_ref: item.record.source_ref,
                note: item.record.note,
                diff,
            })
        })
        .collect();
    let scope = scoped.read_scope();
    let epistemic = compute_epistemic_summary(index, handle.name(), &clean_id, &scope)?;
    Ok(MetaStaleDiffOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id: clean_id,
        stale_count: diffs.len(),
        diffs,
        epistemic,
    })
}

fn resolve_anchor_value_hash(
    parsed: &ParsedEntry,
    parsed_target: &MetaAnchorTarget,
    kind: MetaKind,
    quote: Option<&str>,
    data: &std::collections::BTreeMap<String, serde_json::Value>,
) -> Result<Option<String>, FesError> {
    let hash = || compute_target_hash_with_data(parsed, parsed_target, quote, data);
    let is_part = *parsed_target != MetaAnchorTarget::Entry;
    let of_part = || is_part.then(hash).transpose();
    match kind {
        MetaKind::Verification => hash().map(Some),
        MetaKind::Challenge => of_part(),
        MetaKind::Sweep
        | MetaKind::WorkLog
        | MetaKind::PassLog
        | MetaKind::Review
        | MetaKind::Absorption
        | MetaKind::Comment => match of_part() {
            Err(err) if err.code != ErrorCode::MetaItemUnmatched => Ok(None),
            done => done,
        },
    }
}

fn validate_meta_append_policy(
    scoped: &ScopedLibrary<'_>,
    handle: &KbHandle,
    req: &MetaAppendRequest,
) -> Result<Option<String>, FesError> {
    let source_tier = parse_source_tier(req.data.get("source_tier"))?;
    match req.kind {
        MetaKind::Sweep => return validate_sweep_verdict(req.verdict.as_deref()),
        MetaKind::Verification => {}
        MetaKind::Challenge
        | MetaKind::WorkLog
        | MetaKind::PassLog
        | MetaKind::Review
        | MetaKind::Absorption
        | MetaKind::Comment => return Ok(req.verdict.clone()),
    }
    let verdict_lower = validate_verification_verdict(req.verdict.as_deref())?;
    let known_kbs = scoped.all_library_kb_names();
    if req
        .source_ref
        .as_deref()
        .is_some_and(|s| fes2_index::epistemic::is_kb_self_citation_ref_with_kbs(s, &known_kbs))
        && !handle.schema().epistemic.allow_kb_self_citation
    {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "KB self-citations ('kb:' or '<kb>:<id>') cannot verify an entry under ADR-0008",
        )
        .with_suggestion(
            "Cite an external primary or secondary source (--source <ref>), or set epistemic.allow_kb_self_citation: true in kb.yaml.",
        ));
    }
    let is_positive = verdict_lower.as_deref().is_none_or(|v| v == "verified");
    let has_source_ref = req
        .source_ref
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let has_source_hash = req
        .data
        .get("source_hash")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if is_positive {
        if !has_source_ref && !has_source_hash {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                "positive verification requires a non-empty --source <ref> (or --source-hash) under ADR-0008",
            )
            .with_suggestion(
                "Pass a non-empty --source <external-ref> (with --source-tier 1A, 1B, or 2 for non-commentary tiers per ADR-0008), or use --verdict unconfirmed/wrong for non-promoting notes.",
            ));
        }
        if source_tier.as_deref() == Some("3") {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                "Tier 3 commentary alone cannot promote an entry to verified (ADR-0008)",
            )
            .with_suggestion(
                "Verify against a Tier 1A, 1B, or 2 (non-commentary) source with a non-empty --source, or log Tier 3 commentary with 'fes meta log --kind review'.",
            ));
        }
        if handle.schema().epistemic.require_primary_tier && source_tier.is_none() {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "KB '{}' requires --source-tier 1A, 1B, or 2 (non-commentary tiers per ADR-0008) with a non-empty --source on positive verification",
                    handle.name()
                ),
            )
            .with_suggestion(
                "Pass --source-tier 1A|1B|2 (non-commentary tiers per ADR-0008) with a non-empty --source <ref>.",
            ));
        }
    }
    Ok(req.verdict.clone())
}

fn validate_sweep_verdict(raw: Option<&str>) -> Result<Option<String>, FesError> {
    let Some(raw_str) = raw else {
        return Ok(None);
    };
    let lower = raw_str.trim().to_ascii_lowercase();
    if !fes2_model::param_bounds::VALID_SWEEP_VERDICTS.contains(&lower.as_str()) {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!("invalid sweep verdict '{}'", raw_str.trim()),
        )
        .with_did_you_mean(
            fes2_model::param_bounds::VALID_SWEEP_VERDICTS
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
        ));
    }
    Ok(Some(lower))
}

fn parse_source_tier(val: Option<&serde_json::Value>) -> Result<Option<String>, FesError> {
    match val {
        None => Ok(None),
        Some(serde_json::Value::String(s)) => {
            let upper = s.trim().to_ascii_uppercase();
            if fes2_model::param_bounds::VALID_SOURCE_TIERS.contains(&upper.as_str()) {
                Ok(Some(upper))
            } else {
                Err(FesError::new(
                    ErrorCode::ValidationFailed,
                    format!("invalid source_tier '{s}'; expected 1A, 1B, 2, or 3"),
                )
                .with_did_you_mean(
                    fes2_model::param_bounds::VALID_SOURCE_TIERS
                        .iter()
                        .map(|t| (*t).to_owned())
                        .collect(),
                ))
            }
        }
        Some(_) => Err(FesError::new(
            ErrorCode::ValidationFailed,
            "meta data field 'source_tier' must be a string (1A, 1B, 2, or 3)",
        )),
    }
}

fn validate_verification_verdict(raw: Option<&str>) -> Result<Option<String>, FesError> {
    let lower = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    if let Some(v) = &lower {
        if !fes2_model::param_bounds::VALID_VERIFICATION_VERDICTS.contains(&v.as_str()) {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!("invalid verification verdict '{v}'"),
            )
            .with_did_you_mean(
                fes2_model::param_bounds::VALID_VERIFICATION_VERDICTS
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect(),
            ));
        }
    }
    Ok(lower)
}

struct SupersedeLookup<'a> {
    target_compact: &'a str,
    value_hash: Option<&'a str>,
    known_kbs: &'a [String],
}

fn find_superseded_verification_id(
    handle: &KbHandle,
    eid: &EntryId,
    req: &MetaAppendRequest,
    lookup: &SupersedeLookup<'_>,
) -> Result<Option<String>, FesError> {
    if req.kind != MetaKind::Verification {
        return Ok(None);
    }
    if let Some(explicit_raw) = req
        .supersedes
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let existing = handle.read_active_meta_records(eid)?;
        let Some(found) = existing.iter().find(|r| r.id == explicit_raw) else {
            return Err(FesError::new(
                ErrorCode::NotFound,
                format!(
                    "verification record '{explicit_raw}' not found on '{}:{}'",
                    handle.name(),
                    eid.as_str()
                ),
            ));
        };
        if found.kind != MetaKind::Verification {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "meta record '{explicit_raw}' has kind '{}'; --supersedes expects a verification record",
                    found.kind.as_str()
                ),
            ));
        }
        return Ok(Some(explicit_raw.to_owned()));
    }
    let is_positive = req
        .verdict
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none_or(|v| v.eq_ignore_ascii_case("verified"))
        && req.data.get("verified") != Some(&serde_json::Value::Bool(false));
    if !is_positive {
        return Ok(None);
    }
    let records = handle.read_active_meta_records(eid)?;
    let inlined = records_retired_by_inline(&records);
    let req_quote = normalize_anchor_quote(req.quote.as_deref());
    let req_entry_key = (lookup.target_compact == "entry")
        .then(|| entry_level_supersede_key(req.source_ref.as_deref()))
        .flatten();
    let policy = &handle.schema().epistemic;
    let prev = records.iter().enumerate().rev().find(|(idx, r)| {
        if r.kind != MetaKind::Verification
            || inlined.contains_key(idx)
            || r.resolved
            || r.target != lookup.target_compact
            || is_migrated_meta_record(r)
            || !fes2_index::epistemic::is_promoting_verification_with_kbs(
                r,
                policy,
                Some(lookup.known_kbs),
            )
        {
            return false;
        }
        if lookup.target_compact == "quote" {
            let hash_matches = lookup
                .value_hash
                .is_some_and(|vh| r.value_hash.as_deref() == Some(vh));
            let quote_matches =
                req_quote.is_some() && normalize_anchor_quote(r.quote.as_deref()) == req_quote;
            hash_matches || quote_matches
        } else if lookup.target_compact == "entry" {
            normalize_anchor_quote(r.quote.as_deref()) == req_quote
                && entry_level_supersede_key(r.source_ref.as_deref()) == req_entry_key
        } else {
            normalize_anchor_quote(r.quote.as_deref()) == req_quote
        }
    });
    Ok(prev.map(|(_, r)| r.id.clone()))
}
