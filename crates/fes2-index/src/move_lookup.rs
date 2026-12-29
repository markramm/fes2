//! What `fes move` asks the index: every entry file of a KB, and every frontmatter reference that
//! names an entry of a KB.

use crate::schema::sql::SqliteIndex;
use fes2_model::{ErrorCode, FesError};
use rusqlite::{params, Row};

/// A frontmatter reference to an entry, as written.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FrontmatterRef {
    /// The entry whose frontmatter holds the reference.
    pub kb: String,
    pub id: String,
    /// The field or relation that names the target.
    pub relation: String,
    /// The target as written, without its KB prefix.
    pub target: String,
}

/// A connecting entry (`via_*`) names both ends of its edge in its own frontmatter.
const FRONTMATTER_REFS: &str = "SELECT src_kb, src_id, relation, dst_id FROM idx_edge
         WHERE dst_kb = ?1 AND source_kind IN ('ref', 'links')
     UNION
     SELECT via_kb, via_id, relation, dst_id FROM idx_edge
         WHERE dst_kb = ?1 AND source_kind = 'connective'
     UNION
     SELECT via_kb, via_id, relation, src_id FROM idx_edge
         WHERE src_kb = ?1 AND source_kind = 'connective'
     ORDER BY 1, 2, 3, 4";

impl SqliteIndex {
    /// Every file of `kb` that is indexed as an entry, sorted, including files that share their
    /// id with another file.
    pub fn list_entry_files(&self, kb: &str) -> Result<Vec<String>, FesError> {
        self.collect_rows(
            "SELECT rel_path FROM idx_file_stat WHERE kb = ?1 AND kind = 'md' ORDER BY rel_path",
            kb,
            |r| r.get(0),
        )
    }

    /// Every frontmatter reference, from any KB, to an entry of `kb`. Callers filter by what the
    /// principal may read.
    pub fn list_frontmatter_refs(&self, kb: &str) -> Result<Vec<FrontmatterRef>, FesError> {
        self.collect_rows(FRONTMATTER_REFS, kb, |r| {
            Ok(FrontmatterRef {
                kb: r.get(0)?,
                id: r.get(1)?,
                relation: r.get(2)?,
                target: r.get(3)?,
            })
        })
    }

    fn collect_rows<T>(
        &self,
        sql: &str,
        kb: &str,
        map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>, FesError> {
        let index_err = |e: rusqlite::Error| FesError::new(ErrorCode::IndexError, e.to_string());
        let mut stmt = self.conn.prepare(sql).map_err(index_err)?;
        let rows = stmt.query_map(params![kb], map).map_err(index_err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(index_err)
    }
}
