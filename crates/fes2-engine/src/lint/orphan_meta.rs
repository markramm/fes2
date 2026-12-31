//! The `orphan_meta` finding: a ledger under `.kb/meta/` that no entry reads, and how to keep its
//! records when the entry still exists under another id.

use crate::library::KbHandle;
use crate::write::paths::{keep_records_hint, read_meta_rel_path_bytes_safe};
use fes2_index::SqliteIndex;
use fes2_model::{
    encode_meta_filename_str, EntryId, ErrorCode, FesError, LintFinding, LintSeverity,
};
use fes2_patch::parse_entry_lenient;

pub(crate) fn lint_orphan_meta(
    handle: &KbHandle,
    index: &SqliteIndex,
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    let orphans = index.list_orphan_meta_files(handle.name())?;
    if orphans.is_empty() {
        return Ok(());
    }
    let entry_files = index.list_entry_files(handle.name())?;
    for (meta_rel, entry_id) in orphans {
        if is_tombstoned_meta_file(handle, &meta_rel)? {
            continue;
        }
        let live = index
            .entry_exists_case_insensitive(handle.name(), &entry_id)?
            .map(|live| (keep_records_hint(&entry_id, &live), live))
            .or_else(|| {
                let live = numeric_id_of_ledger(handle, &entry_files, &meta_rel)?;
                Some((numeric_id_records_hint(&live), live))
            });
        let message = match &live {
            Some((_, live)) => format!(
                "meta ledger belongs to '{entry_id}', but the entry's id is '{live}', so its records are not read"
            ),
            None => format!("meta ledger references missing entry '{entry_id}'"),
        };
        let mut finding = LintFinding::new(
            handle.name(),
            Some(entry_id),
            meta_rel,
            LintSeverity::Warning,
            "orphan_meta",
            message,
        );
        finding.hint = live.map(|(hint, _)| hint);
        findings.push(finding);
    }
    Ok(())
}

/// The id of the file whose path gives the name of this ledger, when its `id:` is a number or a
/// boolean. FeS2 once named such an entry by its path, so the ledger can hold its records.
fn numeric_id_of_ledger(
    handle: &KbHandle,
    entry_files: &[String],
    meta_rel: &str,
) -> Option<String> {
    let ledger = meta_rel.rsplit('/').next()?;
    entry_files
        .iter()
        .filter(|rel| encode_meta_filename_str(&EntryId::from_rel_path(rel)) == ledger)
        .find_map(|rel| {
            let raw = handle.read_entry_raw(rel).ok()?;
            let fields = parse_entry_lenient(&raw, "").ok()?.fields;
            let is_text = fields.get("id")?.is_string();
            (!is_text).then(|| EntryId::explicit_in(&fields)).flatten()
        })
}

/// Lines up to a `deleted` record belong to an entry that is gone. Moved along, that record would
/// hide the values already in the live ledger.
fn numeric_id_records_hint(live_id: &str) -> String {
    let file = encode_meta_filename_str(live_id);
    format!(
        "Do not delete the records. Move the lines of this file to the end of `{file}`; if one of \
         them has the verdict `deleted`, move only the lines after the last such line."
    )
}

fn is_tombstoned_meta_file(handle: &KbHandle, meta_rel: &str) -> Result<bool, FesError> {
    let bytes = match read_meta_rel_path_bytes_safe(handle, meta_rel) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(false),
        Err(err) if err.code == ErrorCode::OutsideKbRoot => return Err(err),
        Err(_) => return Ok(false),
    };
    Ok(fes2_model::parse_meta_jsonl_bytes_tolerant(&bytes).ended_at_delete_boundary)
}
