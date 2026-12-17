use crate::schema_sql::SqliteIndex;
use fes2_model::{EntryId, ErrorCode, FesError, KbSchema, ReadScope};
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
    fn scalar_field_value(&self, kb: &str, id: &str, field: &str) -> Option<String> {
        self.scalar_field_value(kb, id, field)
    }
}

impl SqliteIndex {
    pub fn total_entries_in_scope(&self, scope: &ReadScope) -> usize {
        if scope.is_empty() {
            return 0;
        }
        let mut stmt = match self
            .conn
            .prepare("SELECT kb, COUNT(*) FROM idx_entry GROUP BY kb")
        {
            Ok(s) => s,
            Err(_) => return 0,
        };
        let rows = match stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) {
            Ok(r) => r,
            Err(_) => return 0,
        };
        rows.flatten()
            .filter(|(kb, _)| scope.contains(kb))
            .map(|(_, c)| usize::try_from(c).unwrap_or(0))
            .sum()
    }

    pub fn entry_exists(&self, kb: &str, id: &str) -> bool {
        self.conn
            .query_row(
                "SELECT 1 FROM idx_entry WHERE kb = ?1 AND id = ?2",
                params![kb, id],
                |_| Ok(true),
            )
            .unwrap_or(false)
    }

    /// Returns an existing entry ID colliding with `id` (exact or case-only) in `kb`.
    pub fn entry_exists_case_insensitive(&self, kb: &str, id: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT id FROM idx_entry WHERE kb = ?1 AND LOWER(id) = LOWER(?2) ORDER BY id LIMIT 1",
                params![kb, id],
                |r| r.get(0),
            )
            .ok()
    }

    pub fn entry_rel_path(&self, kb: &str, id: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT rel_path FROM idx_entry WHERE kb = ?1 AND id = ?2",
                params![kb, id],
                |r| r.get(0),
            )
            .ok()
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
            if let Some(p) = self.entry_rel_path(kb, id) {
                paths.push(p);
            }
        }
        Ok(paths)
    }

    /// Resolves an exact KB-relative `.md` path to its indexed `entry_id` (supports duplicate-ID disambiguation).
    pub fn entry_id_by_rel_path(&self, kb: &str, rel_path: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT entry_id FROM idx_file_stat
                 WHERE kb = ?1 AND kind = 'md' AND rel_path = ?2 AND entry_id != ''",
                params![kb, rel_path],
                |r| r.get(0),
            )
            .ok()
    }

    pub fn entry_mtime_ns(&self, kb: &str, id: &str) -> Option<i64> {
        self.conn
            .query_row(
                "SELECT mtime_ns FROM idx_file_stat WHERE kb = ?1 AND entry_id = ?2 AND kind = 'md'",
                params![kb, id],
                |r| r.get(0),
            )
            .ok()
    }

    pub fn entry_title(&self, kb: &str, id: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT title FROM idx_entry WHERE kb = ?1 AND id = ?2",
                params![kb, id],
                |r| r.get(0),
            )
            .ok()
    }

    pub fn entry_type(&self, kb: &str, id: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT entry_type FROM idx_entry WHERE kb = ?1 AND id = ?2",
                params![kb, id],
                |r| r.get(0),
            )
            .ok()
    }

    /// Resolves a link target (`id`, `subdir/id`, `subdir/stem.md`, or `rel_path`) to its indexed entry `id`.
    pub fn resolve_link_target(&self, kb: &str, raw_id: &str) -> Option<String> {
        let clean = raw_id.strip_suffix(".md").unwrap_or(raw_id).trim();
        if clean.is_empty() {
            return None;
        }
        if self.entry_exists(kb, clean) {
            return Some(clean.to_owned());
        }
        let rel_with_md = format!("{clean}.md");
        if let Ok(found_id) = self.conn.query_row(
            "SELECT id FROM idx_entry WHERE kb = ?1 AND (rel_path = ?2 OR rel_path = ?3)",
            params![kb, rel_with_md, clean],
            |r| r.get::<_, String>(0),
        ) {
            return Some(found_id);
        }
        if let Some((_, base)) = clean.rsplit_once('/') {
            if self.entry_exists(kb, base) {
                return Some(base.to_owned());
            }
            let slug = EntryId::slugify(base);
            if slug != base && self.entry_exists(kb, &slug) {
                return Some(slug);
            }
        }
        None
    }

    /// Resolves a bare link target across all readable KBs in `scope` excluding `source_kb`,
    /// returning sorted `(kb, resolved_id)` pairs for every matching KB.
    pub fn resolve_link_target_across_scope(
        &self,
        source_kb: &str,
        raw_id: &str,
        scope: &ReadScope,
    ) -> Vec<(String, String)> {
        let mut matches = Vec::new();
        for kb in scope.kbs() {
            if kb == source_kb {
                continue;
            }
            if let Some(resolved_id) = self.resolve_link_target(&kb, raw_id) {
                matches.push((kb, resolved_id));
            }
        }
        matches
    }

    pub fn scalar_field_value(&self, kb: &str, id: &str, field: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT val_text FROM idx_field_scalar WHERE kb = ?1 AND id = ?2 AND field = ?3",
                params![kb, id, field],
                |r| r.get(0),
            )
            .ok()
    }

    pub fn max_sequence_value(
        &self,
        kb: &str,
        entry_type: &str,
        field_name: &str,
    ) -> Result<u64, FesError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT s.val_text FROM idx_field_scalar s
                 JOIN idx_entry e ON e.kb = s.kb AND e.id = s.id
                 WHERE s.kb = ?1 AND e.entry_type = ?2 AND s.field = ?3",
            )
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let rows = stmt
            .query_map(params![kb, entry_type, field_name], |r| {
                r.get::<_, String>(0)
            })
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let mut max_num = 0u64;
        for val in rows.flatten() {
            if let Ok(n) = val.trim().parse::<u64>() {
                max_num = max_num.max(n);
            }
        }
        Ok(max_num)
    }

    pub fn list_kb_entries_with_paths(
        &self,
        kb: &str,
    ) -> Result<Vec<(String, String, String)>, FesError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, entry_type, rel_path FROM idx_entry WHERE kb = ?1 ORDER BY id")
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let rows = stmt
            .query_map(params![kb], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
            .filter_map(Result::ok)
            .collect();
        Ok(rows)
    }

    pub fn list_entries_fields_by_type(
        &self,
        kb: &str,
        entry_type: &str,
    ) -> Result<Vec<(String, String, String)>, FesError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, rel_path, fields_json FROM idx_entry
                 WHERE kb = ?1 AND entry_type = ?2 ORDER BY id",
            )
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let rows = stmt
            .query_map(params![kb, entry_type], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
            .filter_map(Result::ok)
            .collect();
        Ok(rows)
    }

    pub fn list_corrupt_files(&self, kb: &str) -> Result<Vec<String>, FesError> {
        let mut stmt = self
            .conn
            .prepare("SELECT rel_path FROM idx_file_stat WHERE kb = ?1 AND kind = 'corrupt' ORDER BY rel_path")
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let rows = stmt
            .query_map(params![kb], |r| r.get::<_, String>(0))
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
            .filter_map(Result::ok)
            .collect();
        Ok(rows)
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
        let mut stmt = self
            .conn
            .prepare(
                "SELECT rel_path, entry_id FROM idx_file_stat
                 WHERE kb = ?1 AND kind = 'meta'
                 AND NOT EXISTS (
                     SELECT 1 FROM idx_entry e
                     WHERE e.kb = idx_file_stat.kb AND e.id = idx_file_stat.entry_id
                 )
                 ORDER BY rel_path",
            )
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let rows = stmt
            .query_map(params![kb], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
            .filter_map(Result::ok)
            .collect();
        Ok(rows)
    }

    pub fn list_corrupt_meta_files(&self, kb: &str) -> Result<Vec<(String, String)>, FesError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT rel_path, entry_id FROM idx_file_stat
                 WHERE kb = ?1 AND kind = 'corrupt_meta'
                 ORDER BY rel_path",
            )
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let rows = stmt
            .query_map(params![kb], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
            .filter_map(Result::ok)
            .collect();
        Ok(rows)
    }

    pub fn outgoing_links_in_scope(
        &self,
        kb: &str,
        id: &str,
        scope: &ReadScope,
    ) -> Result<Vec<(String, String, String)>, FesError> {
        if !scope.contains(kb) {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT DISTINCT relation, dst_kb, dst_id, via_kb FROM idx_edge
                 WHERE src_kb = ?1 AND src_id = ?2 ORDER BY relation, dst_kb, dst_id",
            )
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let rows = stmt
            .query_map(params![kb, id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
            .filter_map(Result::ok)
            .filter(|(_, dst_kb, _, via_kb)| {
                scope.contains(dst_kb) && via_kb.as_deref().is_none_or(|v| scope.contains(v))
            })
            .map(|(rel, dst_kb, dst_id, _)| (rel, dst_kb, dst_id))
            .collect();
        Ok(rows)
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
        let rel_stem = self
            .entry_rel_path(kb, id)
            .map(|p| p.strip_suffix(".md").unwrap_or(&p).to_owned());
        let suffix_pattern = format!("%/{}", escape_like_literal(id));
        let mut stmt = self
            .conn
            .prepare(
                "SELECT DISTINCT relation, src_kb, src_id, via_kb FROM idx_edge
                 WHERE dst_kb = ?1 AND (
                     dst_id = ?2
                     OR (?3 IS NOT NULL AND dst_id = ?3)
                     OR (source_kind = 'wikilink' AND dst_id LIKE ?4 ESCAPE '\\')
                 )
                 ORDER BY relation, src_kb, src_id",
            )
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for (rel, src_kb, src_id, _) in stmt
            .query_map(params![kb, id, rel_stem, suffix_pattern], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?
            .filter_map(Result::ok)
            .filter(|(_, src_kb, _, via_kb)| {
                scope.contains(src_kb) && via_kb.as_deref().is_none_or(|v| scope.contains(v))
            })
        {
            let item = (rel, src_kb, src_id);
            if seen.insert(item.clone()) {
                out.push(item);
            }
        }
        Ok(out)
    }

    pub fn step_relation_hop_in_scope(
        &self,
        kb: &str,
        schema: &KbSchema,
        from_id: &str,
        hop_name: &str,
        scope: &ReadScope,
    ) -> Vec<(String, String)> {
        if !scope.contains(kb) {
            return Vec::new();
        }
        let mut results = Vec::new();
        if let Ok(mut s1) = self.conn.prepare(
            "SELECT dst_kb, dst_id, via_kb FROM idx_edge WHERE src_kb = ?1 AND src_id = ?2 AND relation = ?3",
        ) {
            if let Ok(rows) = s1.query_map(params![kb, from_id, hop_name], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            }) {
                results.extend(
                    rows.flatten()
                        .filter(|(dst_kb, _, via_kb)| {
                            scope.contains(dst_kb)
                                && via_kb.as_deref().is_none_or(|v| scope.contains(v))
                        })
                        .map(|(dst_kb, dst_id, _)| (dst_kb, dst_id)),
                );
            }
        }
        for (fwd_rel, rel_spec) in &schema.relations {
            if rel_spec.inverse == hop_name {
                if let Ok(mut s2) = self.conn.prepare(
                    "SELECT src_kb, src_id, via_kb FROM idx_edge WHERE dst_kb = ?1 AND dst_id = ?2 AND relation = ?3",
                ) {
                    if let Ok(rows) = s2.query_map(params![kb, from_id, fwd_rel], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, Option<String>>(2)?,
                        ))
                    }) {
                        results.extend(
                            rows.flatten()
                                .filter(|(src_kb, _, via_kb)| {
                                    scope.contains(src_kb)
                                        && via_kb.as_deref().is_none_or(|v| scope.contains(v))
                                })
                                .map(|(src_kb, src_id, _)| (src_kb, src_id)),
                        );
                    }
                }
            }
        }
        results
    }

    pub fn get_entry_summary(&self, kb: &str, id: &str) -> Option<IndexedEntrySummary> {
        self.conn
            .query_row(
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
            .ok()
    }

    /// Finds entries within `scope` sharing `field = raw_value` (scalar or list), excluding `(focal_kb, focal_id)`.
    pub fn find_entries_sharing_field(
        &self,
        focal_kb: &str,
        focal_id: &str,
        field: &str,
        raw_value: &str,
        scope: &ReadScope,
    ) -> Result<Vec<(String, String)>, FesError> {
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
            let mut stmt = self
                .conn
                .prepare(sql)
                .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
            let rows = stmt
                .query_map(params![field, bare_val, qualified_val], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
            for row in rows.flatten() {
                let (kb, id, val) = row;
                if scope.contains(&kb)
                    && (kb != focal_kb || id != focal_id)
                    && (val == qualified_val || kb == target_kb)
                {
                    matched.insert((kb, id));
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
