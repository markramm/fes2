---
id: spike-search-backend-benchmark
title: "Spike: Benchmark SQLite+ONNX vectors vs. Tantivy+vectors+reranker on a 28k-file corpus"
type: backlog_item
kind: spike
status: planned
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
rank: 11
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

- Reproducible benchmark harness runs both Candidate B and Candidate C against the same ~28k-file corpus and 60-query eval set.
- `[[adr-0004]]` is updated with measured latency, size, and recall tables and an explicit backend selection for Milestone 3.
