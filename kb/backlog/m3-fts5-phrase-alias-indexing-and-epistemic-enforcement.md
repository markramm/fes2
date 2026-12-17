---
id: m3-fts5-phrase-alias-indexing-and-epistemic-enforcement
title: "M3.x: Fix FTS5 exact-phrase/prefix queries, index aliases/identifiable, and close epistemic ReadScope and propagation bugs"
type: backlog_item
summary: "Preserve quoted exact phrases and prefix* operators in FTS5 parsing, index aliases and identifiable fields into idx_fts, enforce ReadScope filtering in compute_epistemic_summary, prevent evidence-free status self-promotion, deactivate refuted edges, and honor kb.yaml epistemic policy."
kind: bug
status: accepted
milestone: M3
priority: high
effort: M
rank: 22
subtask_of: m3-migration-and-production-cutover
tracks:
  - adr-0004
  - adr-0008
  - adr-0010
touches:
  - fes2-protocols
  - fes2-index
  - fes2-engine
tags:
  - m3
  - search
  - fts5
  - epistemics
  - p1
---

# M3.x: Fix FTS5 phrase/alias indexing and close epistemic `ReadScope` and propagation bugs

## Goal

Restore accurate lexical search behavior (`"exact phrase"`, `prefix*`, `aliases`, and `identifiable` matching) and close soundness and confidentiality gaps in the truth-functional epistemic engine (`[[adr-0004]]`, `[[adr-0008]]`, `[[adr-0010]]`).

## Scope

- **FTS5 phrase, alias & vector-dimension parity (`crates/fes2-index/src/fts_backend.rs`, `schema_sql.rs`, `sync_entry.rs`, `vec_store.rs`):**
  - Update `parse_query_tokens` to preserve quoted `"exact phrase"` queries and `prefix*` terms rather than stripping `"` and relaxing phrases into unordered `OR` queries.
  - Index `aliases` and `identifiable` values into `idx_fts` per `[[adr-0004]]` §2.
  - Fail fast with an actionable rebuild error whenever the configured embedding model's vector dimension differs from the stored `idx_vec_chunk.dim` metadata.
- **Epistemic soundness & `ReadScope` enforcement (`fes2-index/src/epistemic.rs`, `fes2-protocols/src/project_helpers.rs`, `sync_entry.rs`):**
  - Filter `supported_by`, `contradicted_by`, and `compromised_premises` in `compute_epistemic_summary` against `ReadScope` so restricted `<kb>:<id>` entry IDs never leak across visibility boundaries (`[[adr-0010]]` §3.6).
  - Stop frontmatter `status: supported` from self-promoting `EpistemicState` to `Supported` with zero backing verifications.
  - Deactivate incoming `supports`/`contradicts` edges whose source entry is `Refuted` (`[[adr-0008]]` §1).
  - Fix `is_promoting_verification` so it requires valid provenance (never promoting empty `source_tier` and `source_ref`), recognizes `<kb>:<id>` cross-KB refs (not only literal `kb:`), and honors `kb.yaml` `epistemic.require_primary_tier`.

## Acceptance Criteria

- FTS5 tests confirm `"exact phrase"` matches contiguous phrases only, `prefix*` matches prefixes, and queries match `aliases` and `identifiable` fields.
- Epistemic tests verify `ReadScope` redacts restricted cross-KB IDs, `status: supported` without verifications does not promote to `Supported`, `Refuted` sources do not keep `contradicts`/`supports` edges active, and `kb.yaml` `epistemic.require_primary_tier` is honored.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
