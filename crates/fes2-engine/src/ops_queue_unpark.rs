use crate::authz::ScopedLibrary;
use crate::ops_queue_gates::{
    effective_worker, ensure_lease_owner_or_force, require_claimable_entry, LeaseOwnerCheck,
};
use crate::ops_read::locate_entry;
use crate::ops_write_lock::exec_patch_for_expected_id;
use fes2_index::SqliteIndex;
use fes2_model::{Capability, FesError, PatchOp, PatchRequest, QueueUnparkRequest, WriteOutcome};

/// Clears the configured `parked_awaiting` and `retest_after` slots on a claimable entry
/// via the atomic write-locked surgical patcher (`fes2-patch`).
pub fn exec_queue_unpark(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    req: &QueueUnparkRequest,
) -> Result<WriteOutcome, FesError> {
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
    exec_patch_for_expected_id(
        scoped,
        index,
        &PatchRequest {
            kb: Some(handle.name().to_owned()),
            id: raw_id_or_path.to_owned(),
            expect_hash: req.expect_hash.clone(),
            ops,
            dry_run: req.dry_run,
            ..PatchRequest::default()
        },
        &clean_id,
    )
}
