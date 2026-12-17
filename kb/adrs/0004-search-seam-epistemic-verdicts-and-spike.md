---
id: adr-0004
adr_number: "0004"
title: "SearchBackend seam, epistemic search verdicts, and the 28k-file benchmark spike"
type: adr
status: accepted
date: "2026-12-16"
deciders:
  - mark
related_adrs:
  - adr-0001
  - adr-0003
tags:
  - search
  - epistemics
  - performance
  - spike
---

# ADR-0004: `SearchBackend` seam, epistemic verdicts, and the ~28k-file benchmark spike

## Context

Across large real-world multi-KB deployments (~28,000+ entries across timelines, dossiers, dockets, notes, and conceptual frameworks):

1. **~95% of daily domain & operator-UI queries** combine lexical matching (names, docket IDs, contract terms, phrases) with structured facets (`kb`, `type`, `tag`, `temporal` range, `locatable` state/FIPS, `claimable` status).
2. **Conceptual & discovery queries** benefit from semantic vector retrieval and cross-encoder reranking (as demonstrated by `tobi/qmd`), *provided* they never tax cold CLI startup on ordinary keyword/facet commands or force external server containers like Qdrant.
3. **False negatives poison agent research:** Just as Proviso structurally distinguishes `VerifiedAbsence` from `AccessBlocker`, KB search must never return an unadorned `[]` when a leg didn't run, a field wasn't indexed, or the query term exists as a tag or external identifier.

Three Rust retrieval architectures are candidates:
- **Option A (Zero-ML Lexical + Facets Core):** Bundled SQLite `FTS5` (BM25) + dynamic `kb.yaml` facet/protocol tables. Tiny binary, `<5ms` cold start, zero model weights.
- **Option B (SQLite All-in-One Hybrid):** Option A + embedded passage vectors (`sqlite-vec` or `usearch`) with lazy-loaded local ONNX embeddings (`fastembed`).
- **Option C (Tantivy + Vectors + Local Reranker):** Tantivy pure-Rust BM25 + SQLite metadata/WAL + passage vectors + optional local cross-encoder reranker.

## Decision

### 1. Define the `SearchBackend` trait seam and epistemic envelope first

All `query` calls flow through one `SearchPlanner` that intersects SQLite structured/protocol filters with `SearchBackend` (`lexical_leg`, optional `semantic_leg`, optional `rerank_leg`) and returns one uniform envelope (always exit `0` when the query executed cleanly, even on `0` hits):

```json
{
  "library": "prod",
  "outcome": "done",
  "query": "municipal conduit bond",
  "count": 4,
  "total": 4,
  "has_more": false,
  "match": "strong",
  "match_basis": "lexical: all 3 terms matched in 4 entries",
  "legs_run": ["lexical", "facets"],
  "searched": ["id", "title", "summary", "body", "tags", "aliases", "identifiers"],
  "not_searched": ["semantic_vectors (mode=lexical)"],
  "items": [ ... ],
  "facets": { "us_state": { "TX": 2, "PA": 1, "AZ": 1 } }
}
```

- **Exact `total`:** Because local SQLite evaluates the filtered match set deterministically, `total` reports the exact integer count of matching entries before `limit`/`offset` pagination (`has_more == (offset + count < total)`).
- **`match` (`strong | weak | none | filtered`):**
  - When `query` text is omitted (pure structured/facet filter), `match` is `"filtered"` (`legs_run: ["facets"]`).
  - With a text `query` in `lexical` mode: `"strong"` when all non-stopword terms/phrases match; `"weak"` when only an `OR`-relaxed subset matches; `"none"` when `0` entries match and every target KB's index is readable and current.
  - When a `semantic` leg is requested: if the semantic leg could not run (feature disabled, model missing, or unembedded entries pending), `match` caps at `"weak"` (never `"none"`) and `not_searched` / `warnings` states why. Thresholds for semantic `"strong"` vs. `"weak"` vs. `"none"` are calibrated per embedding model during the benchmark spike.
- **Tag & identifier rescue:** On a lexical `"none"` result whose trimmed query matches an existing tag, alias, or `identifiable` ID in readable KBs, the response populates `tag_matches` / `identifier_matches` with a ready-to-run `hint`.
- **Exact phrases, prefix wildcards, hostile-query safety, and 8-column `idx_fts`:** Lexical `FTS5` preserves contiguous exact phrases (`"..."`, never relaxing a single exact phrase to unordered `OR`) and prefix wildcards (`prefix*`, `"phrase"*`), safely quotes/normalizes hostile punctuation (unbalanced quotes, stray `*`, bare boolean operators, `col:term` column-filter syntax), and indexes `aliases_text` and `identifiers_text` alongside `id`/`title`/`summary`/`tags_text`/`body_text` with transparent 6-column-to-8-column cache upgrade on open.
- **Whole-entry passage chunking & vector-dimension guard:** When vector search is enabled in Milestone 3, long entries embed overlapping passages rather than cutting at 500 characters. If stored `idx_vec_chunk.dim` or `vec_blob` byte length disagrees with the active embedding model, semantic/hybrid queries fail fast with `SCHEMA_MISMATCH` and a `fes sync --embed` rebuild suggestion (and `sync --embed` prunes mismatched chunks before re-embedding).

### 2. Ship Option A in Milestone 1; Option B (SQLite FTS5 + SIMD/usearch vectors + lazy ONNX) wins the 28k benchmark spike for Milestone 3

- **Milestone 1–2 baseline:** Ship **Option A** (bundled SQLite `FTS5` over universal `id`, `title`, `summary`, `body`, `tags`, `aliases`, plus `identifiable` values when bound, intersected with all `kb.yaml` field & protocol tables).
- **Pre-Milestone-3 Benchmark Spike (`[[spike-search-backend-benchmark]]`):** Executed via reproducible harness [`benches/search-spike/`](../../benches/search-spike/Cargo.toml) (`cargo run --release --manifest-path benches/search-spike/Cargo.toml -- all`) on Apple Silicon (`aarch64-apple-darwin`) against a deterministic 28,000-entry synthetic multi-KB corpus (`domain`: 10,000; `timeline`: 8,000; `research`: 6,000; `draft`: 4,000; `28,008` overlapping passages at 800 chars / 160 overlap) and a 60-query labeled evaluation suite (`15` exact IDs, `15` multi-facet, `15` paraphrases including `5` deep passages >1,200 chars, and `15` true-negative / partial-overlap traps).

#### Measured Benchmark Results (28,000 entries, 28,008 passages, 60 queries)

- **Cold CLI & lazy ML init:** `fes2 --help` cold CLI p50 = **`2.94 ms`**; `fes2 query` (Option A, 28k entries) cold CLI p50 = **`78.97 ms`** (p95 = **`80.45 ms`**). Lazy ONNX runtime initialization (`fastembed 8.0.0`) measured **`417.4 ms`** for `AllMiniLML6V2Q` (`23 MB`, 384-dim) and **`399.1 ms`** for `Xenova/ms-marco-MiniLM-L-6-v2` quantized (`22 MB`).

| Architecture | Build (Lex / Embed / Vec) | Inc-10 Update | Disk Footprint | Warm p50 / p95 | Recall@10 | NDCG@10 | `match: none` Acc (FPR) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Option A:** SQLite FTS5 BM25 + Facets | `3,409 ms` (`3.4s` / `0` / `0`) | `74.4 ms` | `75.7 MB` | `6.70` / `47.58 ms` | `0.867` | `0.658` | `0.600` (`0.400`) |
| **Candidate B1:** FTS5 + `sqlite-vec` (`vec0`) + ONNX | `584,173 ms` (`3.4s` / `580.3s` / `0.47s`) | `286.1 ms` | `118.7 MB` | `29.00` / `86.52 ms` | **`0.900`** | `0.788` | `0.933` (`0.067`) |
| **Candidate B2 (HNSW):** FTS5 + `usearch` (`M=32, ef=256`) + ONNX | `604,021 ms` (`3.4s` / `580.3s` / `20.3s`) | `466.4 ms` | `124.1 MB` | `16.69` / `73.77 ms` | `0.789` | `0.672` | `0.933` (`0.067`) |
| **Candidate B2-Exact:** FTS5 + `usearch` SIMD exact + ONNX (`tau=0.38`) | `604,021 ms` (`3.4s` / `580.3s` / `20.3s`) | — | `124.1 MB` | `17.30` / **`31.31 ms`** | **`0.900`** | `0.788` | `0.933` (`0.067`) |
| **Candidate B2 (semantic-only):** `usearch` SIMD exact (`tau=0.38`) | `604,021 ms` (`3.4s` / `580.3s` / `20.3s`) | — | `124.1 MB` | `16.91` / `18.06 ms` | `0.800` | `0.685` | `0.933` (`0.067`) |
| **Candidate C:** Tantivy BM25 + `usearch` SIMD exact + Cross-Encoder | `601,021 ms` (`0.41s`* / `580.3s` / `20.3s`) | `566.2 ms` | `127.8 MB` | `35.36` / `247.88 ms` | `0.889` | **`0.829`** | `0.933` (`0.067`) |

*\*Candidate C still requires the `3,409 ms` SQLite sync in production for `kb.yaml` facets, protocol projections, graph edges, and epistemic state.*

#### Category Recall@10 / NDCG@10 Breakdown

| Architecture | Exact ID (R@10 / NDCG@10) | Multi-Facet (R@10 / NDCG@10) | Paraphrase (R@10 / NDCG@10) |
| :--- | :--- | :--- | :--- |
| **Option A** (FTS5) | `1.000` / `0.810` | `1.000` / `0.837` | `0.600` / `0.327` |
| **Candidate B1** (`sqlite-vec`) | `1.000` / `0.837` | `1.000` / `0.905` | **`0.700`** / `0.622` |
| **Candidate B2** (`usearch` HNSW) | `1.000` / `0.817` | `1.000` / `0.905` | `0.367` / `0.293` |
| **Candidate B2-Exact** (`usearch` SIMD) | `1.000` / `0.837` | `1.000` / `0.905` | **`0.700`** / `0.622` |
| **Candidate B2 (semantic-only)** | `0.700` / `0.543` | `1.000` / `0.892` | **`0.700`** / `0.622` |
| **Candidate C** (Tantivy + Rerank) | `1.000` / **`0.892`** | `1.000` / **`0.946`** | `0.667` / **`0.649`** |

#### `match: none` Threshold Calibration (`AllMiniLML6V2Q`, exact cosine) & Chunking Ablation

- **Cosine threshold calibration (`tau_cos`):**
  - `tau=0.30`: Semantic R@10 `0.889`, Hybrid R@10 `0.933`, `match: none` Acc `0.667` (FPR `0.333`)
  - `tau=0.35`: Semantic R@10 `0.844`, Hybrid R@10 `0.911`, `match: none` Acc `0.733` (FPR `0.267`)
  - **`tau=0.38` (selected):** Semantic R@10 `0.789`, **Hybrid R@10 `0.900`**, **`match: none` Acc `0.933` (FPR `0.067`)** — eliminates 5/6 partial-overlap trap false positives (`Option A` `OR`-relaxation had `0.400` FPR) while keeping paraphrase recall.
  - `tau=0.45`: Semantic R@10 `0.589`, Hybrid R@10 `0.789`, `match: none` Acc `0.933` (FPR `0.067`)
  - `tau=0.50`: Semantic R@10 `0.456`, Hybrid R@10 `0.711`, `match: none` Acc `1.000` (FPR `0.000`)
- **Whole-entry passage chunking vs. 500-char prefix truncation (`Q41–Q45` deep passages >1,200 chars):**
  - Overlapping whole-entry chunks (`800` chars, `160` overlap): **Recall@10 = `0.900`, NDCG@10 = `0.672`**
  - 500-char truncation: **Recall@10 = `0.600`, NDCG@10 = `0.352`** (`+0.300` Recall@10 and `+0.320` NDCG@10 from whole-entry chunking).

#### Backend Selection for Milestone 3 (`[[m3-6-hybrid-semantic-search-integration]]`)

**Select Option B (`SQLite FTS5` + lazy `fastembed` ONNX + `usearch` SIMD exact vector search, with SQLite `idx_vec_chunk` keyed by `content_hash`)** as the default M3.6 hybrid/semantic backend, with **cross-encoder reranking kept strictly opt-in** (`--rerank`, not always-on):

1. **Why Option B beats Candidate C (`Tantivy + Reranker`) as default:** Adding `Tantivy` cannot eliminate the `3,409 ms` SQLite sync (needed for facets, protocols, graph edges, and epistemics), so it duplicates lexical storage (`+4.0 MB`, `3` index formats). Meanwhile, cross-encoder reranking (`ms-marco-MiniLM-L-6-v2` quantized) improved overall NDCG@10 by `+0.041` (`0.829` vs `0.788`) at the cost of **7.9× slower p95 query latency** (`247.88 ms` vs `31.31 ms`), `+399 ms` lazy init, and `+22 MB` extra model weights—worth offering behind an explicit `--rerank` flag in M3.6/M4, not on every hybrid call.
2. **Why `usearch` SIMD exact beats `HNSW` and `sqlite-vec` at 28k–100k scale:**
   - **HNSW trap:** On multi-KB corpora with repetitive structural templates, `usearch` HNSW (`M=32, ef=256`) silently dropped isolated conceptual targets, collapsing paraphrase Recall@10 from `0.700` to `0.367` while running *slower* at p95 (`73.77 ms`) than `usearch` SIMD exact (`31.31 ms`). Use **SIMD exact scan** (`usearch::exact_search` or SQLite-stored `f32` vectors) below ~100k passages, switching to tuned HNSW only above 100k.
   - **`sqlite-vec` operational caveats:** `sqlite-vec v0.1.10-alpha.4` failed to compile from crates.io (`fatal error: 'sqlite-vec-diskann.c' file not found`), and `v0.1.6` requires `unsafe sqlite3_auto_extension` FFI (violating `unsafe_code = "forbid"` in workspace crates) with 2.8× slower p95 (`86.52 ms` vs `31.31 ms`). Keeping `usearch` in a Cargo feature-gated sidecar crate/module or pure-Rust SIMD dot-product over SQLite BLOBs avoids `unsafe` inside `fes2-index`.
3. **Mandatory M3.6 guardrails:**
   - **Cargo feature gating & lazy `OnceLock` init:** Default `fes2` builds and `--mode lexical` / `get` / `queue` / `patch` never compile or load ONNX/vector runtimes (`2.94 ms` `--help` preserved).
   - **Decoupled `content_hash`-keyed embedding:** Full initial CPU embedding of 28,008 passages took `580.3 s` (`9.67 min`), whereas 10-entry incremental sync + embed took `286–466 ms`. Never block `fes sync` or writes on bulk ONNX inference; embed incrementally by `content_hash` via `fes sync --embed` / background worker and report unembedded counts honestly in `not_searched` (`match` capped at `"weak"`).

## Consequences

- Daily CLI/REST/MCP workflows retain sub-10ms warm (`6.70 ms` p50) and `<3 ms` cold `--help` (`2.94 ms`) lexical + facet + protocol queries with zero ML build bloat.
- `[[m3-6-hybrid-semantic-search-integration]]` has an empirically settled architecture (`Option B`: `SQLite FTS5` + lazy `AllMiniLML6V2Q` + SIMD exact vector retrieval, `tau_cos=0.38`, `800`/`160` passage chunks, optional `--rerank` Stage 3) and a reproducible benchmark suite in `benches/search-spike/` for regression checks.

## Implementation Status

- **Shipped (`M1`, `[[spike-search-backend-benchmark]]`, `[[m3-6-hybrid-semantic-search-integration]]`):** `idx_fts` (SQLite FTS5 BM25) + facets/protocol filters, epistemic verdicts (`strong`/`weak`/`none`/`filtered`, `not_searched`, `tag_matches`/`identifier_matches`), and Option B semantic/hybrid retrieval behind the default-enabled `semantic` Cargo feature (`--no-default-features` builds a lean lexical-only binary). `fes sync --embed`, `--mode semantic|hybrid`, and opt-in `--rerank` use lazy `fastembed` ONNX (`AllMiniLML6V2Q`, `800`/`160` overlapping chunks, `tau_cos = 0.38`, `ms-marco-MiniLM-L-6-v2` quantized reranker) with **pure-Rust exact cosine dot-product over SQLite `idx_vec_chunk` `f32` BLOBs** (preserving `unsafe_code = "forbid"` without a `usearch` runtime dependency).
- **Evolved in code:** Canonical `QueryOutcome` JSON keys are `match_verdict`, `match_basis` (array), `hits`, `searched` (KBs), `not_searched`, `total`, `tag_matches`, `identifier_matches`, `facets`, `aggregations`, and `unreadable_kbs` (`docs/json-contracts.md` §3).
- **Still planned:** Preserving quoted `"exact phrase"` / `prefix*` FTS5 queries, indexing `aliases` and `identifiable` values into `idx_fts`, and vector-dimension mismatch fail-fast (`[[m3-fts5-phrase-alias-indexing-and-epistemic-enforcement]]`), plus SQL filter pushdown in `QueryPlanner` (`[[m3-large-corpus-read-lock-and-sql-query-pushdown]]`).
