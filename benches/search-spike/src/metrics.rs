use fes2_model::MatchVerdict;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub fn verdict_str(v: MatchVerdict) -> &'static str {
    match v {
        MatchVerdict::Strong => "strong",
        MatchVerdict::Weak => "weak",
        MatchVerdict::None => "none",
        MatchVerdict::Filtered => "filtered",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryCategory {
    ExactId,
    MultiFacet,
    Paraphrase,
    TrueNegative,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryMetricsRow {
    pub query_id: String,
    pub category: QueryCategory,
    pub latency_ms: f64,
    pub recall_at_10: f64,
    pub ndcg_at_10: f64,
    pub predicted_none: bool,
    pub expected_none: bool,
    pub verdict: String,
    pub top_score: Option<f64>,
    pub hits_returned: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategorySummary {
    pub count: usize,
    pub recall_at_10: f64,
    pub ndcg_at_10: f64,
    pub latency_p50_ms: f64,
    pub latency_p95_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackendSummary {
    pub name: String,
    pub build_lexical_ms: f64,
    pub build_embed_ms: f64,
    pub build_vector_index_ms: f64,
    pub build_total_ms: f64,
    pub incremental_10_ms: f64,
    pub disk_bytes: u64,
    pub latency_p50_ms: f64,
    pub latency_p95_ms: f64,
    pub latency_p99_ms: f64,
    pub recall_at_10_overall: f64,
    pub ndcg_at_10_overall: f64,
    pub match_none_accuracy: f64,
    pub false_positive_rate: f64,
    pub by_category: BTreeMap<String, CategorySummary>,
}

pub fn compute_recall_at_k(ranked_refs: &[String], qrels: &BTreeMap<String, u8>, k: usize) -> f64 {
    let relevant_total = qrels.values().filter(|&&rel| rel > 0).count();
    if relevant_total == 0 {
        return if ranked_refs.is_empty() { 1.0 } else { 0.0 };
    }
    let hits = ranked_refs
        .iter()
        .take(k)
        .filter(|r| qrels.get(*r).copied().unwrap_or(0) > 0)
        .count();
    hits as f64 / relevant_total.min(k) as f64
}

pub fn compute_ndcg_at_k(ranked_refs: &[String], qrels: &BTreeMap<String, u8>, k: usize) -> f64 {
    let relevant_count = qrels.values().filter(|&&rel| rel > 0).count();
    if relevant_count == 0 {
        return if ranked_refs.is_empty() { 1.0 } else { 0.0 };
    }
    let dcg = ranked_refs
        .iter()
        .take(k)
        .enumerate()
        .map(|(idx, r)| {
            let rel = f64::from(qrels.get(r).copied().unwrap_or(0));
            if rel <= 0.0 {
                0.0
            } else {
                (2.0_f64.powf(rel) - 1.0) / (idx as f64 + 2.0).log2()
            }
        })
        .sum::<f64>();

    let mut ideal: Vec<u8> = qrels.values().copied().filter(|&v| v > 0).collect();
    ideal.sort_unstable_by(|a, b| b.cmp(a));
    let idcg = ideal
        .into_iter()
        .take(k)
        .enumerate()
        .map(|(idx, rel)| (2.0_f64.powf(f64::from(rel)) - 1.0) / (idx as f64 + 2.0).log2())
        .sum::<f64>();
    if idcg <= 0.0 {
        0.0
    } else {
        dcg / idcg
    }
}

pub fn percentile_ms(samples: &[f64], pct: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let idx = ((pct / 100.0) * (sorted.len().saturating_sub(1) as f64)).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

pub fn summarize_backend(
    name: &str,
    build_timings: (f64, f64, f64),
    incremental_10_ms: f64,
    disk_bytes: u64,
    rows: &[QueryMetricsRow],
) -> BackendSummary {
    let (build_lexical_ms, build_embed_ms, build_vector_index_ms) = build_timings;
    let all_lat: Vec<f64> = rows.iter().map(|r| r.latency_ms).collect();
    let positive_rows: Vec<&QueryMetricsRow> = rows
        .iter()
        .filter(|r| r.category != QueryCategory::TrueNegative)
        .collect();
    let neg_rows: Vec<&QueryMetricsRow> = rows
        .iter()
        .filter(|r| r.category == QueryCategory::TrueNegative)
        .collect();

    let recall_overall = mean_f64(positive_rows.iter().map(|r| r.recall_at_10));
    let ndcg_overall = mean_f64(positive_rows.iter().map(|r| r.ndcg_at_10));

    let neg_correct = neg_rows.iter().filter(|r| r.predicted_none).count();
    let match_none_accuracy = if neg_rows.is_empty() {
        1.0
    } else {
        neg_correct as f64 / neg_rows.len() as f64
    };
    let false_positive_rate = 1.0 - match_none_accuracy;

    let mut by_category = BTreeMap::new();
    for (label, cat) in [
        ("exact_id", QueryCategory::ExactId),
        ("multi_facet", QueryCategory::MultiFacet),
        ("paraphrase", QueryCategory::Paraphrase),
        ("true_negative", QueryCategory::TrueNegative),
    ] {
        let cat_rows: Vec<&QueryMetricsRow> = rows.iter().filter(|r| r.category == cat).collect();
        let cat_lats: Vec<f64> = cat_rows.iter().map(|r| r.latency_ms).collect();
        by_category.insert(
            label.to_owned(),
            CategorySummary {
                count: cat_rows.len(),
                recall_at_10: mean_f64(cat_rows.iter().map(|r| r.recall_at_10)),
                ndcg_at_10: mean_f64(cat_rows.iter().map(|r| r.ndcg_at_10)),
                latency_p50_ms: percentile_ms(&cat_lats, 50.0),
                latency_p95_ms: percentile_ms(&cat_lats, 95.0),
            },
        );
    }

    BackendSummary {
        name: name.to_owned(),
        build_lexical_ms,
        build_embed_ms,
        build_vector_index_ms,
        build_total_ms: build_lexical_ms + build_embed_ms + build_vector_index_ms,
        incremental_10_ms,
        disk_bytes,
        latency_p50_ms: percentile_ms(&all_lat, 50.0),
        latency_p95_ms: percentile_ms(&all_lat, 95.0),
        latency_p99_ms: percentile_ms(&all_lat, 99.0),
        recall_at_10_overall: recall_overall,
        ndcg_at_10_overall: ndcg_overall,
        match_none_accuracy,
        false_positive_rate,
        by_category,
    }
}

fn mean_f64<I: Iterator<Item = f64>>(iter: I) -> f64 {
    let mut sum = 0.0;
    let mut count = 0usize;
    for v in iter {
        sum += v;
        count += 1;
    }
    if count == 0 {
        0.0
    } else {
        sum / count as f64
    }
}
