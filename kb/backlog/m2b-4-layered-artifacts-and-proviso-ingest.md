---
id: m2b-4-layered-artifacts-and-proviso-ingest
title: "M2b-4: Layered source artifacts, log slice locators, and Proviso auto-ingest"
type: backlog_item
summary: "Add configured external archive roots and .kb/artifacts/ storage with fes artifact attach, attach-layer, ingest --from-proviso, verify (wired into lint), line/row locators, and layer_hash staleness."
effort: S
kind: feature
milestone: M2
priority: medium
rank: 4
status: accepted
subtask_of: m2b-protocols-query-algebra-and-rest-sse
touches:
  - fes2-model
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0008
  - adr-0009
tags:
  - m2b
  - artifacts
  - proviso
  - epistemics
blocked_by:
  - proviso-sweep-schema-alignment-and-fallback
  - proviso-verify-from-proviso-and-tier-guard
  - proviso-manifest-archive-resolver-for-m2b4
---

# M2b-4: Layered source artifacts, log slice locators, and Proviso auto-ingest

## Goal

Connect FeS2 verifications directly to raw source artifacts and derived OCR/transcript layers with deterministic `layer_hash` invalidation and Proviso manifest auto-ingest ([[adr-0008]] §4, [[adr-0009]] §3).

## Scope

- Support configured read-only external archive roots (e.g. `$PROVISO_ARCHIVE`) alongside gitignored `.kb/artifacts/`.
- Implement `fes artifact attach`, `fes artifact attach-layer` (OCR text, transcripts, extracted tables keyed by `(source_hash, layer_hash)` with `verbatim_text_layer`), `fes artifact ingest --from-proviso -`, and `fes artifact verify` wired into `fes lint`.
- Support first-class line/row slice locators (`line:1420`, `lines:1420-1435`) and optional `source_artifact` FTS5 search hits.

## Acceptance Criteria

- `fes artifact ingest --from-proviso -` attaches raw blobs and derived layers automatically; re-attaching a newer OCR layer flags claims anchored to superseded `layer_hash`es for re-verification.
- `fes artifact verify` (and `fes lint`) detects missing or tampered artifact blobs.
