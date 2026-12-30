---
id: mcp-session-keeps-the-old-kb-yaml
title: A running fes mcp does not see edits to kb.yaml
type: backlog_item
summary: "The schema is read at startup only, so a type added later is refused until the session restarts."
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
tags:
  - mcp
  - sync
---

# A running `fes mcp` does not see edits to kb.yaml

## Problem

`fes mcp` loads `kb.yaml` once, at startup. Each call then syncs through `sync_for_request_per_kb` (`crates/fes2-engine/src/lib.rs`), which does not call `refresh_kb_schema`; `sync_all`, `sync_all_per_kb` and `sync_kbs_per_kb` do, so `fes serve` picks the edit up from its watcher.

Reproduced 2026-12-30: start `fes -C <kb> mcp`, add a type `zebra` to `kb.yaml`, then call `kb_create` with `entry_type: zebra` in the same session. It fails with `VALIDATION_FAILED: unknown entry type 'zebra'`. A new `fes` process shows the type in `orient`.

## Acceptance Criteria

- After an edit to `kb.yaml`, the next call in a running `fes mcp` session uses the new schema.
- A test edits `kb.yaml` between two calls of one session.
- `docs/architecture.md` ("Which edits sync sees") no longer says to restart `fes mcp`.
