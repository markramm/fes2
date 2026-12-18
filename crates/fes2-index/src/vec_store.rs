use crate::schema_sql::SqliteIndex;
use crate::semantic_embed::Embedder;
use crate::sync_entry::sql_err;
use crate::vec_chunker::{
    chunk_entry_passages, dot_product_le_bytes, f32_slice_to_le_bytes, l2_normalize,
    DEFAULT_CHUNK_MAX_CHARS, DEFAULT_CHUNK_OVERLAP_CHARS,
};
use fes2_model::{ErrorCode, FesError};
use rusqlite::{params, TransactionBehavior};
use std::collections::HashMap;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VecSyncStats {
    pub entries_embedded: usize,
    pub chunks_embedded: usize,
    pub chunks_skipped: usize,
    pub chunks_pruned: usize,
}

#[derive(Debug, Clone)]
pub struct SemanticEntryHit {
    pub entry_rowid: i64,
    pub cos_sim: f64,
    pub char_start: usize,
    pub char_end: usize,
    pub chunk_count: usize,
}

struct PendingEntry {
    id: String,
    content_hash: String,
    entry_type: String,
    title: String,
    summary: Option<String>,
    body_text: String,
}

struct ChunkToInsert {
    kb: String,
    id: String,
    content_hash: String,
    chunk_idx: usize,
    char_start: usize,
    char_end: usize,
    text: String,
}

/// Incrementally embeds unembedded/stale entries across `kb_names` keyed by `(kb, id, content_hash, model_id)`.
pub fn sync_kb_embeddings(
    index: &mut SqliteIndex,
    kb_names: &[String],
    embedder: &dyn Embedder,
) -> Result<VecSyncStats, FesError> {
    let model_id = embedder.model_id();
    let expected_dim = embedder.dim();
    let mut stats = VecSyncStats::default();

    for kb in kb_names {
        stats.chunks_pruned += prune_stale_chunks(index, kb, model_id, expected_dim)?;
        let (pending, skipped) = collect_pending_entries(index, kb, model_id)?;
        stats.chunks_skipped += skipped;
        if pending.is_empty() {
            continue;
        }
        let mut to_insert = Vec::new();
        for entry in pending {
            stats.entries_embedded += 1;
            let chunks = chunk_entry_passages(
                kb,
                &entry.entry_type,
                &entry.title,
                entry.summary.as_deref(),
                &entry.body_text,
                (DEFAULT_CHUNK_MAX_CHARS, DEFAULT_CHUNK_OVERLAP_CHARS),
            );
            for ch in chunks {
                to_insert.push(ChunkToInsert {
                    kb: kb.clone(),
                    id: entry.id.clone(),
                    content_hash: entry.content_hash.clone(),
                    chunk_idx: ch.chunk_index,
                    char_start: ch.char_start,
                    char_end: ch.char_end,
                    text: ch.text,
                });
            }
        }
        stats.chunks_embedded += embed_and_store_chunks(index, model_id, embedder, &to_insert)?;
    }

    if stats.chunks_embedded + stats.chunks_pruned >= 250 {
        index.checkpoint_wal();
    }
    Ok(stats)
}

fn prune_stale_chunks(
    index: &SqliteIndex,
    kb: &str,
    model_id: &str,
    expected_dim: usize,
) -> Result<usize, FesError> {
    let conn = index.connection();
    let expected_dim_i64 = i64::try_from(expected_dim).unwrap_or(0);
    let expected_blob_bytes = expected_dim_i64.saturating_mul(4);
    let deleted = conn
        .execute(
            "DELETE FROM idx_vec_chunk
             WHERE kb = ?1
               AND (
                 model_id != ?2
                 OR dim != ?3
                 OR LENGTH(vec_blob) != ?4
                 OR NOT EXISTS (
                   SELECT 1 FROM idx_entry e
                   WHERE e.kb = idx_vec_chunk.kb
                     AND e.id = idx_vec_chunk.id
                     AND e.content_hash = idx_vec_chunk.content_hash
                 )
               )",
            params![kb, model_id, expected_dim_i64, expected_blob_bytes],
        )
        .map_err(sql_err)?;
    Ok(deleted)
}

fn collect_pending_entries(
    index: &SqliteIndex,
    kb: &str,
    model_id: &str,
) -> Result<(Vec<PendingEntry>, usize), FesError> {
    let conn = index.connection();
    let mut stmt = conn
        .prepare(
            "SELECT e.id, e.content_hash, e.entry_type, e.title, e.summary, f.body_text,
                    (SELECT COUNT(*) FROM idx_vec_chunk v
                     WHERE v.kb = e.kb AND v.id = e.id
                       AND v.content_hash = e.content_hash AND v.model_id = ?2) AS chunk_cnt
             FROM idx_entry e
             JOIN idx_fts f ON f.rowid = e.entry_rowid
             WHERE e.kb = ?1
             ORDER BY e.entry_rowid ASC",
        )
        .map_err(sql_err)?;
    let rows = stmt
        .query_map(params![kb, model_id], |r| {
            Ok((
                PendingEntry {
                    id: r.get(0)?,
                    content_hash: r.get(1)?,
                    entry_type: r.get(2)?,
                    title: r.get(3)?,
                    summary: r.get(4)?,
                    body_text: r.get(5)?,
                },
                r.get::<_, i64>(6)?,
            ))
        })
        .map_err(sql_err)?;

    let mut pending = Vec::new();
    let mut skipped_chunks = 0usize;
    for row in rows {
        let (entry, existing_cnt) = row.map_err(sql_err)?;
        if existing_cnt > 0 {
            skipped_chunks += usize::try_from(existing_cnt).unwrap_or(0);
        } else {
            pending.push(entry);
        }
    }
    Ok((pending, skipped_chunks))
}

fn embed_and_store_chunks(
    index: &mut SqliteIndex,
    model_id: &str,
    embedder: &dyn Embedder,
    chunks: &[ChunkToInsert],
) -> Result<usize, FesError> {
    if chunks.is_empty() {
        return Ok(0);
    }
    let mut encoded: Vec<(&ChunkToInsert, Vec<u8>, usize)> = Vec::with_capacity(chunks.len());
    for batch in chunks.chunks(64) {
        let texts: Vec<&str> = batch.iter().map(|c| c.text.as_str()).collect();
        let embs = embedder.embed_passages(&texts)?;
        if embs.len() != batch.len() {
            return Err(FesError::new(
                ErrorCode::IndexError,
                format!(
                    "embedder returned {} vectors for {} chunks",
                    embs.len(),
                    batch.len()
                ),
            ));
        }
        for (chunk, mut emb) in batch.iter().zip(embs) {
            l2_normalize(&mut emb);
            let dim = emb.len();
            encoded.push((chunk, f32_slice_to_le_bytes(&emb), dim));
        }
    }

    let tx = index
        .conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sql_err)?;
    {
        let mut stmt = tx
            .prepare(
                "INSERT OR REPLACE INTO idx_vec_chunk (
                    kb, id, content_hash, chunk_idx, model_id, dim, char_start, char_end, vec_blob
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .map_err(sql_err)?;
        for (chunk, blob, dim) in &encoded {
            stmt.execute(params![
                chunk.kb,
                chunk.id,
                chunk.content_hash,
                i64::try_from(chunk.chunk_idx).unwrap_or(0),
                model_id,
                i64::try_from(*dim).unwrap_or(0),
                i64::try_from(chunk.char_start).unwrap_or(0),
                i64::try_from(chunk.char_end).unwrap_or(0),
                blob,
            ])
            .map_err(sql_err)?;
        }
    }
    tx.commit().map_err(sql_err)?;
    Ok(encoded.len())
}

/// Counts entries in `searched_kbs` lacking current `(content_hash, model_id)` rows in `idx_vec_chunk`.
pub fn find_unembedded_kbs(
    index: &SqliteIndex,
    searched_kbs: &[String],
    model_id: &str,
) -> Result<Vec<(String, usize)>, FesError> {
    let conn = index.connection();
    let mut stmt = conn
        .prepare_cached(
            "SELECT COUNT(*)
             FROM idx_entry e
             WHERE e.kb = ?1
               AND NOT EXISTS (
                 SELECT 1 FROM idx_vec_chunk v
                 WHERE v.kb = e.kb
                   AND v.id = e.id
                   AND v.content_hash = e.content_hash
                   AND v.model_id = ?2
               )",
        )
        .map_err(sql_err)?;
    let mut out = Vec::new();
    for kb in searched_kbs {
        let missing: i64 = stmt
            .query_row(params![kb, model_id], |r| r.get(0))
            .map_err(sql_err)?;
        if missing > 0 {
            out.push((kb.clone(), usize::try_from(missing).unwrap_or(0)));
        }
    }
    Ok(out)
}

/// Returns `true` if any current entry in `searched_kbs` has cached vectors for `model_id`.
pub fn has_any_embedded_chunks(
    index: &SqliteIndex,
    searched_kbs: &[String],
    model_id: &str,
) -> Result<bool, FesError> {
    if searched_kbs.is_empty() {
        return Ok(false);
    }
    let mut placeholders = Vec::with_capacity(searched_kbs.len());
    for i in 0..searched_kbs.len() {
        placeholders.push(format!("?{}", i + 2));
    }
    let sql = format!(
        "SELECT EXISTS(
             SELECT 1
             FROM idx_vec_chunk v
             JOIN idx_entry e
               ON e.kb = v.kb AND e.id = v.id AND e.content_hash = v.content_hash
             WHERE v.model_id = ?1
               AND v.kb IN ({})
         )",
        placeholders.join(", ")
    );
    let mut param_values: Vec<rusqlite::types::Value> = Vec::with_capacity(1 + searched_kbs.len());
    param_values.push(rusqlite::types::Value::from(model_id.to_owned()));
    for kb in searched_kbs {
        param_values.push(rusqlite::types::Value::from(kb.clone()));
    }
    let conn = index.connection();
    let mut stmt = conn.prepare(&sql).map_err(sql_err)?;
    let exists: i64 = stmt
        .query_row(rusqlite::params_from_iter(param_values), |r| r.get(0))
        .map_err(sql_err)?;
    Ok(exists != 0)
}

/// Fails fast with an actionable `SchemaMismatch` error if any current chunk in `searched_kbs`
/// has stored `idx_vec_chunk.dim` or `LENGTH(vec_blob)` disagreeing with `expected_dim`.
pub fn verify_stored_vector_dimensions(
    index: &SqliteIndex,
    searched_kbs: &[String],
    model_id: &str,
    expected_dim: usize,
) -> Result<(), FesError> {
    if searched_kbs.is_empty() || expected_dim == 0 {
        return Ok(());
    }
    let expected_i64 = i64::try_from(expected_dim).unwrap_or(0);
    let expected_bytes = expected_i64.saturating_mul(4);
    let mut placeholders = Vec::with_capacity(searched_kbs.len());
    for i in 0..searched_kbs.len() {
        placeholders.push(format!("?{}", i + 3));
    }
    let sql = format!(
        "SELECT v.kb, v.model_id, v.dim, LENGTH(v.vec_blob)
         FROM idx_vec_chunk v
         JOIN idx_entry e
           ON e.kb = v.kb AND e.id = v.id AND e.content_hash = v.content_hash
         WHERE (v.dim != ?1 OR LENGTH(v.vec_blob) != ?2)
           AND e.kb IN ({})
         ORDER BY v.kb ASC, v.id ASC
         LIMIT 1",
        placeholders.join(", ")
    );
    let mut param_values: Vec<rusqlite::types::Value> = Vec::with_capacity(2 + searched_kbs.len());
    param_values.push(rusqlite::types::Value::from(expected_i64));
    param_values.push(rusqlite::types::Value::from(expected_bytes));
    for kb in searched_kbs {
        param_values.push(rusqlite::types::Value::from(kb.clone()));
    }
    let conn = index.connection();
    let mut stmt = conn.prepare(&sql).map_err(sql_err)?;
    let mismatch: Option<(String, String, i64, i64)> = match stmt
        .query_row(rusqlite::params_from_iter(param_values), |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        }) {
        Ok(row) => Some(row),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(err) => return Err(sql_err(err)),
    };
    if let Some((kb, stored_model, stored_dim, stored_bytes)) = mismatch {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "vector dimension mismatch in KB '{kb}': stored idx_vec_chunk.dim={stored_dim} ({stored_bytes} bytes, model '{stored_model}') != active model '{model_id}' expected dim={expected_dim} ({expected_bytes} bytes)"
            ),
        )
        .with_suggestion(
            "Rebuild cached embeddings with `fes sync --embed` to regenerate vectors for the active model.",
        ));
    }
    Ok(())
}

/// Performs pure-Rust exact cosine dot-product scan over L2-normalized vectors in `idx_vec_chunk`,
/// strictly scoped to `searched_kbs` and current `idx_entry.content_hash` + `model_id`.
pub fn search_cosine_chunks(
    index: &SqliteIndex,
    searched_kbs: &[String],
    model_id: &str,
    query_vec: &[f32],
) -> Result<Vec<SemanticEntryHit>, FesError> {
    if searched_kbs.is_empty() || query_vec.is_empty() {
        return Ok(Vec::new());
    }
    verify_stored_vector_dimensions(index, searched_kbs, model_id, query_vec.len())?;
    let mut placeholders = Vec::with_capacity(searched_kbs.len());
    for i in 0..searched_kbs.len() {
        placeholders.push(format!("?{}", i + 2));
    }
    let sql = format!(
        "SELECT e.entry_rowid, v.char_start, v.char_end, v.vec_blob, v.dim, e.kb
         FROM idx_vec_chunk v
         JOIN idx_entry e
           ON e.kb = v.kb AND e.id = v.id AND e.content_hash = v.content_hash
         WHERE v.model_id = ?1 AND e.kb IN ({})",
        placeholders.join(", ")
    );
    let conn = index.connection();
    let mut stmt = conn.prepare(&sql).map_err(sql_err)?;
    let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(1 + searched_kbs.len());
    params_vec.push(&model_id);
    for kb in searched_kbs {
        params_vec.push(kb);
    }

    let rows = stmt
        .query_map(rusqlite::params_from_iter(params_vec), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Vec<u8>>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(sql_err)?;

    let mut best_by_entry: HashMap<i64, SemanticEntryHit> = HashMap::new();
    for row in rows {
        let (entry_rowid, c_start, c_end, blob, stored_dim, kb) = row.map_err(sql_err)?;
        let Some(cos_sim) = dot_product_le_bytes(query_vec, &blob) else {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "vector blob length mismatch in KB '{kb}': stored dim={stored_dim} ({} bytes) != expected dim={} ({} bytes) for model '{model_id}'",
                    blob.len(),
                    query_vec.len(),
                    query_vec.len() * 4
                ),
            )
            .with_suggestion(
                "Rebuild cached embeddings with `fes sync --embed` to regenerate vectors for the active model.",
            ));
        };
        let char_start = usize::try_from(c_start).unwrap_or(0);
        let char_end = usize::try_from(c_end).unwrap_or(0);
        best_by_entry
            .entry(entry_rowid)
            .and_modify(|cur| {
                cur.chunk_count += 1;
                if cos_sim > cur.cos_sim {
                    cur.cos_sim = cos_sim;
                    cur.char_start = char_start;
                    cur.char_end = char_end;
                }
            })
            .or_insert(SemanticEntryHit {
                entry_rowid,
                cos_sim,
                char_start,
                char_end,
                chunk_count: 1,
            });
    }

    let mut ranked: Vec<SemanticEntryHit> = best_by_entry.into_values().collect();
    ranked.sort_by(|a, b| {
        b.cos_sim
            .total_cmp(&a.cos_sim)
            .then_with(|| a.entry_rowid.cmp(&b.entry_rowid))
    });
    Ok(ranked)
}

#[cfg(test)]
mod tests {
    use super::{search_cosine_chunks, sync_kb_embeddings, verify_stored_vector_dimensions};
    use crate::schema_sql::SqliteIndex;
    use crate::semantic_embed::Embedder;
    use crate::sync::KbDiskSource;
    use crate::vec_chunker::f32_slice_to_le_bytes;
    use fes2_model::{render_init_kb_yaml, ErrorCode, FesError, InitTemplate, KbSchema};
    use fes2_patch::{create_entry_markdown, NewEntrySpec};
    use rusqlite::params;
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    struct ConstDimEmbedder {
        model_id: &'static str,
        dim: usize,
    }

    impl Embedder for ConstDimEmbedder {
        fn model_id(&self) -> &str {
            self.model_id
        }

        fn dim(&self) -> usize {
            self.dim
        }

        fn embed_passages(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, FesError> {
            Ok(texts.iter().map(|_| vec![1.0_f32; self.dim]).collect())
        }

        fn embed_query(&self, _text: &str) -> Result<Vec<f32>, FesError> {
            Ok(vec![1.0_f32; self.dim])
        }
    }

    #[test]
    fn vector_dimension_mismatch_fails_fast_with_rebuild_suggestion_and_heals_on_sync(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let root = tmp.path();
        let kb_yaml = render_init_kb_yaml("vecs", InitTemplate::Notes);
        std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
        let schema = KbSchema::parse_yaml(&kb_yaml)?;
        std::fs::write(
            root.join("doc-1.md"),
            create_entry_markdown(&NewEntrySpec {
                id: "doc-1",
                title: "Vector Test",
                entry_type: "note",
                summary: None,
                tags: &[],
                fields: &BTreeMap::new(),
                body: "Body for vector dimension mismatch test.",
            }),
        )?;

        let mut idx = SqliteIndex::open_in_memory()?;
        idx.sync_kb(&KbDiskSource {
            kb_name: "vecs",
            root_dir: root,
            schema: &schema,
            schema_raw: &kb_yaml,
        })?;

        let emb4 = ConstDimEmbedder {
            model_id: "test-model",
            dim: 4,
        };
        let st1 = sync_kb_embeddings(&mut idx, &["vecs".to_owned()], &emb4)?;
        assert_eq!(st1.entries_embedded, 1);

        // Querying with an 8-dim vector fails fast with SchemaMismatch + `fes sync --embed` hint.
        let Err(err_verify) =
            verify_stored_vector_dimensions(&idx, &["vecs".to_owned()], "test-model", 8)
        else {
            return Err("expected SchemaMismatch from verify_stored_vector_dimensions".into());
        };
        assert_eq!(err_verify.code, ErrorCode::SchemaMismatch);
        assert!(err_verify
            .suggestion()
            .is_some_and(|s| s.contains("fes sync --embed")));

        let Err(err_scan) =
            search_cosine_chunks(&idx, &["vecs".to_owned()], "test-model", &[0.5_f32; 8])
        else {
            return Err("expected SchemaMismatch from search_cosine_chunks".into());
        };
        assert_eq!(err_scan.code, ErrorCode::SchemaMismatch);
        assert!(err_scan
            .suggestion()
            .is_some_and(|s| s.contains("fes sync --embed")));

        // Corrupting vec_blob byte length while leaving dim=8 fails fast in BOTH
        // verify_stored_vector_dimensions and search_cosine_chunks instead of silently skipping.
        idx.connection().execute(
            "UPDATE idx_vec_chunk SET dim = 8, vec_blob = ?1 WHERE kb = 'vecs'",
            params![f32_slice_to_le_bytes(&[1.0_f32; 4])],
        )?;
        let Err(err_verify_blob) =
            verify_stored_vector_dimensions(&idx, &["vecs".to_owned()], "test-model", 8)
        else {
            return Err(
                "expected SchemaMismatch from verify_stored_vector_dimensions on truncated blob"
                    .into(),
            );
        };
        assert_eq!(err_verify_blob.code, ErrorCode::SchemaMismatch);
        let Err(err_blob) =
            search_cosine_chunks(&idx, &["vecs".to_owned()], "test-model", &[0.5_f32; 8])
        else {
            return Err("expected SchemaMismatch on corrupt blob length".into());
        };
        assert_eq!(err_blob.code, ErrorCode::SchemaMismatch);

        // Running sync_kb_embeddings with the 8-dim model prunes mismatched dim rows and heals.
        let emb8 = ConstDimEmbedder {
            model_id: "test-model",
            dim: 8,
        };
        let st2 = sync_kb_embeddings(&mut idx, &["vecs".to_owned()], &emb8)?;
        assert_eq!(st2.entries_embedded, 1);
        assert!(st2.chunks_pruned >= 1);
        let hits = search_cosine_chunks(&idx, &["vecs".to_owned()], "test-model", &[0.5_f32; 8])?;
        assert_eq!(hits.len(), 1);
        Ok(())
    }
}
