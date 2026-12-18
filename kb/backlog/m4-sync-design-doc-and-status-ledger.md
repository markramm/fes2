---
id: m4-sync-design-doc-and-status-ledger
title: "M4: Reconcile kb/design.md status ledger and milestone rollups with shipped crates"
type: backlog_item
summary: "Bring kb/design.md shipped vs. planned sections and M2/M3 milestone rollups into sync with shipped crates (notify watcher, concurrent WAL readers, M2b-4 artifacts, and completed M3 cutover items)."
effort: XS
kind: docs
milestone: M4
priority: medium
rank: 0
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0006
  - adr-0009
tags:
  - m4
  - docs
---

# M4: Reconcile `kb/design.md` status ledger and milestone rollups with shipped crates

## Problem

`kb/design.md` (last updated 2026-12-16) lags the shipped codebase across multiple sections:

- Lists OS `notify` daemon watching and concurrent WAL readers (`[[m3-daemon-notify-watcher-and-concurrent-wal-readers]]`) under "Where the code does not match yet" even though both are shipped and documented in `README.md`.
- Lists M2b-4 layered primary-source artifacts (`[[m2b-4-layered-artifacts-and-proviso-ingest]]`) as planned even though `fes artifact` and HTTP/Proviso ingest are shipped.
- Lists completed M3 cutover hardening items (`[[m3-queue-claim-validation-lease-ownership-and-cache-split-brain]]`, `[[m3-large-corpus-read-lock-and-sql-query-pushdown]]`, `[[m3-fts5-phrase-alias-indexing-and-epistemic-enforcement]]`, and all 5 `cutover-*` tickets) as active/open.
- Milestone rollups (`[[m2-core-protocols-queues-and-daemon]]`, `[[m2b-protocols-query-algebra-and-rest-sse]]`, `[[m3-migration-and-production-cutover]]`) still sit at `planned` with stale child checklists.

## Scope

- Update `kb/design.md` "Shipped in `crates/` today" and "Where the code does not match yet" to accurately match `crates/` and `README.md`.
- Reconcile the Architecture Map rows and milestone rollup checklists (`m2-*`, `m2b-*`, `m3-*`) with current `done` vs. open child items.

## Acceptance Criteria

- Every item under "Where the code does not match yet" in `kb/design.md` points to an actually open backlog item.
- `README.md` and `kb/design.md` agree on shipped vs. planned capabilities.
- `fes -C kb lint` passes with zero errors or broken links.
