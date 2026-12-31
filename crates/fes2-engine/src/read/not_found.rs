//! "Not found" replies: which KBs were skipped, and the id that differs only in letter case.
//!
//! A link ignores letter case, but a lookup does not, because the same lookup serves writes.

use crate::authz::ScopedLibrary;
use fes2_index::SqliteIndex;
use fes2_model::{ErrorCode, FesError};

/// Adds the ids in `kbs` that differ from `id` only in letter case to `err`. `kbs` must hold only
/// knowledge bases that the caller may read. Returns the index error instead when the index cannot be
/// read, since `err` may then be wrong too.
pub(crate) fn with_letter_case_hint<'k>(
    err: FesError,
    index: &SqliteIndex,
    kbs: impl IntoIterator<Item = &'k str>,
    id: &str,
) -> FesError {
    let looked_up: Result<Vec<_>, FesError> = kbs
        .into_iter()
        .map(|kb| index.entry_exists_case_insensitive(kb, id))
        .collect();
    let mut found: Vec<String> = match looked_up {
        Ok(ids) => ids.into_iter().flatten().collect(),
        Err(unread) => return unread,
    };
    found.sort_unstable();
    found.dedup();
    if found.is_empty() {
        return err;
    }
    let names: Vec<String> = found.iter().map(|id| format!("'{id}'")).collect();
    err.with_suggestion(format!(
        "Letter case matters in an id. Did you mean {}?",
        names.join(" or ")
    ))
    .with_did_you_mean(found)
}

pub(crate) fn entry_not_found_in_library(scoped: &ScopedLibrary<'_>, id: &str) -> FesError {
    let mut err = FesError::new(
        ErrorCode::NotFound,
        format!(
            "entry '{id}' not found in library '{}'",
            scoped.library_name()
        ),
    );
    let unreadable = scoped.unreadable_kbs();
    if !unreadable.is_empty() {
        let names: Vec<&str> = unreadable.iter().map(|u| u.kb.as_str()).collect();
        err = err.with_suggestion(format!(
            "Unreadable KB(s) skipped ({}). Pass --from-index to read cached index entries.",
            names.join(", ")
        ));
    }
    err
}
