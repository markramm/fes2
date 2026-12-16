---
id: spike-search-backend-benchmark
title: "Spike: Benchmark SQLite+ONNX vectors vs. Tantivy+vectors+reranker on a 28k-file corpus"
type: backlog_item
kind: spike
status: review
milestone: M3
priority: high
effort: S
blocked_by:
  - m1-storage-patcher-and-core-cli
tracks:
  - adr-0004
touches:
  - fes2-index
tags:
  - spike
  - search
  - benchmark
rank: 9
---

# Spike: Benchmark SQLite+ONNX vs. Tantivy+vectors+reranker on a 28k-file corpus

## Question to Settle

Behind `[[adr-0004]]`'s `SearchBackend` trait, should `FeS2`'s optional hybrid/semantic retrieval leg use:
- **Candidate B:** Single-file SQLite (`FTS5` + `usearch`/`sqlite-vec` passage vectors + lazy local ONNX embeddings via `fastembed`), or
- **Candidate C:** `Tantivy` BM25 + passage vectors + lazy local cross-encoder reranker (`tobi/qmd`-style 3-stage pipeline)?

## Method

1. Copy a read-only multi-KB corpus snapshot (~28,000 entries across domain KBs, timelines, research, and drafts) into a temporary scratch benchmark directory (redacting any private entity names in committed benchmark notes per `[[conv-agent-interviews-and-hallway-tests]]`).
2. Assemble 60 labeled evaluation queries spanning exact identifiers (`PIID`, `EIN`, dockets), multi-facet investigative queries, paraphrased conceptual queries, and true-negative queries.
3. Measure full build time, 10-file incremental update time, disk footprint, cold CLI vs. warm daemon latency, Recall@10, NDCG@10, and `match: none` calibration accuracy.

## Acceptance Criteria

- Reproducible benchmark harness (`benches/search-spike/`) runs both Candidate B (`sqlite-vec` and `usearch` variants) and Candidate C (`tantivy` + `usearch` + cross-encoder reranker) against a deterministic 28,000-entry synthetic corpus and 60-query eval set.
- `[[adr-0004]]` is updated with measured latency, size, calibration, and recall tables and an explicit backend selection for Milestone 3 (`[[m3-6-hybrid-semantic-search-integration]]`).

## Outcome

Settled in `[[adr-0004]]`: **Option B** (`SQLite FTS5` + lazy `AllMiniLML6V2Q` ONNX + SIMD exact vector retrieval over `800`-char overlapping passages with `tau_cos=0.38`) wins for `[[m3-6-hybrid-semantic-search-integration]]` (`0.900` Recall@10, `0.788` NDCG@10, `17.30 ms` p50 / `31.31 ms` p95 warm, `0.933` `match: none` accuracy), with cross-encoder reranking kept strictly opt-in (`--rerank`).
