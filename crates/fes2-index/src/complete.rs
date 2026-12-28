//! Prefix lookups for shell tab-completion: the entry ids, tags and entry types that start with
//! what the user has typed.
//!
//! Each lookup is a single read-only query with a row limit, so completion does not stall the
//! shell.

use crate::read_ops::escape_like_literal;
use crate::schema::sql::SqliteIndex;
use fes2_model::{ErrorCode, FesError};
use rusqlite::params_from_iter;
use rusqlite::types::Value as SqlValue;

fn build_in_placeholders(count: usize, start_idx: usize) -> String {
    (0..count)
        .map(|i| format!("?{}", start_idx + i))
        .collect::<Vec<_>>()
        .join(", ")
}

impl SqliteIndex {
    /// Returns `(kb, id, title)` rows matching `prefix` (either bare `id` or `kb:id` prefix).
    pub fn complete_entry_ids(
        &self,
        kbs: &[String],
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<(String, String, String)>, FesError> {
        if kbs.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let trimmed = prefix.trim();
        let (kb_prefix, id_prefix) = match trimmed.split_once(':') {
            Some((k, id_part)) if !k.is_empty() => (Some(k), id_part),
            _ => (None, trimmed),
        };
        let scoped_kbs: Vec<&String> = match kb_prefix {
            Some(target_kb) => kbs.iter().filter(|k| k.as_str() == target_kb).collect(),
            None => kbs.iter().collect(),
        };
        if scoped_kbs.is_empty() {
            return Ok(Vec::new());
        }

        let placeholders = build_in_placeholders(scoped_kbs.len(), 1);
        let like_idx = scoped_kbs.len() + 1;
        let limit_idx = scoped_kbs.len() + 2;
        let sql = format!(
            "SELECT kb, id, title FROM idx_entry
             WHERE kb IN ({placeholders})
               AND LOWER(id) LIKE LOWER(?{like_idx}) ESCAPE '\\'
             ORDER BY id ASC, kb ASC
             LIMIT ?{limit_idx}"
        );

        let mut sql_params: Vec<SqlValue> = scoped_kbs
            .iter()
            .map(|k| SqlValue::Text((*k).clone()))
            .collect();
        sql_params.push(SqlValue::Text(format!(
            "{}%",
            escape_like_literal(id_prefix)
        )));
        sql_params.push(SqlValue::Integer(i64::try_from(limit).unwrap_or(100)));

        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let rows = stmt
            .query_map(params_from_iter(sql_params), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    /// Returns distinct indexed tags matching `prefix` across `kbs`.
    pub fn complete_tags(
        &self,
        kbs: &[String],
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<String>, FesError> {
        if kbs.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let placeholders = build_in_placeholders(kbs.len(), 1);
        let like_idx = kbs.len() + 1;
        let limit_idx = kbs.len() + 2;
        let sql = format!(
            "SELECT DISTINCT item_text FROM idx_field_list
             WHERE kb IN ({placeholders})
               AND field = 'tags'
               AND LOWER(item_text) LIKE LOWER(?{like_idx}) ESCAPE '\\'
             ORDER BY item_text ASC
             LIMIT ?{limit_idx}"
        );
        let mut sql_params: Vec<SqlValue> = kbs.iter().map(|k| SqlValue::Text(k.clone())).collect();
        sql_params.push(SqlValue::Text(format!(
            "{}%",
            escape_like_literal(prefix.trim())
        )));
        sql_params.push(SqlValue::Integer(i64::try_from(limit).unwrap_or(100)));

        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let rows = stmt
            .query_map(params_from_iter(sql_params), |r| r.get::<_, String>(0))
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    /// Returns distinct indexed `entry_type` values matching `prefix` across `kbs`.
    pub fn complete_entry_types(
        &self,
        kbs: &[String],
        prefix: &str,
        limit: usize,
    ) -> Result<Vec<String>, FesError> {
        if kbs.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let placeholders = build_in_placeholders(kbs.len(), 1);
        let like_idx = kbs.len() + 1;
        let limit_idx = kbs.len() + 2;
        let sql = format!(
            "SELECT DISTINCT entry_type FROM idx_entry
             WHERE kb IN ({placeholders})
               AND LOWER(entry_type) LIKE LOWER(?{like_idx}) ESCAPE '\\'
             ORDER BY entry_type ASC
             LIMIT ?{limit_idx}"
        );
        let mut sql_params: Vec<SqlValue> = kbs.iter().map(|k| SqlValue::Text(k.clone())).collect();
        sql_params.push(SqlValue::Text(format!(
            "{}%",
            escape_like_literal(prefix.trim())
        )));
        sql_params.push(SqlValue::Integer(i64::try_from(limit).unwrap_or(100)));

        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let rows = stmt
            .query_map(params_from_iter(sql_params), |r| r.get::<_, String>(0))
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        Ok(rows.filter_map(Result::ok).collect())
    }
}
