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
    let mut stats = VecSyncStats::default();

    for kb in kb_names {
        stats.chunks_pruned += prune_stale_chunks(index, kb, model_id)?;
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

fn prune_stale_chunks(index: &SqliteIndex, kb: &str, model_id: &str) -> Result<usize, FesError> {
    let conn = index.connection();
    let deleted = conn
        .execute(
            "DELETE FROM idx_vec_chunk
             WHERE kb = ?1
               AND (
                 model_id != ?2
                 OR NOT EXISTS (
                   SELECT 1 FROM idx_entry e
                   WHERE e.kb = idx_vec_chunk.kb
                     AND e.id = idx_vec_chunk.id
                     AND e.content_hash = idx_vec_chunk.content_hash
                 )
               )",
            params![kb, model_id],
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
    let mut placeholders = Vec::with_capacity(searched_kbs.len());
    for i in 0..searched_kbs.len() {
        placeholders.push(format!("?{}", i + 2));
    }
    let sql = format!(
        "SELECT e.entry_rowid, v.char_start, v.char_end, v.vec_blob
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
            ))
        })
        .map_err(sql_err)?;

    let mut best_by_entry: HashMap<i64, SemanticEntryHit> = HashMap::new();
    for row in rows {
        let (entry_rowid, c_start, c_end, blob) = row.map_err(sql_err)?;
        let Some(cos_sim) = dot_product_le_bytes(query_vec, &blob) else {
            continue;
        };
        let char_start = usize::try_from(c_start).unwrap_or(0);
        let char_end = usize::try_from(c_end).unwrap_or(0);
        best_by_entry
            .entry(entry_rowid)
            .and_modify(|cur| {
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
