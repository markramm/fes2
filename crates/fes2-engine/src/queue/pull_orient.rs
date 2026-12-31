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

/// The brief for the item that `lease` claims. An index that cannot be read leaves the brief out,
/// with a warning: a worker told that the pull failed would pull again and hold two items.
pub(crate) fn load_pull_orient(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    lease: &LeaseRecord,
    req: &QueuePullNextRequest,
    warnings: &mut Vec<String>,
) -> Result<Option<Box<OrientOutcome>>, FesError> {
    let Some(profile) = req.orient_profile.as_deref().map(str::trim) else {
        return Ok(None);
    };
    let orient_req = OrientRequest {
        kb: Some(lease.kb.clone()),
        profile: Some(profile.to_owned()),
        id: Some(lease.id.clone()),
        budget_words: req.budget_words,
        ..OrientRequest::default()
    };
    let mut out = match exec_orient_read_only(scoped, index, &orient_req) {
        Ok(out) => out,
        Err(err) if err.code == ErrorCode::IndexError => {
            let (kb, id) = (&lease.kb, &lease.id);
            warnings.push(format!(
                "'{kb}:{id}' is claimed, but its brief could not be read: {}. Run `fes orient {profile} {kb}:{id}` to get it.",
                err.message
            ));
            return Ok(None);
        }
        Err(err) => return Err(err),
    };
    if out.lease.is_none() {
        out.lease = Some(lease.clone());
    }
    Ok(Some(Box::new(out)))
}
