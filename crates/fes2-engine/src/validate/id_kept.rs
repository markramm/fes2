//! The rule that `patch` does not change an entry's id.

use crate::validate::build_validation_error;
use crate::validate::patch::PatchValidationInput;
use fes2_index::SqliteIndex;
use fes2_model::{EntryId, FesError, FieldViolation};

/// Refuses a new `id`: the entry's records and the links to it use the one it has, `clean_id`.
/// One of several files that share an id may take an unused one, which is how to repair them.
pub(crate) fn validate_id_kept(
    index: &SqliteIndex,
    clean_id: &str,
    input: &PatchValidationInput<'_>,
) -> Result<(), FesError> {
    let (before, after) = (input.before_fields.get("id"), input.after_fields.get("id"));
    let Some(new_id) = after.and_then(serde_json::Value::as_str).map(str::trim) else {
        return Ok(());
    };
    if before == after || new_id == clean_id {
        return Ok(());
    }
    let kb = input.handle.name();
    let is_shared = index.entry_rel_paths_for_id(kb, clean_id)?.len() > 1;
    let (message, expected, suggestion) = if !is_shared {
        (
            "an entry keeps its id".to_owned(),
            clean_id.to_owned(),
            "Records and links use the id. For another id, create a new entry and delete this one.",
        )
    } else if let Some(taken) = index.entry_exists_case_insensitive(kb, new_id) {
        (
            format!("id '{taken}' is already in use"),
            "an unused id".to_owned(),
            "Several files share this id. Give this one an id that no other entry uses.",
        )
    } else if let Err(err) = EntryId::parse(new_id) {
        (
            err.message,
            "a valid id".to_owned(),
            "Use lowercase letters, digits, '-', '_', '.' and '/'.",
        )
    } else {
        return Ok(());
    };
    let violation = FieldViolation {
        field: "id".to_owned(),
        message,
        expected: Some(expected),
        actual: Some(new_id.to_owned()),
    };
    Err(build_validation_error(input.entry_type, vec![violation]).with_suggestion(suggestion))
}
