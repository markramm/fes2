use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_queue_gates::ClaimableEntryInfo;
use crate::ops_queue_helpers::{append_queue_meta_record, next_queue_meta_id, ClaimableSlots};
use crate::ops_write::exec_patch;
use chrono::{DateTime, SecondsFormat, Utc};
use fes2_index::SqliteIndex;
use fes2_model::{
    Capability, EntryId, FesError, MetaKind, MetaRecord, PatchOp, PatchRequest, TypeSpec,
};
use fes2_patch::parse_meta_jsonl;
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(crate) struct DurableClaimApply<'a> {
    pub handle: &'a KbHandle,
    pub clean_id: &'a str,
    pub worker: &'a str,
    pub run_id: Option<&'a str>,
    pub expires_at: DateTime<Utc>,
    pub info: &'a ClaimableEntryInfo<'a>,
}

pub(crate) struct DurableClaimRelease<'a> {
    pub handle: &'a KbHandle,
    pub clean_id: &'a str,
    pub caller: &'a str,
    pub previous_holder: &'a str,
    pub force: bool,
    pub info: &'a ClaimableEntryInfo<'a>,
}

pub(crate) struct DurableReleaseMeta<'a> {
    pub clean_id: &'a str,
    pub caller: &'a str,
    pub previous_holder: &'a str,
    pub force: bool,
}

pub(crate) fn active_durable_claim_holder(
    handle: &KbHandle,
    tspec: &TypeSpec,
    slots: &ClaimableSlots,
    clean_id: &str,
    disk_status: &str,
) -> Option<String> {
    if tspec.is_status_settled(disk_status) || disk_status.eq_ignore_ascii_case(&slots.review_state)
    {
        return None;
    }
    let eid = EntryId::parse_lenient(clean_id).ok()?;
    let raw = handle.read_meta_raw(&eid).ok()??;
    let records = parse_meta_jsonl(&raw).ok()?;
    let latest = records
        .iter()
        .rev()
        .find_map(|rec| rec.data.get("durable_claim").and_then(Value::as_object))?;
    let action = latest.get("action").and_then(Value::as_str)?;
    if action != "claimed" {
        return None;
    }
    let has_in_progress_state = tspec.state_machine.as_ref().is_some_and(|sm| {
        sm.states
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&slots.effective_in_progress_state))
    });
    if has_in_progress_state
        && !disk_status.eq_ignore_ascii_case(&slots.effective_in_progress_state)
    {
        return None;
    }
    latest
        .get("worker_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn apply_durable_claim_on_disk(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    params: &DurableClaimApply<'_>,
) -> Result<String, FesError> {
    let slots = &params.info.slots;
    let tspec = params.info.tspec;
    let mut ops = Vec::new();
    let mut resulting_status = params.info.disk_status.clone();

    let can_set_in_progress = tspec.state_machine.as_ref().map_or_else(
        || tspec.fields.contains_key(&slots.state_field),
        |sm| {
            sm.states
                .iter()
                .any(|s| s.eq_ignore_ascii_case(&slots.effective_in_progress_state))
        },
    );
    if can_set_in_progress
        && !params
            .info
            .disk_status
            .eq_ignore_ascii_case(&slots.effective_in_progress_state)
    {
        ops.push(PatchOp::Set {
            field: slots.state_field.clone(),
            value: Value::String(slots.effective_in_progress_state.clone()),
        });
        resulting_status = slots.effective_in_progress_state.clone();
    }
    if tspec.fields.contains_key(&slots.assignee_field) {
        ops.push(PatchOp::Set {
            field: slots.assignee_field.clone(),
            value: Value::String(params.worker.to_owned()),
        });
    }
    if !ops.is_empty() {
        exec_patch(
            scoped,
            index,
            &PatchRequest {
                kb: Some(params.handle.name().to_owned()),
                id: params.clean_id.to_owned(),
                expect_hash: Some(params.info.content_hash.clone()),
                reason: Some(format!("durable claim by {}", params.worker)),
                ops,
                dry_run: false,
            },
        )?;
    }

    let mut claim_obj = serde_json::Map::new();
    claim_obj.insert("action".to_owned(), json!("claimed"));
    claim_obj.insert("worker_id".to_owned(), json!(params.worker));
    if let Some(rid) = params.run_id {
        claim_obj.insert("run_id".to_owned(), json!(rid));
    }
    claim_obj.insert(
        "expires_at".to_owned(),
        json!(params
            .expires_at
            .to_rfc3339_opts(SecondsFormat::Millis, true)),
    );
    let mut data = BTreeMap::new();
    data.insert("durable_claim".to_owned(), Value::Object(claim_obj));
    let (now, rec_id) = next_queue_meta_id();
    let record = MetaRecord {
        id: rec_id,
        ts: now,
        author: params.worker.to_owned(),
        kind: MetaKind::WorkLog,
        target: "entry".to_owned(),
        quote: None,
        value_hash: None,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data,
        note: format!("durable claim acquired by {}", params.worker),
    };
    append_queue_meta_record(params.handle, params.clean_id, &record, index)?;
    Ok(resulting_status)
}

pub(crate) fn release_durable_claim_on_disk(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    params: &DurableClaimRelease<'_>,
) -> Result<(), FesError> {
    scoped.require_capability(params.handle.name(), Capability::Write)?;
    let slots = &params.info.slots;
    let tspec = params.info.tspec;
    let mut ops = Vec::new();
    if params
        .info
        .disk_status
        .eq_ignore_ascii_case(&slots.effective_in_progress_state)
    {
        if let Some(target_state) =
            pick_release_dispatchable_state(tspec, slots, &params.info.disk_status)
        {
            ops.push(PatchOp::Set {
                field: slots.state_field.clone(),
                value: Value::String(target_state),
            });
        }
    }
    if tspec
        .fields
        .get(&slots.assignee_field)
        .is_some_and(|f| !f.required)
        && params
            .info
            .fields
            .get(&slots.assignee_field)
            .and_then(Value::as_str)
            == Some(params.previous_holder)
    {
        ops.push(PatchOp::Unset {
            field: slots.assignee_field.clone(),
        });
    }
    if !ops.is_empty() {
        exec_patch(
            scoped,
            index,
            &PatchRequest {
                kb: Some(params.handle.name().to_owned()),
                id: params.clean_id.to_owned(),
                expect_hash: Some(params.info.content_hash.clone()),
                reason: Some(format!("durable claim released by {}", params.caller)),
                ops,
                dry_run: false,
            },
        )?;
    }
    record_durable_claim_released_meta(
        params.handle,
        index,
        &DurableReleaseMeta {
            clean_id: params.clean_id,
            caller: params.caller,
            previous_holder: params.previous_holder,
            force: params.force,
        },
    )
}

fn pick_release_dispatchable_state(
    tspec: &TypeSpec,
    slots: &ClaimableSlots,
    from_status: &str,
) -> Option<String> {
    if let Some(sm) = &tspec.state_machine {
        if !sm.transitions.is_empty() {
            for cand in &slots.dispatchable_states {
                let allowed = sm.transitions.iter().any(|r| {
                    r.from.eq_ignore_ascii_case(from_status)
                        && r.to.iter().any(|t| t.eq_ignore_ascii_case(cand))
                });
                if allowed {
                    return Some(cand.clone());
                }
            }
            return None;
        }
    }
    slots.dispatchable_states.first().cloned()
}

pub(crate) fn record_durable_claim_released_meta(
    handle: &KbHandle,
    index: &mut SqliteIndex,
    params: &DurableReleaseMeta<'_>,
) -> Result<(), FesError> {
    let mut data = BTreeMap::new();
    data.insert(
        "durable_claim".to_owned(),
        json!({
            "action": "released",
            "worker_id": params.caller,
            "previous_holder": params.previous_holder,
            "forced": params.force,
        }),
    );
    let (now, rec_id) = next_queue_meta_id();
    let record = MetaRecord {
        id: rec_id,
        ts: now,
        author: params.caller.to_owned(),
        kind: MetaKind::WorkLog,
        target: "entry".to_owned(),
        quote: None,
        value_hash: None,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data,
        note: format!("durable claim released by {}", params.caller),
    };
    append_queue_meta_record(handle, params.clean_id, &record, index)
}
