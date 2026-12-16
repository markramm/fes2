use crate::fs_lock::KbWriteLock;
use crate::library::{KbHandle, LibraryContext};
use crate::ops_read::{locate_entry, read_meta_with_status};
use chrono::Utc;
use fes2_index::compute_epistemic_summary;
use fes2_index::SqliteIndex;
use fes2_model::{
    EntryId, ErrorCode, FesError, MetaAnchorTarget, MetaAppendRequest, MetaKind, MetaOutcome,
    MetaRecord, MetaResolveRequest, Principal,
};
use fes2_patch::{compute_target_hash, encode_meta_jsonl_line, parse_entry_lenient};
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

static META_REC_SEQ: AtomicU64 = AtomicU64::new(0);

fn next_meta_record_id() -> (chrono::DateTime<Utc>, String) {
    let now = Utc::now();
    let seq = META_REC_SEQ.fetch_add(1, Ordering::Relaxed);
    let rec_id = format!("m-{}-{seq}", now.timestamp_millis());
    (now, rec_id)
}

fn append_meta_record_line(
    handle: &KbHandle,
    eid: &EntryId,
    record: &MetaRecord,
) -> Result<(), FesError> {
    let meta_dir = handle.root_dir().join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let meta_path = meta_dir.join(eid.encoded_meta_filename());
    let line = encode_meta_jsonl_line(record)?;
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&meta_path)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    f.write_all(line.as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    Ok(())
}

pub fn exec_meta_append(
    ctx: &LibraryContext,
    index: &mut SqliteIndex,
    principal: &Principal,
    req: &MetaAppendRequest,
) -> Result<MetaOutcome, FesError> {
    let (handle, clean_id, rel_path) = locate_entry(ctx, index, req.kb.as_deref(), &req.id)?;
    let _guard = KbWriteLock::acquire(handle)?;
    let raw = std::fs::read_to_string(handle.root_dir().join(&rel_path))
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let parsed = parse_entry_lenient(&raw, &clean_id)?;
    let eid = EntryId::parse_lenient(&clean_id)?;

    let parsed_target = MetaAnchorTarget::parse(&req.target)?;
    let value_hash = if req.kind == MetaKind::Verification {
        Some(compute_target_hash(
            &parsed,
            &parsed_target,
            req.quote.as_deref(),
        )?)
    } else if parsed_target != MetaAnchorTarget::Entry {
        compute_target_hash(&parsed, &parsed_target, req.quote.as_deref()).ok()
    } else {
        None
    };

    let actor = if req.author.trim().is_empty() {
        principal.actor.clone()
    } else {
        req.author.clone()
    };
    let (now, rec_id) = next_meta_record_id();
    let record = MetaRecord {
        id: rec_id,
        ts: now,
        author: actor,
        kind: req.kind,
        target: parsed_target.to_compact_string(),
        quote: req.quote.clone(),
        value_hash,
        source_ref: req.source_ref.clone(),
        scope: req.scope.clone(),
        verdict: req.verdict.clone(),
        resolved: req.resolved,
        supersedes: None,
        data: std::collections::BTreeMap::new(),
        note: req.note.clone(),
    };
    append_meta_record_line(handle, &eid, &record)?;

    index.sync_kb(&handle.as_disk_source())?;
    let all_records = read_meta_with_status(handle, &eid, &parsed)?;
    let epistemic = compute_epistemic_summary(index, handle.name(), &clean_id)?;

    Ok(MetaOutcome {
        library: ctx.library_name.clone(),
        kb: handle.name().to_owned(),
        id: clean_id,
        records: all_records,
        epistemic,
    })
}

pub fn exec_meta_resolve(
    ctx: &LibraryContext,
    index: &mut SqliteIndex,
    principal: &Principal,
    req: &MetaResolveRequest,
) -> Result<MetaOutcome, FesError> {
    let (handle, clean_id, rel_path) = locate_entry(ctx, index, req.kb.as_deref(), &req.id)?;
    let _guard = KbWriteLock::acquire(handle)?;
    let raw = std::fs::read_to_string(handle.root_dir().join(&rel_path))
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let parsed = parse_entry_lenient(&raw, &clean_id)?;
    let eid = EntryId::parse_lenient(&clean_id)?;
    let existing = read_meta_with_status(handle, &eid, &parsed)?;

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
    let is_resolvable = target_rec.kind == MetaKind::Challenge
        || (target_rec.kind == MetaKind::Sweep
            && target_rec.verdict.as_deref().is_some_and(|v| {
                matches!(
                    v.to_ascii_lowercase().as_str(),
                    "contradicts" | "falsifies" | "refutes"
                )
            }));
    if !is_resolvable {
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
        principal.actor.clone()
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
    let all_records = read_meta_with_status(handle, &eid, &parsed)?;
    let epistemic = compute_epistemic_summary(index, handle.name(), &clean_id)?;

    Ok(MetaOutcome {
        library: ctx.library_name.clone(),
        kb: handle.name().to_owned(),
        id: clean_id,
        records: all_records,
        epistemic,
    })
}
