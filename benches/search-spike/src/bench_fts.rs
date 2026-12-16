use crate::corpus::mutate_10_entries;
use crate::metrics::{
    compute_ndcg_at_k, compute_recall_at_k, percentile_ms, summarize_backend, verdict_str,
    BackendSummary, QueryMetricsRow,
};
use crate::queries::EvalQuery;
use fes2_index::{KbDiskSource, QueryPlanner, SqliteIndex};
use fes2_model::{KbSchema, MatchVerdict, QueryRequest, ReadScope, WhereClause};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

pub const KB_NAMES: [&str; 4] = ["domain", "timeline", "research", "draft"];

pub fn to_query_request(q: &EvalQuery) -> Result<QueryRequest, String> {
    let mut where_clauses = Vec::with_capacity(q.filters.where_pairs.len());
    for (k, v) in &q.filters.where_pairs {
        where_clauses.push(
            WhereClause::from_legacy_pair(k, v)
                .map_err(|e| format!("where clause {k}={v}: {}", e.message))?,
        );
    }
    Ok(QueryRequest {
        kbs: q.filters.kbs.clone(),
        text: Some(q.text.clone()),
        entry_type: (q.filters.entry_types.len() == 1).then(|| q.filters.entry_types[0].clone()),
        entry_types: q.filters.entry_types.clone(),
        tag: (q.filters.tags.len() == 1).then(|| q.filters.tags[0].clone()),
        tags: q.filters.tags.clone(),
        where_clauses,
        since: q.filters.since.clone(),
        until: q.filters.until.clone(),
        limit: 10,
        ..QueryRequest::default()
    })
}

pub fn sync_all_kbs(index: &mut SqliteIndex, corpus_root: &Path) -> Result<f64, String> {
    let t0 = Instant::now();
    for kb in KB_NAMES {
        let kb_dir = corpus_root.join(kb);
        let schema_raw = fs::read_to_string(kb_dir.join("kb.yaml"))
            .map_err(|e| format!("read {kb}/kb.yaml: {e}"))?;
        let schema = KbSchema::parse_yaml(&schema_raw)
            .map_err(|e| format!("parse {kb}/kb.yaml: {}", e.message))?;
        index
            .sync_kb(&KbDiskSource {
                kb_name: kb,
                root_dir: &kb_dir,
                schema: &schema,
                schema_raw: &schema_raw,
            })
            .map_err(|e| format!("sync {kb}: {}", e.message))?;
    }
    index.checkpoint_wal();
    Ok(t0.elapsed().as_secs_f64() * 1000.0)
}

pub fn sqlite_disk_bytes(db_path: &Path) -> u64 {
    let base = fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);
    let wal_path = db_path.with_extension("db-wal");
    let shm_path = db_path.with_extension("db-shm");
    let wal = fs::metadata(wal_path).map(|m| m.len()).unwrap_or(0);
    let shm = fs::metadata(shm_path).map(|m| m.len()).unwrap_or(0);
    base + wal + shm
}

pub fn run_option_a_bench(
    corpus_root: &Path,
    db_path: &Path,
    queries: &[EvalQuery],
) -> Result<(BackendSummary, Vec<QueryMetricsRow>), String> {
    if db_path.exists() {
        let _ = fs::remove_file(db_path);
        let _ = fs::remove_file(db_path.with_extension("db-wal"));
        let _ = fs::remove_file(db_path.with_extension("db-shm"));
    }
    let mut index =
        SqliteIndex::open(db_path).map_err(|e| format!("open sqlite: {}", e.message))?;
    let build_ms = sync_all_kbs(&mut index, corpus_root)?;
    let disk_bytes = sqlite_disk_bytes(db_path);

    let scope = ReadScope::from_kbs(KB_NAMES);
    let planner = QueryPlanner::default();
    let mut rows = Vec::with_capacity(queries.len());
    for q in queries {
        let req = to_query_request(q)?;
        let t0 = Instant::now();
        let out = planner
            .execute_query(&index, "bench-28k", &scope, &req)
            .map_err(|e| format!("query {}: {}", q.id, e.message))?;
        let latency_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let ranked_refs: Vec<String> = out.hits.iter().map(|h| h.entry_ref.clone()).collect();
        let predicted_none = out.match_verdict == MatchVerdict::None;
        let expected_none = q.qrels.is_empty();
        let top_score = out.hits.first().and_then(|h| h.score);
        rows.push(QueryMetricsRow {
            query_id: q.id.clone(),
            category: q.category,
            latency_ms,
            recall_at_10: compute_recall_at_k(&ranked_refs, &q.qrels, 10),
            ndcg_at_10: compute_ndcg_at_k(&ranked_refs, &q.qrels, 10),
            predicted_none,
            expected_none,
            verdict: verdict_str(out.match_verdict).to_owned(),
            top_score,
            hits_returned: ranked_refs.len(),
        });
    }

    mutate_10_entries(corpus_root, 1)?;
    let inc_ms = sync_all_kbs(&mut index, corpus_root)?;

    let summary = summarize_backend(
        "Option A: SQLite FTS5 BM25 + Facets",
        (build_ms, 0.0, 0.0),
        inc_ms,
        disk_bytes,
        &rows,
    );
    Ok((summary, rows))
}

pub fn measure_cold_cli_latency(
    fes2_bin: &Path,
    corpus_root: &Path,
    queries: &[EvalQuery],
    sample_count: usize,
) -> Result<BTreeMap<String, f64>, String> {
    if !fes2_bin.exists() {
        return Err(format!("fes2 binary not found at {}", fes2_bin.display()));
    }
    // Prime cache with one warm-up `sync` call so subprocesses measure cold query startup, not full rebuild
    let sync_status = Command::new(fes2_bin)
        .args(["--cwd", &corpus_root.to_string_lossy(), "sync", "--json"])
        .output()
        .map_err(|e| format!("spawn fes2 sync: {e}"))?;
    if !sync_status.status.success() {
        return Err(format!(
            "fes2 sync failed: {}",
            String::from_utf8_lossy(&sync_status.stderr)
        ));
    }

    let mut samples = Vec::new();
    for q in queries.iter().take(sample_count) {
        let t0 = Instant::now();
        let out = Command::new(fes2_bin)
            .args([
                "--cwd",
                &corpus_root.to_string_lossy(),
                "query",
                &q.text,
                "--limit",
                "10",
                "--json",
            ])
            .output()
            .map_err(|e| format!("spawn fes2 query: {e}"))?;
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        if !out.status.success() {
            return Err(format!(
                "fes2 query '{}' failed: {}",
                q.id,
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        samples.push(ms);
    }

    let mut help_samples = Vec::new();
    for _ in 0..10 {
        let t0 = Instant::now();
        let out = Command::new(fes2_bin)
            .arg("--help")
            .output()
            .map_err(|e| format!("spawn fes2 --help: {e}"))?;
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        if !out.status.success() {
            return Err("fes2 --help failed".to_owned());
        }
        help_samples.push(ms);
    }

    let mut res = BTreeMap::new();
    res.insert(
        "cold_cli_query_p50_ms".to_owned(),
        percentile_ms(&samples, 50.0),
    );
    res.insert(
        "cold_cli_query_p95_ms".to_owned(),
        percentile_ms(&samples, 95.0),
    );
    res.insert(
        "cold_cli_help_p50_ms".to_owned(),
        percentile_ms(&help_samples, 50.0),
    );
    Ok(res)
}
