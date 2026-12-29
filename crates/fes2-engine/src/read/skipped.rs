//! Names the Markdown files a read left out because sync could not parse them.

use crate::library::KbHandle;
use fes2_index::SqliteIndex;
use fes2_model::{EntryId, ErrorCode, FesError};
use fes2_patch::parse_entry;

/// Returns `<kb>:<rel_path>` for each entry file in `handles` that the index could not read.
///
/// Such a file has no row in the index, so a query or a queue cannot return it. The caller passes
/// only KBs the principal may read.
pub(crate) fn list_skipped_files<'a>(
    index: &SqliteIndex,
    handles: impl IntoIterator<Item = &'a KbHandle>,
) -> Result<Vec<String>, FesError> {
    let mut skipped = Vec::new();
    for handle in handles {
        for rel_path in index.list_corrupt_files(handle.name())? {
            if !handle.schema().is_non_entry_path(&rel_path) {
                skipped.push(format!("{}:{rel_path}", handle.name()));
            }
        }
    }
    Ok(skipped)
}

/// Explains a lookup that missed because the file that states `id_or_path`, or stands at that
/// path, could not be read. `None` when no such file is in `handles`, which must hold only KBs the
/// principal may read.
///
/// The code is `UNSAFE_YAML_CONSTRUCT` when that is why the file was left out (ADR-0001), and
/// `NOT_FOUND` for any other fault.
pub(crate) fn unreadable_entry_error<'a>(
    index: &SqliteIndex,
    handles: impl IntoIterator<Item = &'a KbHandle>,
    id_or_path: &str,
) -> Result<Option<FesError>, FesError> {
    for handle in handles {
        for rel_path in index.list_corrupt_files(handle.name())? {
            if handle.schema().is_non_entry_path(&rel_path) {
                continue;
            }
            let Ok(bytes) = std::fs::read(handle.root_dir().join(&rel_path)) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            let id = stated_id(&text).unwrap_or_else(|| EntryId::from_rel_path(&rel_path));
            if id_or_path != rel_path && id_or_path != id {
                continue;
            }
            let (code, reason) = fault_of(&bytes, &id);
            let subject = if id_or_path == rel_path {
                format!("'{rel_path}' exists")
            } else {
                format!("entry '{id_or_path}' is in file '{rel_path}'")
            };
            let message = format!(
                "KB '{}': {subject}, but the file could not be read: {reason}",
                handle.name()
            );
            return Ok(Some(
                FesError::new(code, message)
                    .with_candidate_paths(vec![rel_path])
                    .with_suggestion("Fix the file by hand, then run `fes lint` to check it."),
            ));
        }
    }
    Ok(None)
}

/// The value of the top-level `id:` line, read without parsing the rest of the frontmatter.
fn stated_id(text: &str) -> Option<String> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    lines.next().filter(|first| first.trim_end() == "---")?;
    let line = lines
        .take_while(|line| line.trim_end() != "---")
        .find(|line| line.starts_with("id:"))?;
    let parsed: serde_json::Value = fes2_model::yaml::from_str(line).ok()?;
    let id = parsed.get("id")?.as_str()?.trim();
    (!id.is_empty()).then(|| id.to_owned())
}

fn fault_of(bytes: &[u8], id: &str) -> (ErrorCode, String) {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(err) => return (ErrorCode::NotFound, format!("it is not valid UTF-8: {err}")),
    };
    match parse_entry(text) {
        Err(err) if err.code == ErrorCode::UnsafeYamlConstruct => (err.code, err.message),
        Err(err) => (ErrorCode::NotFound, err.message),
        Ok(_) => (
            ErrorCode::NotFound,
            EntryId::parse_lenient(id)
                .err()
                .map_or_else(|| "the index left it out".to_owned(), |err| err.message),
        ),
    }
}
