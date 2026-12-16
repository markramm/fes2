---
id: m3-6-hybrid-semantic-search-integration
title: "M3.6: Winning hybrid semantic search & rerank leg (--mode semantic|hybrid)"
type: backlog_item
summary: "Integrate the benchmark-winning semantic/hybrid search backend behind lazy initialization and Cargo feature flags while preserving <5ms lexical cold start, ReadScope isolation, and match_verdict contracts."
blocked_by:
  - spike-search-backend-benchmark
effort: L
kind: feature
milestone: M3
priority: high
rank: 12
status: accepted
subtask_of: m3-migration-and-production-cutover
touches:
  - fes2-model
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0004
tags:
  - m3
  - search
  - semantic
  - hybrid
---

# M3.6: Winning hybrid semantic search & rerank leg (`--mode semantic|hybrid`)

## Goal

Bring semantic and hybrid retrieval (`--mode lexical|semantic|hybrid`) to `fes query` and MCP `kb_query` using the winning architecture from `[[spike-search-backend-benchmark]]` while keeping non-semantic CLI commands at `<5ms` cold startup.

## Scope

- **Feature-gated `SearchBackend` implementation (`fes2-index`, `fes2-engine`):** Implement the benchmark-winning embedding/vector + optional rerank pipeline behind lazy initialization (never loading models for `get`, `patch`, `queue`, or `--mode lexical`) and whole-entry passage chunking.
- **Query surface parity (`fes2-model`, `fes2-surfaces`):** Expose `mode` (`lexical`, `semantic`, `hybrid`) on `QueryRequest`, CLI `fes query --mode ...`, HTTP `/api/v2/rpc`, and MCP `kb_query`.
- **Incremental sync & calibration:** Incremental embedding updates keyed by `content_hash`, strict `ReadScope` pre/post-filtering (zero cross-KB leakage), and calibrated `match_verdict` (`strong | weak | none`).

## Acceptance Criteria

- `fes query "..." --mode semantic` and `--mode hybrid` return passage-grounded hits respecting `--where`, `--epistemic`, and `ReadScope`, with benchmarked Recall@10/NDCG@10 meeting the ADR-0004 bar.
- Commands outside semantic mode (`get`, `queue`, `patch`, `query --mode lexical`) incur zero embedding model load and stay within `<5ms` cold start budget.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.

## Settled Architecture (ADR-0004)

- **Default hybrid/semantic backend (Option B):** `SQLite FTS5` lexical + lazy `fastembed` (`AllMiniLML6V2Q`, 384-dim quantized ONNX) + SIMD exact cosine vector scan (`usearch::exact_search` or pure-Rust SIMD over SQLite `idx_vec_chunk` keyed by `content_hash`). Exact scan avoids the HNSW cluster-hub paraphrase recall collapse measured below ~100k passages (`0.367` vs `0.700` Recall@10) and avoids `unsafe` `sqlite-vec` FFI or uncompilable `sqlite-vec` diskann alpha releases.
- **Chunking & calibration:** Whole-entry overlapping passages (`800` chars / `160` overlap) and calibrated cosine threshold `tau_cos = 0.38` (`Recall@10 = 0.900`, `NDCG@10 = 0.788`, `match: none` accuracy `0.933`).
- **Lazy init & decoupled incremental sync:** Guard vector/ONNX crates behind Cargo feature flags + `OnceLock` lazy initialization so `--mode lexical`, `get`, `queue`, and `patch` never load ML weights. Embed incrementally keyed by `content_hash` via `fes sync --embed` / background worker rather than blocking writes, reporting unembedded entries honestly in `not_searched` (`match` capped at `weak`).
- **Opt-in reranking:** Keep cross-encoder reranking strictly opt-in behind `--rerank` (`+0.041` NDCG@10 at `7.9x` higher p95 latency).
