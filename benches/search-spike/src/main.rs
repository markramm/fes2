mod bench_fts;
mod bench_tantivy;
mod bench_usearch;
mod bench_vec;
mod chunker;
mod corpus;
mod embed_cache;
mod metrics;
mod queries;
mod queries_invest;

use bench_fts::{measure_cold_cli_latency, run_option_a_bench, to_query_request, KB_NAMES};
use bench_tantivy::{run_candidate_c_tantivy_rerank, TantivyBenchPaths};
use bench_usearch::{
    run_calibration_sweep, run_candidate_b2_usearch, run_chunking_ablation, B2BenchPaths,
    CalibrationRow, ChunkingAblation, UsearchHybridBackend,
};
use bench_vec::{copy_sqlite_db, run_candidate_b1_sqlite_vec, B1BenchPaths};
use clap::{Parser, Subcommand};
use corpus::generate_corpus;
use embed_cache::{build_or_load_passage_embeddings, init_embedder, init_reranker};
use fastembed::TextEmbedding;
use fes2_index::{QueryPlanner, SqliteIndex};
use fes2_model::{MatchVerdict, ReadScope};
use metrics::{
    compute_ndcg_at_k, compute_recall_at_k, summarize_backend, verdict_str, BackendSummary,
    QueryMetricsRow,
};
use queries::EvalQuery;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

#[derive(Parser)]
#[command(
    name = "search-spike",
    about = "ADR-0004 28k-entry search backend benchmark"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Generate the 28,000-entry synthetic corpus and 60-query eval suite
    Generate {
        #[arg(long)]
        work_dir: Option<PathBuf>,
    },
    /// Generate (if needed) and run all benchmark candidates (Option A, B1, B2, C)
    All {
        #[arg(long)]
        work_dir: Option<PathBuf>,
        #[arg(long)]
        model_cache: Option<PathBuf>,
        #[arg(long)]
        fes2_bin: Option<PathBuf>,
        #[arg(long)]
        regenerate: bool,
    },
    /// Inspect top-5 exact vs HNSW cosine hits for paraphrase queries
    Diag {
        #[arg(long)]
        work_dir: Option<PathBuf>,
        #[arg(long)]
        model_cache: Option<PathBuf>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
struct BenchmarkReport {
    corpus_entries: usize,
    passage_count: usize,
    query_count: usize,
    embed_init_ms: f64,
    rerank_init_ms: f64,
    cold_cli: BTreeMap<String, f64>,
    summaries: Vec<BackendSummary>,
    calibration_sweep: Vec<CalibrationRow>,
    chunking_ablation: ChunkingAblation,
}

fn default_work_dir() -> PathBuf {
    std::env::temp_dir().join("fes2-spike-search-bench")
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let res = match cli.cmd {
        Cmd::Generate { work_dir } => {
            let wd = work_dir.unwrap_or_else(default_work_dir);
            run_generate(&wd).map(|n| println!("Generated {n} entries in {}", wd.display()))
        }
        Cmd::All {
            work_dir,
            model_cache,
            fes2_bin,
            regenerate,
        } => {
            let wd = work_dir.unwrap_or_else(default_work_dir);
            let mc = model_cache.unwrap_or_else(|| wd.join("models"));
            run_all(&wd, &mc, fes2_bin.as_deref(), regenerate)
        }
        Cmd::Diag {
            work_dir,
            model_cache,
        } => {
            let wd = work_dir.unwrap_or_else(default_work_dir);
            let mc = model_cache.unwrap_or_else(|| wd.join("models"));
            run_diag(&wd, &mc)
        }
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_generate(work_dir: &Path) -> Result<usize, String> {
    let corpus_root = work_dir.join("corpus");
    let queries_path = work_dir.join("eval_queries.json");
    generate_corpus(&corpus_root, &queries_path)
}

fn run_all(
    work_dir: &Path,
    model_cache: &Path,
    fes2_bin: Option<&Path>,
    regenerate: bool,
) -> Result<(), String> {
    let corpus_root = work_dir.join("corpus");
    let queries_path = work_dir.join("eval_queries.json");
    if regenerate || !queries_path.exists() || !corpus_root.join(".fes2-library.toml").exists() {
        let count = generate_corpus(&corpus_root, &queries_path)?;
        eprintln!("Generated {count} entries under {}", corpus_root.display());
    }
    let q_raw = fs::read_to_string(&queries_path).map_err(|e| format!("read queries: {e}"))?;
    let queries: Vec<EvalQuery> =
        serde_json::from_str(&q_raw).map_err(|e| format!("parse queries: {e}"))?;

    let db_a = work_dir.join("index_a.db");
    let db_base = work_dir.join("index_base.db");
    let (sum_a, _rows_a) = run_option_a_bench(&corpus_root, &db_a, &queries)?;
    copy_sqlite_db(&db_a, &db_base)?;

    let cold_cli = match fes2_bin {
        Some(bin) if bin.exists() => measure_cold_cli_latency(bin, &corpus_root, &queries, 20)?,
        _ => BTreeMap::new(),
    };

    let t_emb_init = Instant::now();
    let mut embedder = init_embedder(model_cache)?;
    let embed_init_ms = t_emb_init.elapsed().as_secs_f64() * 1000.0;

    let t_rr_init = Instant::now();
    let mut reranker = init_reranker(model_cache)?;
    let rerank_init_ms = t_rr_init.elapsed().as_secs_f64() * 1000.0;

    let base_idx =
        SqliteIndex::open(&db_base).map_err(|e| format!("open base db: {}", e.message))?;
    let cache_path = work_dir.join("cache").join("passages_384.bin");
    let (passages, embed_ms) =
        build_or_load_passage_embeddings(&base_idx, &mut embedder, &cache_path)?;
    let passage_count = passages.len();
    drop(base_idx);

    let (summaries, calibration_sweep, chunking_ablation) = run_vector_suite(
        (work_dir, &corpus_root, &db_base),
        &sum_a,
        (&passages, embed_ms),
        (&mut embedder, &mut reranker, &queries),
    )?;

    let report = BenchmarkReport {
        corpus_entries: 28_000,
        passage_count,
        query_count: queries.len(),
        embed_init_ms,
        rerank_init_ms,
        cold_cli,
        summaries,
        calibration_sweep,
        chunking_ablation,
    };
    let report_path = work_dir.join("results.json");
    let json_text =
        serde_json::to_string_pretty(&report).map_err(|e| format!("serialize report: {e}"))?;
    fs::write(&report_path, json_text).map_err(|e| format!("write report: {e}"))?;
    print_summary(&report, &report_path);
    Ok(())
}

type VectorSuiteOut = (Vec<BackendSummary>, Vec<CalibrationRow>, ChunkingAblation);

fn run_vector_suite(
    dirs: (&Path, &Path, &Path),
    sum_a: &BackendSummary,
    passage_data: (&[embed_cache::CachedPassage], f64),
    models: (&mut TextEmbedding, &mut fastembed::TextRerank, &[EvalQuery]),
) -> Result<VectorSuiteOut, String> {
    let (work_dir, corpus_root, db_base) = dirs;
    let (passages, embed_ms) = passage_data;
    let (embedder, reranker, queries) = models;

    let db_b1 = work_dir.join("index_b1.db");
    let (sum_b1, _) = run_candidate_b1_sqlite_vec(
        &B1BenchPaths {
            corpus_root,
            base_db_path: db_base,
            b1_db_path: &db_b1,
        },
        passages,
        (sum_a.build_lexical_ms, embed_ms),
        embedder,
        queries,
    )?;

    let db_b2 = work_dir.join("index_b2.db");
    let hnsw_path = work_dir.join("index_b2.usearch");
    let (sum_b2, _, hnsw, vec_to_entry) = run_candidate_b2_usearch(
        &B2BenchPaths {
            corpus_root,
            base_db_path: db_base,
            b2_db_path: &db_b2,
            hnsw_path: &hnsw_path,
        },
        passages,
        (sum_a.build_lexical_ms, embed_ms),
        embedder,
        queries,
    )?;

    let timings = (
        sum_a.build_lexical_ms,
        embed_ms,
        sum_b2.build_vector_index_ms,
    );
    let sum_b2_exact = run_usearch_mode_summary(
        (
            "Candidate B2-Exact: SQLite FTS5 + usearch SIMD exact + ONNX (tau=0.38)",
            false,
            true,
        ),
        &db_b2,
        (&hnsw, &vec_to_entry),
        timings,
        sum_b2.disk_bytes,
        (embedder, queries),
    )?;
    let sum_sem = run_usearch_mode_summary(
        (
            "Candidate B2 (semantic-only mode, exact, tau=0.38)",
            true,
            true,
        ),
        &db_b2,
        (&hnsw, &vec_to_entry),
        timings,
        sum_b2.disk_bytes,
        (embedder, queries),
    )?;

    let calibration_sweep =
        run_calibration_sweep(db_base, &hnsw, &vec_to_entry, embedder, queries)?;
    let chunking_ablation =
        run_chunking_ablation(db_base, passages, &hnsw, &vec_to_entry, embedder, queries)?;

    let db_c = work_dir.join("index_c.db");
    let tantivy_dir = work_dir.join("tantivy_c");
    let (sum_c, _) = run_candidate_c_tantivy_rerank(
        &TantivyBenchPaths {
            corpus_root,
            base_db_path: db_base,
            c_db_path: &db_c,
            tantivy_dir: &tantivy_dir,
            hnsw_path: &hnsw_path,
        },
        &hnsw,
        &vec_to_entry,
        passages,
        (embed_ms, sum_b2.build_vector_index_ms),
        (embedder, reranker, queries),
    )?;

    Ok((
        vec![sum_a.clone(), sum_b1, sum_b2, sum_b2_exact, sum_sem, sum_c],
        calibration_sweep,
        chunking_ablation,
    ))
}

fn run_usearch_mode_summary(
    mode: (&str, bool, bool),
    db_path: &Path,
    vec_idx: (&usearch::Index, &HashMap<u64, i64>),
    timings: (f64, f64, f64),
    disk_bytes: u64,
    models: (&mut TextEmbedding, &[EvalQuery]),
) -> Result<BackendSummary, String> {
    let (label, semantic_only, use_exact) = mode;
    let (hnsw, vec_to_entry) = vec_idx;
    let (embedder, queries) = models;
    let index = SqliteIndex::open(db_path).map_err(|e| format!("open sem db: {}", e.message))?;
    let scope = ReadScope::from_kbs(KB_NAMES);
    let backend = UsearchHybridBackend {
        embedder: RefCell::new(embedder),
        hnsw,
        vec_to_entry,
        tau_cos: 0.38,
        allow_relaxed_lex: false,
        semantic_only,
        use_exact,
    };
    let planner = QueryPlanner::new(backend);
    let mut rows = Vec::with_capacity(queries.len());
    for q in queries {
        let req = to_query_request(q)?;
        let t0 = Instant::now();
        let out = planner
            .execute_query(&index, "bench-28k", &scope, &req)
            .map_err(|e| format!("sem query {}: {}", q.id, e.message))?;
        let latency_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let refs: Vec<String> = out.hits.iter().map(|h| h.entry_ref.clone()).collect();
        rows.push(QueryMetricsRow {
            query_id: q.id.clone(),
            category: q.category,
            latency_ms,
            recall_at_10: compute_recall_at_k(&refs, &q.qrels, 10),
            ndcg_at_10: compute_ndcg_at_k(&refs, &q.qrels, 10),
            predicted_none: out.match_verdict == MatchVerdict::None,
            expected_none: q.qrels.is_empty(),
            verdict: verdict_str(out.match_verdict).to_owned(),
            top_score: out.hits.first().and_then(|h| h.score),
            hits_returned: refs.len(),
        });
    }
    Ok(summarize_backend(label, timings, 0.0, disk_bytes, &rows))
}

fn print_summary(report: &BenchmarkReport, report_path: &Path) {
    println!(
        "\n=== ADR-0004 Search Spike Summary ({} entries, {} passages, {} queries) ===",
        report.corpus_entries, report.passage_count, report.query_count
    );
    println!(
        "Lazy ONNX init: embedder={:.1}ms, reranker={:.1}ms",
        report.embed_init_ms, report.rerank_init_ms
    );
    if !report.cold_cli.is_empty() {
        println!("Cold CLI: {:?}", report.cold_cli);
    }
    for s in &report.summaries {
        println!(
            "- {} | build={:.0}ms (lex={:.0} embed={:.0} vec={:.0}) | inc10={:.1}ms | disk={:.1}MB | p50={:.2}ms p95={:.2}ms | R@10={:.3} NDCG@10={:.3} | none_acc={:.3}",
            s.name,
            s.build_total_ms,
            s.build_lexical_ms,
            s.build_embed_ms,
            s.build_vector_index_ms,
            s.incremental_10_ms,
            s.disk_bytes as f64 / (1024.0 * 1024.0),
            s.latency_p50_ms,
            s.latency_p95_ms,
            s.recall_at_10_overall,
            s.ndcg_at_10_overall,
            s.match_none_accuracy
        );
    }
    println!(
        "Chunking ablation (Q41-Q45 deep passages): whole R@10={:.3} NDCG@10={:.3} vs trunc500 R@10={:.3} NDCG@10={:.3}",
        report.chunking_ablation.whole_entry_recall_at_10,
        report.chunking_ablation.whole_entry_ndcg_at_10,
        report.chunking_ablation.truncated_500_recall_at_10,
        report.chunking_ablation.truncated_500_ndcg_at_10,
    );
    println!("Full JSON report: {}", report_path.display());
}

fn run_diag(work_dir: &Path, model_cache: &Path) -> Result<(), String> {
    let q_raw = fs::read_to_string(work_dir.join("eval_queries.json"))
        .map_err(|e| format!("read queries: {e}"))?;
    let queries: Vec<EvalQuery> =
        serde_json::from_str(&q_raw).map_err(|e| format!("parse queries: {e}"))?;
    let db_base = work_dir.join("index_base.db");
    let base_idx = SqliteIndex::open(&db_base).map_err(|e| format!("open db: {}", e.message))?;
    let mut embedder = init_embedder(model_cache)?;
    let (passages, _) = build_or_load_passage_embeddings(
        &base_idx,
        &mut embedder,
        &work_dir.join("cache").join("passages_384.bin"),
    )?;
    let hnsw = usearch::Index::new(&usearch::IndexOptions {
        dimensions: 384,
        metric: usearch::MetricKind::Cos,
        quantization: usearch::ScalarKind::F32,
        connectivity: 16,
        expansion_add: 128,
        expansion_search: 64,
        multi: false,
    })
    .map_err(|e| format!("new usearch: {e}"))?;
    hnsw.load(&work_dir.join("index_b2.usearch").to_string_lossy())
        .map_err(|e| format!("load usearch: {e}"))?;

    let by_vec: HashMap<u64, &embed_cache::CachedPassage> =
        passages.iter().map(|p| (p.vec_id, p)).collect();
    hnsw.change_expansion_search(512);

    for q in queries
        .iter()
        .filter(|q| q.id.starts_with("Q3") || q.id.starts_with("Q4") || q.id.starts_with("Q5"))
    {
        let qv = embedder
            .embed(vec![q.text.as_str()], None)
            .map_err(|e| format!("emb: {e}"))?
            .pop()
            .ok_or_else(|| "empty".to_owned())?;
        let ex_u = hnsw
            .exact_search(&qv, 10)
            .map_err(|e| format!("exact_search: {e}"))?;
        let ex_top: Vec<String> = ex_u
            .keys
            .iter()
            .zip(ex_u.distances.iter())
            .take(3)
            .filter_map(|(k, d)| {
                by_vec
                    .get(k)
                    .map(|p| format!("{}:{}:{:.3}", p.kb, p.entry_id, 1.0 - f64::from(*d)))
            })
            .collect();
        let um = hnsw.search(&qv, 10).map_err(|e| format!("usearch: {e}"))?;
        let u_top: Vec<String> = um
            .keys
            .iter()
            .zip(um.distances.iter())
            .take(3)
            .filter_map(|(k, d)| {
                by_vec
                    .get(k)
                    .map(|p| format!("{}:{}:{:.3}", p.kb, p.entry_id, 1.0 - f64::from(*d)))
            })
            .collect();
        println!(
            "{} | usearch_exact_top3={:?} | hnsw_ef512_top3={:?}",
            q.id, ex_top, u_top
        );
    }
    Ok(())
}
