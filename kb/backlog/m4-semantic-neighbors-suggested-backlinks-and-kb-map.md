---
id: m4-semantic-neighbors-suggested-backlinks-and-kb-map
title: "M4.x: Semantic neighbors, suggested backlinks, and 2D KB visual map API"
type: backlog_item
summary: "Build derived entry centroids, k-NN semantic neighbors, unlinked suggested-backlink and duplicate/contradiction triage, and ReadScope-filtered 2D projection coordinates on top of M3.6 idx_vec_chunk."
effort: L
kind: feature
milestone: M5
priority: medium
rank: 6
status: proposed
touches:
  - fes2-model
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0004
  - adr-0010
tags:
  - m4
  - semantic
  - graph
  - visualization
  - api
subtask_of: m4-editor-lsp-and-polish
---

# M4.x: Semantic neighbors, suggested backlinks, and 2D KB visual map API

## Goal

Extend `[[m3-6-hybrid-semantic-search-integration]]` beyond query-time retrieval so external UIs and agents can use local embeddings as a KB-wide semantic substrate for suggested backlinks, structural blind-spot detection, and interactive 2D KB cartography—while keeping vectors strictly derived in SQLite cache and never conflating inferred similarity with authored links.

## Scope

- **Entry-Level Centroids (`fes2-index`):** Compute and maintain normalized `f32` entry centroids (`idx_vec_entry`) aggregated from `idx_vec_chunk` (`model_id`, `dim`, `char_start`/`char_end`, L2-normalized passage vectors), cleanly invalidated by `content_hash` or `model_id` change.
- **Semantic-Graph Diff & Suggested Backlinks (`fes2-index`, `fes2-engine`):**
  - Surface nearest semantic neighbors excluding already-linked entries (`idx_links`) to propose candidate backlinks, typed relation suggestions (`supports`, `depends_on`), and cross-KB bridges anchored down to matching passage offsets.
  - Flag high-similarity near-duplicates (`create` / triage assistance) and high-similarity pairs carrying conflicting claims/statuses for epistemic review.
  - Keep all semantic suggestions strictly labeled as derived/inferred (`never` written automatically into canonical Markdown or `.kb/meta/*.jsonl`); promotion happens explicitly via `fes patch`.
- **Optional `orient` Context & 2D Visual Map API (`fes2-model`, `fes2-engine`, `fes2-surfaces`):**
  - Expose optional `source: semantic_neighbors` section support in `orient_profiles` for bounded cold-start discovery on sparsely linked entries.
  - Expose `semantic_neighbors` and `semantic_map` (UMAP/PaCMAP-style deterministic 2D coordinates paired with epistemic state, `type`, and link edges) via `/api/v2/rpc` for external UIs.
  - Enforce `ReadScope` pre-filtering (`[[adr-0010]]`) before both neighbor ranking and 2D projection fitting so restricted KBs never leak or distort unauthorized callers' views.

## Acceptance Criteria

- Suggested backlinks and semantic neighbors strictly respect `ReadScope`, filter by `model_id`/`dim`, and carry passage offset attribution from `idx_vec_chunk`.
- 2D map coordinates are reproducible, derived solely in `FES2_CACHE_DIR` SQLite storage, and zero canonical KB files are modified automatically.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
