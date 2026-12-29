//! Indexes relative Markdown links (`[text](../other.md)`) as `markdown_link` edges.
//!
//! The edge's target is the linked file's path relative to the KB root, such as
//! `ops/runbook.md`. Reads resolve it to the entry stored at that path, so a link still finds
//! a target that sets its own `id:`. A link that climbs out of the KB keeps the path as written
//! and does not resolve.

use crate::sync::entry::sql_err;
use fes2_model::FesError;
use fes2_patch::ParsedEntry;
use rusqlite::{params, Transaction};
use std::collections::BTreeSet;

/// The relation and `source_kind` of an edge made from a relative Markdown link.
pub const MARKDOWN_LINK: &str = "markdown_link";

/// The path of `link` (relative to the file at `src_rel_path`) relative to the KB root, with
/// `.` and `..` removed, or `None` if it climbs out of the KB.
pub(crate) fn resolve_relative_link(src_rel_path: &str, link: &str) -> Option<String> {
    let mut parts: Vec<&str> = src_rel_path.split('/').collect();
    parts.pop();
    for segment in link.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

pub(crate) fn index_markdown_links(
    tx: &Transaction<'_>,
    kb_name: &str,
    entry_id: &str,
    rel_path: &str,
    parsed: &ParsedEntry,
) -> Result<(), FesError> {
    let mut seen = BTreeSet::new();
    for link in &parsed.markdown_links {
        let target =
            resolve_relative_link(rel_path, &link.path).unwrap_or_else(|| link.path.clone());
        if !seen.insert(target.clone()) {
            continue;
        }
        tx.execute(
            "INSERT INTO idx_edge (
                src_kb, src_id, relation, dst_kb, dst_id, via_kb, via_id,
                src_role, dst_role, weight, epistemic_role, source_kind
             ) VALUES (?1, ?2, ?3, ?1, ?4, NULL, NULL, NULL, NULL, NULL, NULL, ?3)",
            params![kb_name, entry_id, MARKDOWN_LINK, target],
        )
        .map_err(sql_err)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::resolve_relative_link;

    #[test]
    fn resolves_against_the_linking_files_folder() {
        assert_eq!(
            resolve_relative_link("notes/a.md", "b.md").as_deref(),
            Some("notes/b.md")
        );
        assert_eq!(
            resolve_relative_link("notes/a.md", "../ops/b.md").as_deref(),
            Some("ops/b.md")
        );
        assert_eq!(
            resolve_relative_link("a.md", "./x/./y.md").as_deref(),
            Some("x/y.md")
        );
        assert_eq!(
            resolve_relative_link("n/deep/a.md", "../../top.md").as_deref(),
            Some("top.md")
        );
    }

    #[test]
    fn a_link_out_of_the_kb_does_not_resolve() {
        assert_eq!(resolve_relative_link("a.md", "../outside.md"), None);
        assert_eq!(
            resolve_relative_link("notes/a.md", "../../outside.md"),
            None
        );
    }
}
