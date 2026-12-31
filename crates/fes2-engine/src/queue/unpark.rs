//! `fes queue unpark`: clears the fields that park an item, and can record the answer to its
//! question in `.kb/meta/`.

use crate::authz::ScopedLibrary;
use crate::meta::{
    append_meta_record_line, next_meta_record_id, require_supported_meta_format_for_write,
};
use crate::queue::gates::{
    effective_worker, ensure_lease_owner_or_force, require_claimable_entry, LeaseOwnerCheck,
};
use crate::read::locate_entry;
use crate::write::lock::{acquire_locked_entry_target_expected, exec_patch_for_expected_id};
use crate::write::{exec_patch_locked, LockedPatchTarget};
use fes2_index::SqliteIndex;
use fes2_model::{
    Capability, EntryId, ErrorCode, FesError, MetaKind, MetaRecord, PatchOp, PatchRequest,
    QueueUnparkRequest, WriteOutcome,
};

/// Clears the configured `parked_awaiting` and `retest_after` slots on a claimable entry
/// via the atomic write-locked surgical patcher (`fes2-patch`).
/// When `answer` is provided, also appends a `.kb/meta/` record under the same `KbWriteLock`
/// after the `--expect-hash` CAS check succeeds.
pub fn exec_queue_unpark(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueueUnparkRequest,
) -> Result<WriteOutcome, FesError> {
    let answer_opt = validated_answer(req)?;

    let (handle, clean_id, rel_path) =
        locate_entry(scoped, index, req.kb.as_deref(), &req.id, Capability::Write)?;
    let info = require_claimable_entry(handle, index, &clean_id, Some(&rel_path))?;
    let caller = effective_worker(req.worker_id.as_deref(), scoped);
    let _ = ensure_lease_owner_or_force(
        &LeaseOwnerCheck {
            handle,
            clean_id: &clean_id,
            caller,
            force: req.force,
            action_label: "unpark",
            info: &info,
        },
        index,
    )?;

    let parked_field = info.slots.parked_awaiting_field.clone();
    let retest_field = info.slots.retest_after_field.clone();
    let mut ops = vec![PatchOp::Unset {
        field: parked_field.clone(),
    }];
    if retest_field != parked_field {
        ops.push(PatchOp::Unset {
            field: retest_field,
        });
    }

    let (_, raw_id_or_path) = fes2_model::split_entry_ref(&req.id);
    let patch_req = PatchRequest {
        kb: Some(handle.name().to_owned()),
        id: raw_id_or_path.to_owned(),
        expect_hash: req.expect_hash.clone(),
        ops,
        dry_run: req.dry_run,
        ..PatchRequest::default()
    };

    let Some(answer) = answer_opt else {
        return exec_patch_for_expected_id(scoped, index, &patch_req, &clean_id);
    };

    let locked = acquire_locked_entry_target_expected(
        scoped,
        index,
        patch_req.kb.as_deref(),
        &patch_req.id,
        Some(&clean_id),
        Capability::Write,
    )?;
    if !req.dry_run {
        require_supported_meta_format_for_write(locked.handle)?;
    }

    // Capture the parked_awaiting value before clearing it so the answer record names the [ASK].
    let prior_awaiting =
        parked_awaiting_value(index, locked.handle.name(), &locked.clean_id, &parked_field)?
            .ok_or_else(|| nothing_asked_error(locked.handle.name(), &locked.clean_id))?;

    let outcome = exec_patch_locked(
        scoped,
        index,
        &LockedPatchTarget {
            handle: locked.handle,
            clean_id: &locked.clean_id,
            rel_path: &locked.rel_path,
        },
        &patch_req,
        &locked.guard,
    )?;

    if !req.dry_run {
        let author = req
            .author
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(caller)
            .to_owned();
        let (now, rec_id) = next_meta_record_id();
        let note = format!("[ASK] answered (was awaiting: {prior_awaiting}): {answer}");
        let mut record = MetaRecord::simple(rec_id, now, author, MetaKind::Comment, note);
        record.verdict = Some("answered".to_owned());
        record.data.insert(
            "parked_awaiting".to_owned(),
            serde_json::Value::String(prior_awaiting),
        );
        let eid = EntryId::parse(&locked.clean_id)?;
        append_meta_record_line(locked.handle, &eid, &record)?;
        index.sync_kb(&locked.handle.as_disk_source())?;
    }

    Ok(outcome)
}

fn nothing_asked_error(kb: &str, id: &str) -> FesError {
    FesError::new(
        ErrorCode::ValidationFailed,
        format!("entry '{kb}:{id}' is not parked on a question, so there is nothing to answer"),
    )
    .with_suggestion(format!(
        "Drop `--answer`, or leave a note with `fes meta comment {kb}:{id}`."
    ))
}

fn validated_answer(req: &QueueUnparkRequest) -> Result<Option<String>, FesError> {
    match req.answer.as_deref().map(str::trim) {
        Some("") => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "queue unpark --answer cannot be empty",
        )),
        answer => Ok(answer.map(str::to_owned)),
    }
}

fn parked_awaiting_value(
    index: &SqliteIndex,
    kb: &str,
    id: &str,
    parked_field: &str,
) -> Result<Option<String>, FesError> {
    Ok(index
        .get_entry_summary(kb, id)?
        .and_then(|s| {
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&s.fields_json).ok()
        })
        .and_then(|m| {
            m.get(parked_field)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        }))
}
