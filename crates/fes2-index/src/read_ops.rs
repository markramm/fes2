//! Point reads and listings on the index: whether an entry exists, its path, title and type, the
//! links into and out of it, duplicate ids, and corrupt or orphaned files.

use crate::schema::sql::SqliteIndex;
use crate::sql_read::{all_rows, find_row, row_exists};
use fes2_model::{EntryKey, ErrorCode, FesError, KbSchema, ReadScope};
use fes2_protocols::LintIndexLookup;
use rusqlite::params;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub struct IndexedEntrySummary {
    pub id: String,
    pub title: String,
    pub entry_type: String,
    pub rel_path: String,
    pub content_hash: String,
    pub summary: Option<String>,
    pub fields_json: String,
}

impl LintIndexLookup for SqliteIndex {
    fn scalar_field_value(
        &self,
        kb: &str,
        id: &str,
        field: &str,
    ) -> Result<Option<String>, FesError> {
        self.scalar_field_value(kb, id, field)
    }
}

impl SqliteIndex {
    pub fn total_entries_in_scope(&self, scope: &ReadScope) -> Result<usize, FesError> {
        if scope.is_empty() {
            return Ok(0);
        }
        let counts = all_rows(
            &self.conn,
            "SELECT kb, COUNT(*) FROM idx_entry GROUP BY kb",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )?;
        Ok(counts
            .into_iter()
            .filter(|(kb, _)| scope.contains(kb))
            .map(|(_, c)| usize::try_from(c).unwrap_or(0))
            .sum())
    }

    pub fn entry_exists(&self, kb: &str, id: &str) -> Result<bool, FesError> {
        row_exists(
            &self.conn,
            "SELECT 1 FROM idx_entry WHERE kb = ?1 AND id = ?2",
            params![kb, id],
        )
    }

    /// Returns an existing entry ID colliding with `id` (exact or case-only) in `kb`.
    pub fn entry_exists_case_insensitive(
        &self,
        kb: &str,
        id: &str,
    ) -> Result<Option<String>, FesError> {
        self.id_by_folded_id(kb, id)
    }

    pub fn entry_rel_path(&self, kb: &str, id: &str) -> Result<Option<String>, FesError> {
        find_row(
            &self.conn,
            "SELECT rel_path FROM idx_entry WHERE kb = ?1 AND id = ?2",
            params![kb, id],
            |r| r.get(0),
        )
    }

    /// Returns all indexed KB-relative `.md` paths sharing `(kb, id)` in deterministic lexicographical order.
    pub fn entry_rel_paths_for_id(&self, kb: &str, id: &str) -> Result<Vec<String>, FesError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT rel_path FROM idx_file_stat
                 WHERE kb = ?1 AND kind = 'md' AND entry_id = ?2
                 ORDER BY rel_path ASC",
            )
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let mut paths: Vec<String> = stmt
            .query_map(params![kb, id], |r| r.get::<_, String>(0))
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        if paths.is_empty() {
            if let Some(p) = self.entry_rel_path(kb, id)? {
                paths.push(p);
            }
        }
        Ok(paths)
    }

    /// Resolves an exact KB-relative `.md` path to its indexed `entry_id` (supports duplicate-ID disambiguation).
    pub fn entry_id_by_rel_path(
        &self,
        kb: &str,
        rel_path: &str,
    ) -> Result<Option<String>, FesError> {
        find_row(
            &self.conn,
            "SELECT entry_id FROM idx_file_stat
                 WHERE kb = ?1 AND kind = 'md' AND rel_path = ?2 AND entry_id != ''",
            params![kb, rel_path],
            |r| r.get(0),
        )
    }

    pub fn entry_mtime_ns(&self, kb: &str, id: &str) -> Result<Option<i64>, FesError> {
        find_row(
            &self.conn,
            "SELECT mtime_ns FROM idx_file_stat WHERE kb = ?1 AND entry_id = ?2 AND kind = 'md'",
            params![kb, id],
            |r| r.get(0),
        )
    }

    pub fn entry_title(&self, kb: &str, id: &str) -> Result<Option<String>, FesError> {
        find_row(
            &self.conn,
            "SELECT title FROM idx_entry WHERE kb = ?1 AND id = ?2",
            params![kb, id],
            |r| r.get(0),
        )
    }

    pub fn entry_type(&self, kb: &str, id: &str) -> Result<Option<String>, FesError> {
        find_row(
            &self.conn,
            "SELECT entry_type FROM idx_entry WHERE kb = ?1 AND id = ?2",
            params![kb, id],
            |r| r.get(0),
        )
    }

    pub fn scalar_field_value(
        &self,
        kb: &str,
        id: &str,
        field: &str,
    ) -> Result<Option<String>, FesError> {
        find_row(
            &self.conn,
            "SELECT val_text FROM idx_field_scalar WHERE kb = ?1 AND id = ?2 AND field = ?3",
            params![kb, id, field],
            |r| r.get(0),
        )
    }

    pub fn max_sequence_value(
        &self,
        kb: &str,
        entry_type: &str,
        field_name: &str,
    ) -> Result<u64, FesError> {
        let values = all_rows(
            &self.conn,
            "SELECT s.val_text FROM idx_field_scalar s
             JOIN idx_entry e ON e.kb = s.kb AND e.id = s.id
             WHERE s.kb = ?1 AND e.entry_type = ?2 AND s.field = ?3",
            params![kb, entry_type, field_name],
            |r| r.get::<_, String>(0),
        )?;
        let numbers = values.iter().filter_map(|v| v.trim().parse::<u64>().ok());
        Ok(numbers.max().unwrap_or(0))
    }

    pub fn list_kb_entries_with_paths(
        &self,
        kb: &str,
    ) -> Result<Vec<(String, String, String)>, FesError> {
        all_rows(
            &self.conn,
            "SELECT id, entry_type, rel_path FROM idx_entry WHERE kb = ?1 ORDER BY id",
            params![kb],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
    }

    pub fn list_entries_fields_by_type(
        &self,
        kb: &str,
        entry_type: &str,
    ) -> Result<Vec<(String, String, String)>, FesError> {
        all_rows(
            &self.conn,
            "SELECT id, rel_path, fields_json FROM idx_entry
             WHERE kb = ?1 AND entry_type = ?2 ORDER BY id",
            params![kb, entry_type],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
    }

    pub fn list_corrupt_files(&self, kb: &str) -> Result<Vec<String>, FesError> {
        all_rows(
            &self.conn,
            "SELECT rel_path FROM idx_file_stat WHERE kb = ?1 AND kind = 'corrupt' ORDER BY rel_path",
            params![kb],
            |r| r.get(0),
        )
    }

    /// Lists exact AND case-only duplicate entry IDs in `kb` (protecting `.kb/meta/` on
    /// case-insensitive filesystems such as macOS APFS and Windows NTFS).
    pub fn list_duplicate_ids(&self, kb: &str) -> Result<Vec<(String, Vec<String>)>, FesError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT entry_id, rel_path FROM idx_file_stat
                 WHERE kb = ?1 AND kind = 'md' AND LOWER(entry_id) IN (
                     SELECT LOWER(entry_id) FROM idx_file_stat
                     WHERE kb = ?1 AND kind = 'md' AND entry_id != ''
                     GROUP BY LOWER(entry_id) HAVING COUNT(*) > 1
                 )
                 ORDER BY LOWER(entry_id), rel_path",
            )
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let mut grouped: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
        for row in stmt
            .query_map(params![kb], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
        {
            let (eid, rel_path) =
                row.map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
            let key = eid.to_ascii_lowercase();
            grouped
                .entry(key)
                .or_insert_with(|| (eid, Vec::new()))
                .1
                .push(rel_path);
        }
        Ok(grouped.into_values().collect())
    }

    pub fn list_orphan_meta_files(&self, kb: &str) -> Result<Vec<(String, String)>, FesError> {
        all_rows(
            &self.conn,
            "SELECT rel_path, entry_id FROM idx_file_stat
             WHERE kb = ?1 AND kind = 'meta'
             AND NOT EXISTS (
                 SELECT 1 FROM idx_entry e
                 WHERE e.kb = idx_file_stat.kb AND e.id = idx_file_stat.entry_id
             )
             ORDER BY rel_path",
            params![kb],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    }

    pub fn list_corrupt_meta_files(&self, kb: &str) -> Result<Vec<(String, String)>, FesError> {
        all_rows(
            &self.conn,
            "SELECT rel_path, entry_id FROM idx_file_stat
             WHERE kb = ?1 AND kind = 'corrupt_meta'
             ORDER BY rel_path",
            params![kb],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    }

    pub fn outgoing_links_in_scope(
        &self,
        kb: &str,
        id: &str,
        scope: &ReadScope,
    ) -> Result<Vec<(String, String, String)>, FesError> {
        self.outgoing_links_filtered(kb, id, scope, false)
    }

    /// Outgoing links from `(kb, id)` including unresolved edges whose `dst_kb` is an
    /// external unmounted KB name (only safe when the caller already has read access to
    /// every KB mounted in the library, so no unauthorized KB name oracle is possible).
    pub fn outgoing_links_including_external(
        &self,
        kb: &str,
        id: &str,
        scope: &ReadScope,
    ) -> Result<Vec<(String, String, String)>, FesError> {
        self.outgoing_links_filtered(kb, id, scope, true)
    }

    fn outgoing_links_filtered(
        &self,
        kb: &str,
        id: &str,
        scope: &ReadScope,
        include_unmounted_external: bool,
    ) -> Result<Vec<(String, String, String)>, FesError> {
        if !scope.contains(kb) {
            return Ok(Vec::new());
        }
        let rows = all_rows(
            &self.conn,
            "SELECT DISTINCT relation, dst_kb, dst_id, via_kb FROM idx_edge
             WHERE src_kb = ?1 AND src_id = ?2 ORDER BY relation, dst_kb, dst_id",
            params![kb, id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            },
        )?;
        Ok(rows
            .into_iter()
            .filter(|(_, dst_kb, _, via_kb)| {
                (include_unmounted_external || scope.contains(dst_kb))
                    && via_kb.as_deref().is_none_or(|v| scope.contains(v))
            })
            .map(|(rel, dst_kb, dst_id, _)| (rel, dst_kb, dst_id))
            .collect())
    }

    pub fn incoming_links_in_scope(
        &self,
        kb: &str,
        id: &str,
        scope: &ReadScope,
    ) -> Result<Vec<(String, String, String)>, FesError> {
        if !scope.contains(kb) {
            return Ok(Vec::new());
        }
        let rel_path = self.entry_rel_path(kb, id)?;
        let rel_stem = rel_path
            .as_deref()
            .map(|p| p.strip_suffix(".md").unwrap_or(p).to_owned());
        let id_with_md = format!("{id}.md");
        let suffix_pattern = format!("%/{}", escape_like_literal(id));
        let rows = all_rows(
            &self.conn,
            "SELECT DISTINCT relation, src_kb, src_id, via_kb FROM idx_edge
             WHERE dst_kb = ?1 AND CASE WHEN source_kind = 'markdown_link'
                 -- A relative Markdown link names a file: only the entry at that path.
                 THEN ?5 IS NOT NULL AND dst_id = ?5
                 ELSE (
                     LOWER(dst_id) = LOWER(?2)
                     OR LOWER(dst_id) = LOWER(?3)
                     OR (?4 IS NOT NULL AND LOWER(dst_id) = LOWER(?4))
                     OR (?5 IS NOT NULL AND LOWER(dst_id) = LOWER(?5))
                     OR (source_kind = 'wikilink' AND dst_id LIKE ?6 ESCAPE '\\')
                 )
             END
             ORDER BY relation, src_kb, src_id",
            params![kb, id, id_with_md, rel_stem, rel_path, suffix_pattern],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            },
        )?;
        let mut seen = BTreeSet::new();
        Ok(rows
            .into_iter()
            .filter(|(_, src_kb, _, via_kb)| {
                scope.contains(src_kb) && via_kb.as_deref().is_none_or(|v| scope.contains(v))
            })
            .map(|(rel, src_kb, src_id, _)| (rel, src_kb, src_id))
            .filter(|link| seen.insert(link.clone()))
            .collect())
    }

    pub fn step_relation_hop_in_scope(
        &self,
        kb: &str,
        schema: &KbSchema,
        from_id: &str,
        hop_name: &str,
        scope: &ReadScope,
    ) -> Result<Vec<EntryKey>, FesError> {
        if !scope.contains(kb) {
            return Ok(Vec::new());
        }
        let step = |sql: &str, relation: &str| -> Result<Vec<EntryKey>, FesError> {
            let ends = all_rows(&self.conn, sql, params![kb, from_id, relation], |r| {
                Ok((
                    EntryKey::new(r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                    r.get::<_, Option<String>>(2)?,
                ))
            })?;
            Ok(ends
                .into_iter()
                .filter(|(end, via_kb)| {
                    scope.contains(&end.kb) && via_kb.as_deref().is_none_or(|v| scope.contains(v))
                })
                .map(|(end, _)| end)
                .collect())
        };
        let mut results = step(
            "SELECT dst_kb, dst_id, via_kb FROM idx_edge WHERE src_kb = ?1 AND src_id = ?2 AND relation = ?3",
            hop_name,
        )?;
        for (fwd_rel, rel_spec) in &schema.relations {
            if rel_spec.inverse == hop_name {
                results.extend(step(
                    "SELECT src_kb, src_id, via_kb FROM idx_edge WHERE dst_kb = ?1 AND dst_id = ?2 AND relation = ?3",
                    fwd_rel,
                )?);
            }
        }
        Ok(results)
    }

    pub fn get_entry_summary(
        &self,
        kb: &str,
        id: &str,
    ) -> Result<Option<IndexedEntrySummary>, FesError> {
        find_row(
            &self.conn,
            "SELECT title, entry_type, rel_path, content_hash, summary, fields_json
             FROM idx_entry WHERE kb = ?1 AND id = ?2",
            params![kb, id],
            |r| {
                Ok(IndexedEntrySummary {
                    id: id.to_owned(),
                    title: r.get(0)?,
                    entry_type: r.get(1)?,
                    rel_path: r.get(2)?,
                    content_hash: r.get(3)?,
                    summary: r.get(4)?,
                    fields_json: r.get(5)?,
                })
            },
        )
    }

    /// Finds entries within `scope` sharing `field = raw_value` (scalar or list), excluding `(focal_kb, focal_id)`.
    pub fn find_entries_sharing_field(
        &self,
        focal_kb: &str,
        focal_id: &str,
        field: &str,
        raw_value: &str,
        scope: &ReadScope,
    ) -> Result<Vec<EntryKey>, FesError> {
        let trimmed = raw_value.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let (opt_kb, bare_val) = fes2_model::split_entry_ref(trimmed);
        let target_kb = opt_kb.unwrap_or(focal_kb);
        let qualified_val = format!("{target_kb}:{bare_val}");
        let mut matched = BTreeSet::new();

        for sql in [
            "SELECT kb, id, val_text FROM idx_field_scalar WHERE field = ?1 AND (val_text = ?2 OR val_text = ?3)",
            "SELECT kb, id, item_text FROM idx_field_list WHERE field = ?1 AND (item_text = ?2 OR item_text = ?3)",
        ] {
            let rows = all_rows(
                &self.conn,
                sql,
                params![field, bare_val, qualified_val],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )?;
            for (kb, id, val) in rows {
                if scope.contains(&kb)
                    && (kb != focal_kb || id != focal_id)
                    && (val == qualified_val || kb == target_kb)
                {
                    matched.insert(EntryKey::new(kb, id));
                }
            }
        }
        Ok(matched.into_iter().collect())
    }
}

pub(crate) fn escape_like_literal(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}
