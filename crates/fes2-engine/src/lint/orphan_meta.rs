//! The `orphan_meta` finding: a ledger under `.kb/meta/` that no entry reads, and how to keep its
//! records when the entry still exists under another id.

use crate::library::KbHandle;
use crate::lint::{read_entry_for_lint, LintReadResult};
use crate::meta::inline_ledger::{root, source_key};
use crate::write::paths::{keep_records_hint, read_meta_rel_path_bytes_safe};
use fes2_index::SqliteIndex;
use fes2_model::{
    encode_meta_filename_str, live_meta_records, parse_meta_jsonl_bytes_tolerant, EntryId,
    ErrorCode, FesError, LintFinding, LintSeverity,
};
use fes2_patch::parse_entry_lenient;
use std::collections::{BTreeMap, BTreeSet};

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
    let shared_ids: BTreeMap<_, _> = index
        .list_duplicate_ids(handle.name())?
        .into_iter()
        .collect();
    for (meta_rel, entry_id) in orphans {
        if is_tombstoned_meta_file(handle, &meta_rel)? {
            continue;
        }
        let live = match index.entry_exists_case_insensitive(handle.name(), &entry_id)? {
            Some(live) => Some((keep_records_hint(&entry_id, &live), live)),
            None => match numeric_id_of_ledger(handle, &entry_files, &meta_rel)? {
                Some(live) => {
                    let hint = match shared_ids.get(&live) {
                        Some(files) => shared_id_hint(&live, files),
                        None => numeric_id_records_hint(handle, &meta_rel, &live)?,
                    };
                    Some((hint, live))
                }
                None => None,
            },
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

/// Both files would read the records, though they belong to only one of them.
fn shared_id_hint(live_id: &str, files: &[String]) -> String {
    format!(
        "Do not delete or move the records yet. More than one file has the id '{live_id}': {}. \
         Give each file its own id, then run `fes lint` again.",
        files.join(", ")
    )
}

/// Lines up to a `deleted` record belong to an entry that is gone. Moved along, that record would
/// hide the values already in the live ledger. So would an older record of the same field.
fn numeric_id_records_hint(
    handle: &KbHandle,
    meta_rel: &str,
    live_id: &str,
) -> Result<String, FesError> {
    let file = encode_meta_filename_str(live_id);
    let old_fields = fields_with_records(handle, meta_rel)?;
    let live_fields = fields_with_records(handle, &format!(".kb/meta/{file}"))?;
    let (Some(old_fields), Some(live_fields)) = (old_fields, live_fields) else {
        return Ok(format!(
            "Do not delete or move the records yet: this file or `{file}` cannot be read. Make both \
             readable, then run `fes lint` again."
        ));
    };
    let both: Vec<String> = old_fields
        .intersection(&live_fields)
        .map(|field| format!("`{field}`"))
        .collect();
    let (except, compare) = if both.is_empty() {
        (String::new(), String::new())
    } else {
        (
            format!(", except those for {}", both.join(", ")),
            format!(
                " `{file}` has records for {} too, and moved lines would replace or add to their \
                 values: compare both files, and keep the lines that are right.",
                both.join(", ")
            ),
        )
    };
    Ok(format!(
        "Do not delete the records. Move the lines of this file to the end of `{file}`{except}; if \
         one of them has the verdict `deleted`, move only the lines after the last such line.{compare}"
    ))
}

/// The top-level fields that the records in force in this ledger are for. `None` when it cannot be
/// read, which lint reports on its own.
fn fields_with_records(
    handle: &KbHandle,
    meta_rel: &str,
) -> Result<Option<BTreeSet<String>>, FesError> {
    let bytes = match read_meta_rel_path_bytes_safe(handle, meta_rel) {
        Ok(bytes) => bytes.unwrap_or_default(),
        Err(err) if err.code == ErrorCode::OutsideKbRoot => return Err(err),
        Err(_) => return Ok(None),
    };
    let ledger = parse_meta_jsonl_bytes_tolerant(&bytes);
    let fields = live_meta_records(&ledger.active_records)
        .into_iter()
        .filter_map(source_key)
        .map(|key| root(key).to_owned())
        .collect();
    Ok(Some(fields))
}

fn is_tombstoned_meta_file(handle: &KbHandle, meta_rel: &str) -> Result<bool, FesError> {
    let bytes = match read_meta_rel_path_bytes_safe(handle, meta_rel) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(false),
        Err(err) if err.code == ErrorCode::OutsideKbRoot => return Err(err),
        Err(_) => return Ok(false),
    };
    Ok(parse_meta_jsonl_bytes_tolerant(&bytes).ended_at_delete_boundary)
}
