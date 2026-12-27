//! Names the Markdown files a read left out because sync could not parse them.

use crate::library::KbHandle;
use fes2_index::SqliteIndex;
use fes2_model::FesError;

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
