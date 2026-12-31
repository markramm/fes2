//! Finds one entry of a KB by its path, or by its id or path in any letter case.
//!
//! Lint calls these for every link it cannot resolve, so each query must be an index lookup. The
//! database has no planner statistics, and SQLite reads a whole KB instead when a query mixes the
//! two columns in one `OR`, sorts on `id`, or compares `rel_path` without folding its case.

use crate::schema::sql::SqliteIndex;
use crate::sql_read::find_row;
use fes2_model::FesError;
use rusqlite::Params;

/// The case-folded comparison is there to use the index; the second one decides.
const BY_REL_PATH: &str = "SELECT id FROM idx_entry
     WHERE kb = ?1 AND LOWER(rel_path) IN (LOWER(?2), LOWER(?3)) AND rel_path IN (?2, ?3)
     LIMIT 1";

/// `INDEXED BY`, because SQLite otherwise prefers to read every id of the KB. `+id` keeps the sort
/// from choosing the index.
const BY_FOLDED_ID: &str = "SELECT id FROM idx_entry INDEXED BY idx_entry_kb_lower_id
     WHERE kb = ?1 AND LOWER(id) = LOWER(?2)
     ORDER BY +id LIMIT 1";

const BY_FOLDED_REL_PATH: &str = "SELECT id FROM idx_entry
     WHERE kb = ?1 AND LOWER(rel_path) IN (LOWER(?2), LOWER(?3))
     ORDER BY +id LIMIT 1";

impl SqliteIndex {
    /// The entry whose path is exactly `rel_path` or `other_path`.
    pub(crate) fn id_by_rel_path(
        &self,
        kb: &str,
        rel_path: &str,
        other_path: &str,
    ) -> Result<Option<String>, FesError> {
        self.lookup_id(BY_REL_PATH, (kb, rel_path, other_path))
    }

    /// The first entry, in id order, whose id matches `id` in any letter case.
    pub(crate) fn id_by_folded_id(&self, kb: &str, id: &str) -> Result<Option<String>, FesError> {
        self.lookup_id(BY_FOLDED_ID, (kb, id))
    }

    /// The first entry, in id order, whose path matches either path in any letter case.
    pub(crate) fn id_by_folded_rel_path(
        &self,
        kb: &str,
        rel_path: &str,
        other_path: &str,
    ) -> Result<Option<String>, FesError> {
        self.lookup_id(BY_FOLDED_REL_PATH, (kb, rel_path, other_path))
    }

    fn lookup_id(&self, sql: &str, params: impl Params) -> Result<Option<String>, FesError> {
        find_row(&self.conn, sql, params, |r| r.get(0))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{BY_FOLDED_ID, BY_FOLDED_REL_PATH, BY_REL_PATH};
    use crate::schema::sql::SqliteIndex;

    fn index_with(entries: &[(&str, &str)]) -> SqliteIndex {
        let index = SqliteIndex::open_in_memory().unwrap();
        for (id, rel_path) in entries {
            index
                .conn
                .execute(
                    "INSERT INTO idx_entry (kb, id, title, entry_type, rel_path, content_hash,
                         fm_start, fm_end, body_start, body_end, fields_json, verified_anchors,
                         stale_anchors, negative_sweeps, corroborating_sweeps, open_challenges)
                     VALUES ('notes', ?1, ?1, 'note', ?2, '', 0, 0, 0, 0, '{}', 0, 0, 0, 0, 0)",
                    [id, rel_path],
                )
                .unwrap();
        }
        index
    }

    fn plan(index: &SqliteIndex, sql: &str) -> String {
        let mut stmt = index
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        for n in 1..=stmt.parameter_count() {
            stmt.raw_bind_parameter(n, "x").unwrap();
        }
        let mut rows = stmt.raw_query();
        let mut steps = Vec::new();
        while let Some(row) = rows.next().unwrap() {
            steps.push(row.get::<_, String>(3).unwrap());
        }
        steps.join("\n")
    }

    #[test]
    fn every_lookup_searches_an_index_by_kb_and_value() {
        let index = index_with(&[]);
        for (sql, expected) in [
            (
                BY_REL_PATH,
                "idx_entry_kb_lower_rel_path (kb=? AND <expr>=?)",
            ),
            (BY_FOLDED_ID, "idx_entry_kb_lower_id (kb=? AND <expr>=?)"),
            (
                BY_FOLDED_REL_PATH,
                "idx_entry_kb_lower_rel_path (kb=? AND <expr>=?)",
            ),
        ] {
            let plan = plan(&index, sql);
            assert!(plan.contains(expected), "{sql}\nplan: {plan}");
        }
    }

    #[test]
    fn a_link_resolves_by_exact_path_then_folded_id_then_folded_path() {
        let index = index_with(&[
            ("path-owner", "Topic.md"),
            ("TOPIC", "elsewhere/one.md"),
            ("aaa-first", "MIXED.md"),
            ("Mixed", "elsewhere/two.md"),
            ("only-path", "Dir/Leaf.md"),
        ]);
        let resolve = |raw: &str| index.resolve_link_target("notes", raw).unwrap();
        // An exact path wins over an id that differs only in case.
        assert_eq!(resolve("Topic").as_deref(), Some("path-owner"));
        // An id in another case wins over a path in another case, even one with an earlier id.
        assert_eq!(resolve("mixed").as_deref(), Some("Mixed"));
        assert_eq!(resolve("dir/leaf.MD").as_deref(), Some("only-path"));
        assert_eq!(resolve("other/mixed").as_deref(), Some("Mixed"));
        assert_eq!(resolve("missing"), None);
        assert_eq!(
            index.resolve_link_target("other-kb", "Topic").unwrap(),
            None
        );
    }

    #[test]
    fn ids_that_differ_only_in_case_resolve_to_the_first_in_id_order() {
        let index = index_with(&[("note-a", "1.md"), ("NOTE-A", "2.md")]);
        assert_eq!(
            index
                .entry_exists_case_insensitive("notes", "Note-A")
                .unwrap(),
            Some("NOTE-A".to_owned())
        );
    }
}
