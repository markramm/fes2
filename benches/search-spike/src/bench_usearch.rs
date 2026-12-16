use crate::bench_fts::{sqlite_disk_bytes, sync_all_kbs, to_query_request, KB_NAMES};
use crate::bench_vec::{copy_sqlite_db, embed_query, rrf_fuse_candidates};
use crate::corpus::mutate_10_entries;
use crate::embed_cache::{build_truncated_ablation_vectors, CachedPassage, EMBED_DIM};
use crate::metrics::{
    compute_ndcg_at_k, compute_recall_at_k, summarize_backend, verdict_str, BackendSummary,
    QueryCategory, QueryMetricsRow,
};
use crate::queries::EvalQuery;
use fastembed::TextEmbedding;
use fes2_index::{
    FtsSearchBackend, LexicalCandidate, LexicalSearchResult, QueryPlanner, SearchBackend,
    SqliteIndex,
};
use fes2_model::{ErrorCode, FesError, MatchVerdict, ReadScope};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Instant;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalibrationRow {
    pub tau_cos: f64,
    pub semantic_match_none_acc: f64,
    pub semantic_fpr: f64,
    pub semantic_positive_recall_at_10: f64,
    pub hybrid_match_none_acc: f64,
    pub hybrid_fpr: f64,
    pub hybrid_positive_recall_at_10: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkingAblation {
    pub deep_passage_count: usize,
    pub truncated_500_recall_at_10: f64,
    pub truncated_500_ndcg_at_10: f64,
    pub whole_entry_recall_at_10: f64,
    pub whole_entry_ndcg_at_10: f64,
}

pub struct UsearchHybridBackend<'a> {
    pub embedder: RefCell<&'a mut TextEmbedding>,
    pub hnsw: &'a usearch::Index,
    pub vec_to_entry: &'a HashMap<u64, i64>,
    pub tau_cos: f64,
    pub allow_relaxed_lex: bool,
    pub semantic_only: bool,
    pub use_exact: bool,
}

impl SearchBackend for UsearchHybridBackend<'_> {
    fn search_lexical(
        &self,
        index: &SqliteIndex,
        searched_kbs: &[String],
        query_text: &str,
    ) -> Result<LexicalSearchResult, FesError> {
        let lex = if self.semantic_only {
            LexicalSearchResult::default()
        } else {
            FtsSearchBackend.search_lexical(index, searched_kbs, query_text)?
        };
        let q_vec = embed_query(&self.embedder, query_text)?;
        let sem_ranked =
            search_usearch_entries(self.hnsw, self.vec_to_entry, &q_vec, 120, self.use_exact)
                .map_err(|e| FesError::new(ErrorCode::IndexError, e))?;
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

pub fn build_usearch_index(
    passages: &[CachedPassage],
    hnsw_path: &Path,
) -> Result<(usearch::Index, HashMap<u64, i64>, f64), String> {
    let t0 = Instant::now();
    let idx = usearch::Index::new(&usearch::IndexOptions {
        dimensions: EMBED_DIM,
        metric: usearch::MetricKind::Cos,
        quantization: usearch::ScalarKind::F32,
        connectivity: 32,
        expansion_add: 256,
        expansion_search: 256,
        multi: false,
    })
    .map_err(|e| format!("new usearch: {e}"))?;
    idx.reserve(passages.len() + 64)
        .map_err(|e| format!("reserve usearch: {e}"))?;
    let mut vec_to_entry = HashMap::with_capacity(passages.len());
    for p in passages {
        idx.add(p.vec_id, &p.embedding)
            .map_err(|e| format!("add usearch: {e}"))?;
        vec_to_entry.insert(p.vec_id, p.entry_rowid);
    }
    idx.save(&hnsw_path.to_string_lossy())
        .map_err(|e| format!("save usearch: {e}"))?;
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok((idx, vec_to_entry, ms))
}

pub fn search_usearch_entries(
    hnsw: &usearch::Index,
    vec_to_entry: &HashMap<u64, i64>,
    q_vec: &[f32],
    top_k_passages: usize,
    use_exact: bool,
) -> Result<Vec<(i64, f64)>, String> {
    let matches = if use_exact {
        hnsw.exact_search(q_vec, top_k_passages)
    } else {
        hnsw.search(q_vec, top_k_passages)
    }
    .map_err(|e| format!("usearch search: {e}"))?;
    let mut best_by_entry: HashMap<i64, f64> = HashMap::new();
    for (key, dist) in matches.keys.iter().zip(matches.distances.iter()) {
        if let Some(&entry_rowid) = vec_to_entry.get(key) {
            let cos_sim = 1.0 - f64::from(*dist);
            best_by_entry
                .entry(entry_rowid)
                .and_modify(|s| *s = s.max(cos_sim))
                .or_insert(cos_sim);
        }
    }
    let mut ranked: Vec<(i64, f64)> = best_by_entry.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    Ok(ranked)
}

pub struct B2BenchPaths<'a> {
    pub corpus_root: &'a Path,
    pub base_db_path: &'a Path,
    pub b2_db_path: &'a Path,
    pub hnsw_path: &'a Path,
}

pub type UsearchBenchOutput = (
    BackendSummary,
    Vec<QueryMetricsRow>,
    usearch::Index,
    HashMap<u64, i64>,
);

pub fn run_candidate_b2_usearch(
    paths: &B2BenchPaths<'_>,
    passages: &[CachedPassage],
    build_timings: (f64, f64),
    embedder: &mut TextEmbedding,
    queries: &[EvalQuery],
) -> Result<UsearchBenchOutput, String> {
    let corpus_root = paths.corpus_root;
    let base_db_path = paths.base_db_path;
    let b2_db_path = paths.b2_db_path;
    let hnsw_path = paths.hnsw_path;
    copy_sqlite_db(base_db_path, b2_db_path)?;
    let mut index =
        SqliteIndex::open(b2_db_path).map_err(|e| format!("open b2 db: {}", e.message))?;
    let (hnsw, vec_to_entry, vec_insert_ms) = build_usearch_index(passages, hnsw_path)?;
    let hnsw_bytes = fs::metadata(hnsw_path).map(|m| m.len()).unwrap_or(0);
    let disk_bytes = sqlite_disk_bytes(b2_db_path) + hnsw_bytes;

    let scope = ReadScope::from_kbs(KB_NAMES);
    let mut rows = Vec::with_capacity(queries.len());
    {
        let backend = UsearchHybridBackend {
            embedder: RefCell::new(embedder),
            hnsw: &hnsw,
            vec_to_entry: &vec_to_entry,
            tau_cos: 0.38,
            allow_relaxed_lex: false,
            semantic_only: false,
            use_exact: false,
        };
        let planner = QueryPlanner::new(backend);
        for q in queries {
            let req = to_query_request(q)?;
            let t0 = Instant::now();
            let out = planner
                .execute_query(&index, "bench-28k", &scope, &req)
                .map_err(|e| format!("b2 query {}: {}", q.id, e.message))?;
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
    }

    mutate_10_entries(corpus_root, 3)?;
    let t_inc = Instant::now();
    let _ = sync_all_kbs(&mut index, corpus_root)?;
    let sample_texts: Vec<&str> = passages.iter().take(10).map(|p| p.text.as_str()).collect();
    let new_embs = embedder
        .embed(sample_texts, None)
        .map_err(|e| format!("b2 inc embed: {e}"))?;
    for (i, emb) in new_embs.iter().enumerate() {
        let key = (i + 1) as u64;
        let _ = hnsw.remove(key);
        hnsw.add(key, emb).map_err(|e| format!("b2 inc add: {e}"))?;
    }
    hnsw.save(&hnsw_path.to_string_lossy())
        .map_err(|e| format!("b2 inc save: {e}"))?;
    let inc_ms = t_inc.elapsed().as_secs_f64() * 1000.0;

    let summary = summarize_backend(
        "Candidate B2: SQLite FTS5 + usearch (HNSW) + ONNX",
        (build_timings.0, build_timings.1, vec_insert_ms),
        inc_ms,
        disk_bytes,
        &rows,
    );
    Ok((summary, rows, hnsw, vec_to_entry))
}

pub fn run_calibration_sweep(
    db_path: &Path,
    hnsw: &usearch::Index,
    vec_to_entry: &HashMap<u64, i64>,
    embedder: &mut TextEmbedding,
    queries: &[EvalQuery],
) -> Result<Vec<CalibrationRow>, String> {
    let index = SqliteIndex::open(db_path).map_err(|e| format!("open sweep db: {}", e.message))?;
    let scope = ReadScope::from_kbs(KB_NAMES);
    let q_texts: Vec<&str> = queries.iter().map(|q| q.text.as_str()).collect();
    let q_embs = embedder
        .embed(q_texts, None)
        .map_err(|e| format!("sweep embed queries: {e}"))?;

    let mut precomputed_sem = Vec::with_capacity(queries.len());
    let mut precomputed_lex = Vec::with_capacity(queries.len());
    for (q, q_vec) in queries.iter().zip(q_embs.iter()) {
        let sem = search_usearch_entries(hnsw, vec_to_entry, q_vec, 120, true)?;
        let lex = FtsSearchBackend
            .search_lexical(&index, &scope.kbs(), &q.text)
            .map_err(|e| format!("sweep lex {}: {}", q.id, e.message))?;
        precomputed_sem.push(sem);
        precomputed_lex.push(lex);
    }

    let mut sweep = Vec::new();
    for tau in [0.25, 0.30, 0.35, 0.38, 0.40, 0.45, 0.50, 0.55] {
        let pre = (precomputed_lex.as_slice(), precomputed_sem.as_slice());
        let (sem_acc, sem_fpr, sem_rec) =
            eval_sweep_point(&index, &scope, queries, pre, tau, true)?;
        let (hyb_acc, hyb_fpr, hyb_rec) =
            eval_sweep_point(&index, &scope, queries, pre, tau, false)?;
        sweep.push(CalibrationRow {
            tau_cos: tau,
            semantic_match_none_acc: sem_acc,
            semantic_fpr: sem_fpr,
            semantic_positive_recall_at_10: sem_rec,
            hybrid_match_none_acc: hyb_acc,
            hybrid_fpr: hyb_fpr,
            hybrid_positive_recall_at_10: hyb_rec,
        });
    }
    Ok(sweep)
}

type PrecomputedLegs<'a> = (&'a [LexicalSearchResult], &'a [Vec<(i64, f64)>]);

fn eval_sweep_point(
    index: &SqliteIndex,
    scope: &ReadScope,
    queries: &[EvalQuery],
    pre: PrecomputedLegs<'_>,
    tau_cos: f64,
    semantic_only: bool,
) -> Result<(f64, f64, f64), String> {
    let (lex_all, sem_all) = pre;
    let mut neg_total = 0usize;
    let mut neg_ok = 0usize;
    let mut pos_rec_sum = 0.0;
    let mut pos_total = 0usize;

    for idx in 0..queries.len() {
        let q = &queries[idx];
        let (cands, relaxed) = if semantic_only {
            rrf_fuse_candidates(&[], &sem_all[idx], tau_cos, false, false)
        } else {
            rrf_fuse_candidates(
                &lex_all[idx].candidates,
                &sem_all[idx],
                tau_cos,
                false,
                lex_all[idx].relaxed_or,
            )
        };
        let planner = QueryPlanner::new(PrecomputedBackend {
            candidates: cands,
            relaxed_or: relaxed,
        });
        let req = to_query_request(q)?;
        let out = planner
            .execute_query(index, "bench-28k", scope, &req)
            .map_err(|e| format!("sweep query {}: {}", q.id, e.message))?;
        let refs: Vec<String> = out.hits.iter().map(|h| h.entry_ref.clone()).collect();
        if q.category == QueryCategory::TrueNegative {
            neg_total += 1;
            if out.match_verdict == MatchVerdict::None {
                neg_ok += 1;
            }
        } else {
            pos_total += 1;
            pos_rec_sum += compute_recall_at_k(&refs, &q.qrels, 10);
        }
    }
    let acc = if neg_total == 0 {
        1.0
    } else {
        neg_ok as f64 / neg_total as f64
    };
    let rec = if pos_total == 0 {
        0.0
    } else {
        pos_rec_sum / pos_total as f64
    };
    Ok((acc, 1.0 - acc, rec))
}

struct PrecomputedBackend {
    candidates: Vec<LexicalCandidate>,
    relaxed_or: bool,
}

impl SearchBackend for PrecomputedBackend {
    fn search_lexical(
        &self,
        _index: &SqliteIndex,
        _searched_kbs: &[String],
        _query_text: &str,
    ) -> Result<LexicalSearchResult, FesError> {
        Ok(LexicalSearchResult {
            candidates: self.candidates.clone(),
            relaxed_or: self.relaxed_or,
        })
    }
}

pub fn run_chunking_ablation(
    db_path: &Path,
    passages: &[CachedPassage],
    hnsw: &usearch::Index,
    vec_to_entry: &HashMap<u64, i64>,
    embedder: &mut TextEmbedding,
    queries: &[EvalQuery],
) -> Result<ChunkingAblation, String> {
    let index = SqliteIndex::open(db_path).map_err(|e| format!("ablation db: {}", e.message))?;
    let trunc_vecs: HashMap<i64, Vec<f32>> = build_truncated_ablation_vectors(&index, embedder)?
        .into_iter()
        .collect();
    let trunc_idx = usearch::Index::new(&usearch::IndexOptions {
        dimensions: EMBED_DIM,
        metric: usearch::MetricKind::Cos,
        quantization: usearch::ScalarKind::F32,
        connectivity: 16,
        expansion_add: 64,
        expansion_search: 32,
        multi: false,
    })
    .map_err(|e| format!("trunc usearch: {e}"))?;
    trunc_idx
        .reserve(passages.len() + 8)
        .map_err(|e| format!("trunc reserve: {e}"))?;
    let mut trunc_map = HashMap::with_capacity(passages.len());
    for p in passages {
        if let Some(t_vec) = trunc_vecs.get(&p.entry_rowid) {
            if p.chunk_idx == 0 {
                trunc_idx
                    .add(p.vec_id, t_vec)
                    .map_err(|e| format!("trunc add: {e}"))?;
                trunc_map.insert(p.vec_id, p.entry_rowid);
            }
        } else {
            trunc_idx
                .add(p.vec_id, &p.embedding)
                .map_err(|e| format!("trunc bg add: {e}"))?;
            trunc_map.insert(p.vec_id, p.entry_rowid);
        }
    }

    let deep_queries: Vec<&EvalQuery> = queries.iter().filter(|q| q.deep_passage).collect();
    let scope = ReadScope::from_kbs(KB_NAMES);
    let mut whole_rec = 0.0;
    let mut whole_ndcg = 0.0;
    let mut trunc_rec = 0.0;
    let mut trunc_ndcg = 0.0;

    for q in &deep_queries {
        let q_vec = embedder
            .embed(vec![q.text.as_str()], None)
            .map_err(|e| format!("ablation q embed: {e}"))?
            .pop()
            .ok_or_else(|| "empty ablation query vec".to_owned())?;
        let whole_sem = search_usearch_entries(hnsw, vec_to_entry, &q_vec, 120, true)?;
        let (w_cands, _) = rrf_fuse_candidates(&[], &whole_sem, 0.25, false, false);
        let w_out = QueryPlanner::new(PrecomputedBackend {
            candidates: w_cands,
            relaxed_or: false,
        })
        .execute_query(&index, "bench-28k", &scope, &to_query_request(q)?)
        .map_err(|e| format!("ablation whole {}: {}", q.id, e.message))?;
        let w_refs: Vec<String> = w_out.hits.iter().map(|h| h.entry_ref.clone()).collect();
        whole_rec += compute_recall_at_k(&w_refs, &q.qrels, 10);
        whole_ndcg += compute_ndcg_at_k(&w_refs, &q.qrels, 10);

        let trunc_sem = search_usearch_entries(&trunc_idx, &trunc_map, &q_vec, 120, true)?;
        let (t_cands, _) = rrf_fuse_candidates(&[], &trunc_sem, 0.25, false, false);
        let t_out = QueryPlanner::new(PrecomputedBackend {
            candidates: t_cands,
            relaxed_or: false,
        })
        .execute_query(&index, "bench-28k", &scope, &to_query_request(q)?)
        .map_err(|e| format!("ablation trunc {}: {}", q.id, e.message))?;
        let t_refs: Vec<String> = t_out.hits.iter().map(|h| h.entry_ref.clone()).collect();
        trunc_rec += compute_recall_at_k(&t_refs, &q.qrels, 10);
        trunc_ndcg += compute_ndcg_at_k(&t_refs, &q.qrels, 10);
    }
    let n = deep_queries.len().max(1) as f64;
    Ok(ChunkingAblation {
        deep_passage_count: deep_queries.len(),
        truncated_500_recall_at_10: trunc_rec / n,
        truncated_500_ndcg_at_10: trunc_ndcg / n,
        whole_entry_recall_at_10: whole_rec / n,
        whole_entry_ndcg_at_10: whole_ndcg / n,
    })
}
