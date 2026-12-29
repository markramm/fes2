//! The meta records a status change appends to an entry's ledger.

use crate::files::lock::KbWriteLock;
use crate::library::KbHandle;
use crate::meta::require_supported_meta_format_for_write;
use crate::validate::PatchValidationInput;
use chrono::{DateTime, Utc};
use fes2_index::SqliteIndex;
use fes2_model::{EntryId, FesError, MetaKind, MetaRecord};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

static QUEUE_META_SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) struct TransitionLogParams<'a> {
    pub actor: &'a str,
    pub id: &'a str,
    pub from_status: &'a str,
    pub to_status: &'a str,
    pub reason: Option<&'a str>,
}

pub(crate) fn next_queue_meta_id() -> (DateTime<Utc>, String) {
    let now = Utc::now();
    let seq = QUEUE_META_SEQ.fetch_add(1, Ordering::Relaxed);
    (now, format!("m-{}-{seq}", now.timestamp_millis()))
}

pub(crate) fn append_queue_meta_record(
    handle: &KbHandle,
    clean_id: &str,
    record: &MetaRecord,
    index: &mut SqliteIndex,
) -> Result<(), FesError> {
    let _guard = KbWriteLock::acquire(handle)?;
    let eid = EntryId::parse_lenient(clean_id)?;
    crate::meta::append_meta_record_line(handle, &eid, record)?;
    index.sync_kb(&handle.as_disk_source())?;
    Ok(())
}

fn build_transition_record(params: &TransitionLogParams<'_>) -> MetaRecord {
    let clean_reason = params.reason.map(str::trim).filter(|r| !r.is_empty());
    let note = match clean_reason {
        Some(r) => format!("{} -> {}: {r}", params.from_status, params.to_status),
        None => format!("{} -> {}", params.from_status, params.to_status),
    };
    let mut data = BTreeMap::new();
    data.insert(
        "transition".to_owned(),
        serde_json::json!({
            "from": params.from_status,
            "to": params.to_status,
        }),
    );
    if let Some(r) = clean_reason {
        data.insert("reason".to_owned(), Value::String(r.to_owned()));
    }
    let (now, rec_id) = next_queue_meta_id();
    let mut record = MetaRecord::simple(
        rec_id,
        now,
        params.actor.to_owned(),
        MetaKind::WorkLog,
        note,
    );
    record.data = data;
    record
}

pub(crate) fn append_transition_work_log(
    handle: &KbHandle,
    index: &mut SqliteIndex,
    params: &TransitionLogParams<'_>,
) -> Result<(), FesError> {
    append_queue_meta_record(handle, params.id, &build_transition_record(params), index)
}

/// The record of the reason a plain `patch` gives for a new status. `None` when the patch gives no
/// reason or leaves the status as it was. Fails when the KB's ledgers cannot be written.
pub(crate) fn patch_reason_record(
    patch: &PatchValidationInput<'_>,
    actor: &str,
    clean_id: &str,
    reason: Option<&str>,
) -> Result<Option<MetaRecord>, FesError> {
    let Some(reason) = reason.filter(|r| !r.trim().is_empty()) else {
        return Ok(None);
    };
    let tspec = patch.handle.schema().get_type_spec(patch.entry_type);
    let Some(machine) = tspec.and_then(|t| t.state_machine.as_ref()) else {
        return Ok(None);
    };
    let status_in = |fields: &BTreeMap<String, Value>| {
        fields
            .get(&machine.field)
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let (Some(from), Some(to)) = (
        status_in(patch.before_fields),
        status_in(patch.after_fields),
    ) else {
        return Ok(None);
    };
    if from == to {
        return Ok(None);
    }
    require_supported_meta_format_for_write(patch.handle)?;
    Ok(Some(build_transition_record(&TransitionLogParams {
        actor,
        id: clean_id,
        from_status: &from,
        to_status: &to,
        reason: Some(reason),
    })))
}
