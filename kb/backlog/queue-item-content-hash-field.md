---
id: queue-item-content-hash-field
title: "Include content_hash on QueueItem and QueueAskItem"
type: backlog_item
effort: S
kind: feature
milestone: M4
priority: medium
rank: 0
status: accepted
tags:
  - queue
  - cas
  - api
---

# Include content_hash on QueueItem and QueueAskItem

## Problem

`QueueItem` and `QueueAskItem` omit `content_hash`. Companion apps (`lodestone`, `touchstone`) that issue CAS-guarded queue mutations (`approve`, `request_changes`, `answer_ask`) must execute a second batched `get_many` call across every active queue item on every snapshot/SSE tick solely to hydrate `content_hash`.

Split from item 3 of [[m4-opspec-single-registry-and-index-dep-closure]] on 2026-12-22; `kb_generation` stays there.

## Proposal

- Project `content_hash` (already stored in SQLite index rows) onto `QueueItem` and `QueueAskItem` in `fes2-model` and `fes2-engine`.
- Preserve backwards compatibility for existing CLI/JSON/MCP consumers by adding an additive field.

## Acceptance Criteria

- `queue board`, `queue ready`, `queue review-queue`, `queue asks`, and `queue pull-next` populate `content_hash` on returned items across CLI, HTTP RPC, and MCP.
- Schema snapshot and contract tests cover the new field.
