use crate::schema_sql::SqliteIndex;
use fes2_model::{ErrorCode, FesError, KbSchema};
use rusqlite::params;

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

impl SqliteIndex {
    pub fn total_entries(&self) -> usize {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM idx_entry", [], |r| r.get(0))
            .unwrap_or(0);
        usize::try_from(count).unwrap_or(0)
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

    pub fn entry_rel_path(&self, kb: &str, id: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT rel_path FROM idx_entry WHERE kb = ?1 AND id = ?2",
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

    pub fn outgoing_links(
        &self,
        kb: &str,
        id: &str,
    ) -> Result<Vec<(String, String, String)>, FesError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT relation, dst_kb, dst_id FROM idx_link
                 WHERE src_kb = ?1 AND src_id = ?2 ORDER BY relation, dst_kb, dst_id",
            )
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let rows = stmt
            .query_map(params![kb, id], |r| {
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

    pub fn incoming_links(
        &self,
        kb: &str,
        id: &str,
    ) -> Result<Vec<(String, String, String)>, FesError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT relation, src_kb, src_id FROM idx_link
                 WHERE dst_kb = ?1 AND dst_id = ?2 ORDER BY relation, src_kb, src_id",
            )
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let rows = stmt
            .query_map(params![kb, id], |r| {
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

    pub fn step_relation_hop(
        &self,
        kb: &str,
        schema: &KbSchema,
        from_id: &str,
        hop_name: &str,
    ) -> Vec<String> {
        let mut results = Vec::new();
        if let Ok(mut s1) = self.conn.prepare(
            "SELECT dst_id FROM idx_link WHERE src_kb = ?1 AND src_id = ?2 AND relation = ?3",
        ) {
            if let Ok(rows) =
                s1.query_map(params![kb, from_id, hop_name], |r| r.get::<_, String>(0))
            {
                results.extend(rows.flatten());
            }
        }
        for (fwd_rel, rel_spec) in &schema.relations {
            if rel_spec.inverse == hop_name {
                if let Ok(mut s2) = self.conn.prepare(
                    "SELECT src_id FROM idx_link WHERE dst_kb = ?1 AND dst_id = ?2 AND relation = ?3",
                ) {
                    if let Ok(rows) = s2.query_map(params![kb, from_id, fwd_rel], |r| {
                        r.get::<_, String>(0)
                    }) {
                        results.extend(rows.flatten());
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
}
