---
id: m4-meta-stale-diff-and-http-proviso-ingest
title: "M4: Expose meta.stale_diff for stale verifications and HTTP RPC meta.ingest_proviso parity"
type: backlog_item
summary: "Record and surface prior anchored excerpts/diffs when hash-anchored verifications go stale so UIs offer 1-click copy-edit re-confirmation, and expose Proviso sweep/verify ingest over HTTP /api/v2/rpc."
effort: S
kind: feature
milestone: M4
priority: medium
rank: 4
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0008
  - adr-0009
tags:
  - m4
  - epistemics
  - proviso
  - http
  - ui
blocked_by:
  - m2b-4-layered-artifacts-and-proviso-ingest
---

# M4: Expose `meta.stale_diff` for stale verifications and HTTP RPC `meta.ingest_proviso` parity

## Goal

Reduce verification copy-edit fatigue in editorial and research UIs by showing *what actually changed* when a hash-anchored verification flips to `Stale`, and bring Proviso ingest to parity over HTTP `/api/v2/rpc`.

## Scope

- **Stale-anchor diff (`fes2-model`, `fes2-engine`):**
  - Record a bounded snapshot/excerpt (or Git commit reference when available) alongside `value_hash` on `MetaKind::Verification` records, and surface a structured `stale_diff` (prior vs. current anchored text / unified diff) on `meta list` / `meta.stale_diff` when a verification is `Stale`.
- **HTTP RPC Proviso ingest (`fes2-engine`, `fes2-surfaces`):**
  - Expose Proviso sweep and verification manifest ingestion (`from_proviso`) cleanly through `Request::Meta` / HTTP `/api/v2/rpc` (currently CLI-only in `proviso.rs`) under standard `Authorizer` / `ReadScope` checks.

## Acceptance Criteria

- Editing one word inside a verified `^block-id` or `field:` produces a structured prior-vs-current `stale_diff` over CLI JSON and HTTP `/api/v2/rpc`.
- Proviso ingest payloads work identically over CLI and HTTP `/api/v2/rpc` with full `ReadScope`/`read_only` enforcement.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
