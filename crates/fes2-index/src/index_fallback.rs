//! Reads answered from the index alone, without opening the KB's files: one whole entry with its
//! body and spans, the relations a KB declares, and which entry types are present.

use crate::schema::sql::SqliteIndex;
use fes2_model::{ErrorCode, FesError, SpanInfo};
use rusqlite::{params, OptionalExtension};
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub struct IndexedEntryRecord {
    pub id: String,
    pub title: String,
    pub entry_type: String,
    pub rel_path: String,
    pub content_hash: String,
    pub frontmatter_lines: (usize, usize),
    pub body_lines: (usize, usize),
    pub fields_json: String,
    pub body_text: String,
    pub spans: Vec<SpanInfo>,
}

fn sql_err(err: rusqlite::Error) -> FesError {
    FesError::new(ErrorCode::IndexError, format!("SQLite index error: {err}"))
}

impl SqliteIndex {
    pub fn has_indexed_kb(&self, kb: &str) -> bool {
        let in_state = self
            .conn
            .query_row(
                "SELECT 1 FROM idx_kb_state WHERE kb = ?1 LIMIT 1",
                params![kb],
                |_| Ok(true),
            )
            .unwrap_or(false);
        if in_state {
            return true;
        }
        self.conn
            .query_row(
                "SELECT 1 FROM idx_entry WHERE kb = ?1 LIMIT 1",
                params![kb],
                |_| Ok(true),
            )
            .unwrap_or(false)
    }

    pub fn kb_relations_from_index(&self, kb: &str) -> Result<BTreeMap<String, String>, FesError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT relation, topology, parent FROM idx_relation_meta WHERE kb = ?1 ORDER BY relation",
            )
            .map_err(sql_err)?;
        let rows = stmt
            .query_map(params![kb], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(sql_err)?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (rel, topo, parent) = row.map_err(sql_err)?;
            let desc = match parent {
                Some(p) => format!("topology: {topo}, parent: {p}"),
                None => format!("topology: {topo}"),
            };
            out.insert(rel, desc);
        }
        Ok(out)
    }

    pub fn get_indexed_entry(
        &self,
        kb: &str,
        id: &str,
    ) -> Result<Option<IndexedEntryRecord>, FesError> {
        let entry_row = self
            .conn
            .query_row(
                "SELECT entry_rowid, title, entry_type, rel_path, content_hash,
                        fm_start, fm_end, body_start, body_end, fields_json
                 FROM idx_entry WHERE kb = ?1 AND id = ?2",
                params![kb, id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, i64>(7)?,
                        r.get::<_, i64>(8)?,
                        r.get::<_, String>(9)?,
                    ))
                },
            )
            .optional()
            .map_err(sql_err)?;

        let Some((
            rowid,
            title,
            entry_type,
            rel_path,
            content_hash,
            fm_start,
            fm_end,
            body_start,
            body_end,
            fields_json,
        )) = entry_row
        else {
            return Ok(None);
        };

        let body_text: String = self
            .conn
            .query_row(
                "SELECT body_text FROM idx_fts WHERE rowid = ?1",
                params![rowid],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql_err)?
            .unwrap_or_default();

        let mut span_stmt = self
            .conn
            .prepare(
                "SELECT kind, selector, start_line, end_line FROM idx_span
                 WHERE kb = ?1 AND id = ?2 ORDER BY start_line, end_line",
            )
            .map_err(sql_err)?;
        let span_rows = span_stmt
            .query_map(params![kb, id], |r| {
                Ok(SpanInfo {
                    kind: r.get(0)?,
                    selector: r.get(1)?,
                    start_line: usize::try_from(r.get::<_, i64>(2)?).unwrap_or(1),
                    end_line: usize::try_from(r.get::<_, i64>(3)?).unwrap_or(1),
                })
            })
            .map_err(sql_err)?;
        let mut spans = Vec::new();
        for sp in span_rows {
            spans.push(sp.map_err(sql_err)?);
        }

        Ok(Some(IndexedEntryRecord {
            id: id.to_owned(),
            title,
            entry_type,
            rel_path,
            content_hash,
            frontmatter_lines: (
                usize::try_from(fm_start).unwrap_or(1),
                usize::try_from(fm_end).unwrap_or(1),
            ),
            body_lines: (
                usize::try_from(body_start).unwrap_or(1),
                usize::try_from(body_end).unwrap_or(1),
            ),
            fields_json,
            body_text,
            spans,
        }))
    }

    /// Returns `true` when at least one indexed entry in `kbs` carries `entry_type` on disk.
    pub fn has_entries_with_type(
        &self,
        kbs: &[String],
        entry_type: &str,
    ) -> Result<bool, FesError> {
        for kb in kbs {
            let exists = self
                .conn
                .query_row(
                    "SELECT 1 FROM idx_entry WHERE kb = ?1 AND entry_type = ?2 LIMIT 1",
                    params![kb, entry_type],
                    |_| Ok(true),
                )
                .unwrap_or(false);
            if exists {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Lists distinct `entry_type` values present on disk across `kbs` (sorted).
    pub fn distinct_entry_types(&self, kbs: &[String]) -> Result<Vec<String>, FesError> {
        let mut types = std::collections::BTreeSet::new();
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT entry_type FROM idx_entry WHERE kb = ?1")
            .map_err(sql_err)?;
        for kb in kbs {
            let rows = stmt
                .query_map(params![kb], |r| r.get::<_, String>(0))
                .map_err(sql_err)?;
            for row in rows {
                types.insert(row.map_err(sql_err)?);
            }
        }
        Ok(types.into_iter().collect())
    }
}
