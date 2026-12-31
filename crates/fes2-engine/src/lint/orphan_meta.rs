//! The `orphan_meta` finding: a ledger under `.kb/meta/` that no entry reads, and how to keep its
//! records when the entry still exists under another id.

use crate::library::KbHandle;
use crate::lint::{read_entry_for_lint, LintReadResult};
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
        let live = match index.entry_exists_case_insensitive(handle.name(), &entry_id)? {
            Some(live) => Some((keep_records_hint(&entry_id, &live), live)),
            None => numeric_id_of_ledger(handle, &entry_files, &meta_rel)?
                .map(|live| (numeric_id_records_hint(&live), live)),
        };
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
) -> Result<Option<String>, FesError> {
    let ledger = meta_rel.rsplit('/').next().unwrap_or(meta_rel);
    for rel in entry_files {
        if encode_meta_filename_str(&EntryId::from_rel_path(rel)) != ledger {
            continue;
        }
        // Lint reports a file that is not text, or does not parse, on its own.
        let LintReadResult::Ok(raw) = read_entry_for_lint(handle, rel)? else {
            continue;
        };
        let Ok(parsed) = parse_entry_lenient(&raw, "") else {
            continue;
        };
        let is_text = parsed.fields.get("id").is_some_and(|id| id.is_string());
        if let (false, Some(id)) = (is_text, EntryId::explicit_in(&parsed.fields)) {
            return Ok(Some(id));
        }
    }
    Ok(None)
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
