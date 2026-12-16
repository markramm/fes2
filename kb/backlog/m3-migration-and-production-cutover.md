---
id: m3-migration-and-production-cutover
title: "M3: fes2 migrate, frontmatter log extraction, winning hybrid search, and production cutover"
type: backlog_item
kind: milestone
status: planned
milestone: M3
priority: high
effort: L
blocked_by:
  - m2-core-protocols-queues-and-daemon
  - spike-search-backend-benchmark
tracks:
  - adr-0001
  - adr-0002
  - adr-0003
  - adr-0004
  - adr-0005
touches:
  - fes2-model
  - fes2-patch
  - fes2-index
  - fes2-protocols
  - fes2-engine
  - fes2-surfaces
tags:
  - milestone
  - migration
  - production
---

# M3: `fes2 migrate`, frontmatter log extraction, hybrid search, and production cutover

## Goal

Migrate existing Pyrite v1 production knowledge bases (17+ KBs), skill wrappers, and external operator UIs cleanly onto **FeS2** (`fes2` / `fes`) with zero data loss, verified diff safety, and hallway-tested agent ergonomics.

## Scope

1. **`fes2 migrate` Command (`[[adr-0001]]`, `[[adr-0002]]`, `[[adr-0003]]`)**
   - Upgrade Pyrite v1 `kb.yaml` files to v2 syntax (`fields:` consolidation, 1:1 `relations:`, explicit `protocols:` bindings with slot remapping and multi-figure `financial` mappings, directed `state_machine`, and `context:` extraction)—tested in `--dry-run` mode against multi-KB production schemas early to validate every protocol slot design.
   - `--pin-ids`: Pin missing `id:` lines on legacy files under `--dry-run` unified diff preview.
   - `--extract-logs`: Move bulky frontmatter log arrays (`editorial_notes`, `revision_log`, `fact_check_log`, `drafter_log`, `manuscript_review`, `publish_audit`, `claims`, `proof_documents`) out of `.md` frontmatter into `.kb/meta/<encoded-id>.jsonl`, shrinking 700-line draft headers to slim state fields with full round-trip verification before touching originals.
2. **Winning Semantic / Rerank Search Leg (`[[adr-0004]]`)**
   - Integrate the winner of `[[spike-search-backend-benchmark]]` behind lazy initialization, Cargo feature flags, and whole-entry passage chunking.
3. **Agent Skill & External UI Cutover (`[[adr-0005]]`)**
   - Replace legacy Python CLI wrappers (`kb`, `orient.py`, `backlog.py`) in agent skills with direct `fes2` CLI commands and declarative `orient_profiles` (one profile per editorial/research role, e.g., `editorial-reviser`, `editorial-fact-checker`, `research-worker`).
   - Switch external operator UIs from raw disk byte-scanning and 1s-per-write Python CLI calls to `fes2 query` / `fes2 patch` / `/api/v2/events` SSE while keeping external GitHub/CI/Proviso-gate readers intact.

## Acceptance Criteria

- Side-by-side shadow run on operator queue summaries and conductor state checks produces 100% matching item sets against the pre-cutover baseline in `<100ms`.
- Every extracted draft in `drafts` preserves 100% of its historical pass-log entries in `.kb/meta/<encoded-id>.jsonl` and renders equivalent role-scoped output in `fes2 orient editorial-reviser <piece>` and `fes2 orient editorial-fact-checker <piece>`.
- Zero-coaching M3 Hallway Agent Test runs both a research-ticket turn and an editorial-pass turn against migrated scratch copies and logs subject-redacted feedback under `fes2/feedback/`.
