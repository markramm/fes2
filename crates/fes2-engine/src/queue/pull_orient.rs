//! The orient brief that `queue pull-next` can return with the item it claims. The profile is
//! checked before the claim, and the brief is loaded after it.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::orient::exec_orient_read_only;
use fes2_index::SqliteIndex;
use fes2_model::{
    Capability, ErrorCode, FesError, LeaseRecord, OrientOutcome, OrientRequest,
    QueuePullNextRequest,
};

pub(crate) fn validate_pull_orient_ready(
    scoped: &ScopedLibrary<'_>,
    handle: &KbHandle,
    req: &QueuePullNextRequest,
) -> Result<(), FesError> {
    let Some(profile) = req.orient_profile.as_deref().map(str::trim) else {
        return Ok(());
    };
    if !scoped.permits(handle.name(), Capability::Read) {
        return Err(FesError::new(
            ErrorCode::PermissionDenied,
            format!(
                "orient profile '{profile}' requires Read capability on KB '{}'",
                handle.name()
            ),
        ));
    }
    if !handle.schema().orient_profiles.contains_key(profile) {
        let mut available: Vec<&str> = handle
            .schema()
            .orient_profiles
            .keys()
            .map(String::as_str)
            .collect();
        available.sort_unstable();
        let hint = if available.is_empty() {
            "no orient_profiles are declared in kb.yaml".to_owned()
        } else {
            format!("available profiles: {}", available.join(", "))
        };
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!(
                "unknown orient_profile '{profile}' in KB '{}' ({hint})",
                handle.name()
            ),
        ));
    }
    Ok(())
}

pub(crate) fn load_pull_orient(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    kb: &str,
    id: &str,
    lease: &LeaseRecord,
    req: &QueuePullNextRequest,
) -> Result<Option<Box<OrientOutcome>>, FesError> {
    let Some(profile) = req.orient_profile.as_deref().map(str::trim) else {
        return Ok(None);
    };
    let orient_req = OrientRequest {
        kb: Some(kb.to_owned()),
        profile: Some(profile.to_owned()),
        id: Some(id.to_owned()),
        budget_words: req.budget_words,
        ..OrientRequest::default()
    };
    let mut out = exec_orient_read_only(scoped, index, &orient_req)?;
    if out.lease.is_none() {
        out.lease = Some(lease.clone());
    }
    Ok(Some(Box::new(out)))
}
