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
- **Whole-entry passage chunking for vectors:** When vector search is enabled in Milestone 3, long entries embed overlapping passages rather than cutting at 500 characters.

### 2. Ship Option A in Milestone 1; decide Option B vs. Option C by benchmark spike

- **Milestone 1–2 baseline:** Ship **Option A** (bundled SQLite `FTS5` over universal `id`, `title`, `summary`, `body`, `tags`, `aliases`, plus `identifiable` values when bound, intersected with all `kb.yaml` field & protocol tables).
- **Pre-Milestone-3 Benchmark Spike (`[[spike-search-backend-benchmark]]`):** Run a reproducible benchmark harness against a read-only ~28k-file multi-KB snapshot and a labeled 60-query eval set comparing **Option B** vs. **Option C** on index build/update time, disk size, cold CLI vs. warm daemon latency, Recall@10, NDCG@10, and `match: none` calibration.
- Whatever wins the spike remains **lazy-initialized** (and Cargo feature-gated) so lexical/facet/write CLI calls never load ML runtimes.

## Consequences

- Daily CLI/REST/MCP workflows get sub-10ms lexical + facet + protocol queries in Milestone 1 with exact `total` counts and zero ML build bloat.
- Choosing between SQLite-embedded vectors and Tantivy + cross-encoder reranking is settled empirically on ~28k real files.
