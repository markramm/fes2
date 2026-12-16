use crate::bench_fts::{sqlite_disk_bytes, sync_all_kbs, to_query_request, KB_NAMES};
use crate::corpus::mutate_10_entries;
use crate::embed_cache::{f32_slice_as_le_bytes, CachedPassage};
use crate::metrics::{
    compute_ndcg_at_k, compute_recall_at_k, summarize_backend, verdict_str, BackendSummary,
    QueryMetricsRow,
};
use crate::queries::EvalQuery;
use fastembed::TextEmbedding;
use fes2_index::{
    FtsSearchBackend, LexicalCandidate, LexicalSearchResult, QueryPlanner, SearchBackend,
    SqliteIndex,
};
use fes2_model::{ErrorCode, FesError, MatchVerdict, ReadScope};
use rusqlite::params;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Once;
use std::time::Instant;

static SQLITE_VEC_INIT: Once = Once::new();

pub fn register_sqlite_vec_once() {
    SQLITE_VEC_INIT.call_once(|| {
        #[allow(unsafe_code)]
        unsafe {
            rusqlite::ffi::sqlite3_auto_extension(Some(std::mem::transmute::<
                *const (),
                unsafe extern "C" fn(
                    *mut rusqlite::ffi::sqlite3,
                    *mut *mut std::os::raw::c_char,
                    *const rusqlite::ffi::sqlite3_api_routines,
                ) -> std::os::raw::c_int,
            >(
                sqlite_vec::sqlite3_vec_init as *const (),
            )));
        }
    });
}

pub fn embed_query(
    embedder: &RefCell<&mut TextEmbedding>,
    text: &str,
) -> Result<Vec<f32>, FesError> {
    let mut emb_ref = embedder
        .try_borrow_mut()
        .map_err(|_| FesError::new(ErrorCode::IndexError, "embedder borrow conflict"))?;
    let mut vecs = emb_ref
        .embed(vec![text], None)
        .map_err(|e| FesError::new(ErrorCode::IndexError, format!("embed query: {e}")))?;
    vecs.pop()
        .ok_or_else(|| FesError::new(ErrorCode::IndexError, "empty embedding output"))
}

pub fn copy_sqlite_db(src: &Path, dst: &Path) -> Result<(), String> {
    for ext in ["db", "db-wal", "db-shm"] {
        let p = dst.with_extension(ext);
        if p.exists() {
            let _ = fs::remove_file(p);
        }
    }
    fs::copy(src, dst).map_err(|e| format!("copy sqlite db: {e}"))?;
    Ok(())
}

pub fn rrf_fuse_candidates(
    lex: &[LexicalCandidate],
    sem: &[(i64, f64)],
    tau_cos: f64,
    allow_relaxed_lex: bool,
    relaxed_or: bool,
) -> (Vec<LexicalCandidate>, bool) {
    let mut rrf_scores: HashMap<i64, f64> = HashMap::new();
    let mut expr_map: HashMap<i64, String> = HashMap::new();
    let use_lex = !relaxed_or || allow_relaxed_lex;
    if use_lex {
        for (rank, cand) in lex.iter().enumerate() {
            *rrf_scores.entry(cand.entry_rowid).or_insert(0.0) += 1.0 / (60.0 + (rank + 1) as f64);
            expr_map
                .entry(cand.entry_rowid)
                .or_insert_with(|| cand.fts_expr.clone());
        }
    }
    let mut sem_kept = 0usize;
    for (rank, &(rowid, cos_sim)) in sem.iter().enumerate() {
        if cos_sim < tau_cos {
            continue;
        }
        sem_kept += 1;
        *rrf_scores.entry(rowid).or_insert(0.0) += 1.0 / (60.0 + (rank + 1) as f64);
    }
    let mut merged: Vec<LexicalCandidate> = rrf_scores
        .into_iter()
        .map(|(entry_rowid, score)| LexicalCandidate {
            entry_rowid,
            score,
            fts_expr: expr_map.remove(&entry_rowid).unwrap_or_default(),
        })
        .collect();
    merged.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.entry_rowid.cmp(&b.entry_rowid))
    });
    let effective_relaxed = relaxed_or && use_lex && sem_kept == 0;
    (merged, effective_relaxed)
}

struct SqliteVecHybridBackend<'a> {
    embedder: RefCell<&'a mut TextEmbedding>,
    tau_cos: f64,
    allow_relaxed_lex: bool,
}

impl SearchBackend for SqliteVecHybridBackend<'_> {
    fn search_lexical(
        &self,
        index: &SqliteIndex,
        searched_kbs: &[String],
        query_text: &str,
    ) -> Result<LexicalSearchResult, FesError> {
        let lex = FtsSearchBackend.search_lexical(index, searched_kbs, query_text)?;
        let q_vec = embed_query(&self.embedder, query_text)?;
        let q_bytes = f32_slice_as_le_bytes(&q_vec);
        let conn = index.connection();
        let mut stmt = conn
            .prepare(
                "SELECT c.entry_rowid, v.distance
                 FROM idx_vec v
                 JOIN idx_vec_chunk c ON c.vec_rowid = v.rowid
                 WHERE v.embedding MATCH ?1 AND k = 120
                 ORDER BY v.distance ASC",
            )
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
        let rows = stmt
            .query_map(params![q_bytes], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?))
            })
            .map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;

        let mut best_by_entry: HashMap<i64, f64> = HashMap::new();
        for row in rows {
            let (entry_rowid, dist) =
                row.map_err(|e| FesError::new(ErrorCode::IndexError, e.to_string()))?;
            let cos_sim = 1.0 - dist;
            best_by_entry
                .entry(entry_rowid)
                .and_modify(|s| *s = s.max(cos_sim))
                .or_insert(cos_sim);
        }
        let mut sem_ranked: Vec<(i64, f64)> = best_by_entry.into_iter().collect();
        sem_ranked.sort_by(|a, b| b.1.total_cmp(&a.1));

        let (candidates, relaxed_or) = rrf_fuse_candidates(
            &lex.candidates,
            &sem_ranked,
            self.tau_cos,
            self.allow_relaxed_lex,
            lex.relaxed_or,
        );
        Ok(LexicalSearchResult {
            candidates,
            relaxed_or,
        })
    }
}

pub struct B1BenchPaths<'a> {
    pub corpus_root: &'a Path,
    pub base_db_path: &'a Path,
    pub b1_db_path: &'a Path,
}

pub fn run_candidate_b1_sqlite_vec(
    paths: &B1BenchPaths<'_>,
    passages: &[CachedPassage],
    build_timings: (f64, f64),
    embedder: &mut TextEmbedding,
    queries: &[EvalQuery],
) -> Result<(BackendSummary, Vec<QueryMetricsRow>), String> {
    register_sqlite_vec_once();
    copy_sqlite_db(paths.base_db_path, paths.b1_db_path)?;
    let mut index =
        SqliteIndex::open(paths.b1_db_path).map_err(|e| format!("open b1 db: {}", e.message))?;
    let vec_insert_ms = insert_vec0_rows(&mut index, passages)?;
    let disk_bytes = sqlite_disk_bytes(paths.b1_db_path);
    let rows = run_vec0_queries(&index, embedder, queries)?;

    mutate_10_entries(paths.corpus_root, 2)?;
    let inc_ms = update_10_vec0(&mut index, paths.corpus_root, passages, embedder)?;
    let summary = summarize_backend(
        "Candidate B1: SQLite FTS5 + sqlite-vec (vec0) + ONNX",
        (build_timings.0, build_timings.1, vec_insert_ms),
        inc_ms,
        disk_bytes,
        &rows,
    );
    Ok((summary, rows))
}

fn insert_vec0_rows(index: &mut SqliteIndex, passages: &[CachedPassage]) -> Result<f64, String> {
    let t_ins = Instant::now();
    {
        let conn = index.connection();
        conn.execute_batch(
            "DROP TABLE IF EXISTS idx_vec;
             DROP TABLE IF EXISTS idx_vec_chunk;
             CREATE VIRTUAL TABLE idx_vec USING vec0(embedding float[384] distance_metric=cosine);
             CREATE TABLE idx_vec_chunk (vec_rowid INTEGER PRIMARY KEY, entry_rowid INTEGER NOT NULL);",
        )
        .map_err(|e| format!("create vec0: {e}"))?;

        conn.execute_batch("BEGIN IMMEDIATE;")
            .map_err(|e| format!("begin b1: {e}"))?;
        let mut ins_vec = conn
            .prepare("INSERT INTO idx_vec (rowid, embedding) VALUES (?1, ?2)")
            .map_err(|e| format!("prep vec: {e}"))?;
        let mut ins_map = conn
            .prepare("INSERT INTO idx_vec_chunk (vec_rowid, entry_rowid) VALUES (?1, ?2)")
            .map_err(|e| format!("prep map: {e}"))?;
        for p in passages {
            let rid = p.vec_id as i64;
            let bytes = f32_slice_as_le_bytes(&p.embedding);
            ins_vec
                .execute(params![rid, bytes])
                .map_err(|e| format!("ins vec: {e}"))?;
            ins_map
                .execute(params![rid, p.entry_rowid])
                .map_err(|e| format!("ins map: {e}"))?;
        }
        drop(ins_vec);
        drop(ins_map);
        conn.execute_batch("COMMIT;")
            .map_err(|e| format!("commit b1: {e}"))?;
    }
    index.checkpoint_wal();
    Ok(t_ins.elapsed().as_secs_f64() * 1000.0)
}

fn run_vec0_queries(
    index: &SqliteIndex,
    embedder: &mut TextEmbedding,
    queries: &[EvalQuery],
) -> Result<Vec<QueryMetricsRow>, String> {
    let scope = ReadScope::from_kbs(KB_NAMES);
    let backend = SqliteVecHybridBackend {
        embedder: RefCell::new(embedder),
        tau_cos: 0.38,
        allow_relaxed_lex: false,
    };
    let planner = QueryPlanner::new(backend);
    let mut rows = Vec::with_capacity(queries.len());
    for q in queries {
        let req = to_query_request(q)?;
        let t0 = Instant::now();
        let out = planner
            .execute_query(index, "bench-28k", &scope, &req)
            .map_err(|e| format!("b1 query {}: {}", q.id, e.message))?;
        let latency_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let ranked_refs: Vec<String> = out.hits.iter().map(|h| h.entry_ref.clone()).collect();
        rows.push(QueryMetricsRow {
            query_id: q.id.clone(),
            category: q.category,
            latency_ms,
            recall_at_10: compute_recall_at_k(&ranked_refs, &q.qrels, 10),
            ndcg_at_10: compute_ndcg_at_k(&ranked_refs, &q.qrels, 10),
            predicted_none: out.match_verdict == MatchVerdict::None,
            expected_none: q.qrels.is_empty(),
            verdict: verdict_str(out.match_verdict).to_owned(),
            top_score: out.hits.first().and_then(|h| h.score),
            hits_returned: ranked_refs.len(),
        });
    }
    Ok(rows)
}

fn update_10_vec0(
    index: &mut SqliteIndex,
    corpus_root: &Path,
    passages: &[CachedPassage],
    embedder: &mut TextEmbedding,
) -> Result<f64, String> {
    let t_inc = Instant::now();
    let _ = sync_all_kbs(index, corpus_root)?;
    let sample_texts: Vec<&str> = passages.iter().take(10).map(|p| p.text.as_str()).collect();
    let new_embs = embedder
        .embed(sample_texts, None)
        .map_err(|e| format!("inc embed: {e}"))?;
    {
        let conn = index.connection();
        conn.execute_batch("BEGIN IMMEDIATE;")
            .map_err(|e| format!("inc begin: {e}"))?;
        for (i, emb) in new_embs.iter().enumerate() {
            let rid = (i + 1) as i64;
            conn.execute("DELETE FROM idx_vec WHERE rowid = ?1", params![rid])
                .map_err(|e| format!("inc del: {e}"))?;
            conn.execute(
                "INSERT INTO idx_vec (rowid, embedding) VALUES (?1, ?2)",
                params![rid, f32_slice_as_le_bytes(emb)],
            )
            .map_err(|e| format!("inc ins: {e}"))?;
        }
        conn.execute_batch("COMMIT;")
            .map_err(|e| format!("inc commit: {e}"))?;
    }
    index.checkpoint_wal();
    Ok(t_inc.elapsed().as_secs_f64() * 1000.0)
}
