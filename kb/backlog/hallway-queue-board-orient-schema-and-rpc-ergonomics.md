---
id: hallway-queue-board-orient-schema-and-rpc-ergonomics
title: "Fix queue board duplicate leased lanes, orient budget hint, schema output, and daemon RPC defaults"
type: backlog_item
summary: "Deduplicate leased items in queue board, align ready counts with depends_on blockers, fix orient --budget truncation footer, expose state_machine/orient_profiles in schema, and add serde defaults + docs for daemon RPC and .fes2-library.toml."
effort: S
kind: bug
milestone: M2
priority: high
rank: 2
status: accepted
touches:
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0002
  - adr-0003
  - adr-0005
  - adr-0009
tags:
  - hallway
  - queue
  - orient
  - daemon
---

# Fix queue board duplicate leased lanes, orient budget hint, schema output, and daemon RPC defaults

## Context

Identified in the post-merge zero-coaching hallway test (`local-hallway-feedback/2026-12-16-post-merge-queue-serve-mcp.md`).

## Scope

1. **`queue board` lane deduplication & blocker consistency:**
   - Fix `queue board` projecting leased items into both `In Progress` and the raw status lane (`in_progress`) in text and JSON output.
   - Align `ready=N` summary count vs `[Ready] (M)` lane membership (or clearly label blocked `accepted` items) and include `depends_on` blocker IDs alongside `blocked_by` on `QueueItem` JSON.
2. **`orient --budget` rendering:**
   - Fix `[body truncated — omit --max-lines for full body]` printed by `orient --budget` in text mode (reference `--budget` instead of `--max-lines`) and preserve Markdown paragraph newlines when truncating by word budget.
3. **`fes schema` completeness:**
   - Expose `state_machine` transition edges (`from -> to`, `reason_required`) and `orient_profiles` definitions in `fes schema` text and JSON output, and remove the misleading `rejected -> deprecated -> superseded` arrow join for unordered `states`.
4. **`fes2 serve` HTTP RPC & library config ergonomics:**
   - Add `#[serde(default)]` / null-tolerant defaults across remaining `/api/v2/rpc` request fields (`queue_ready.limit`, `create.tags`, `queue_claim.ttl_secs: null`) and list RPC operation shapes in `GET /api/v2`.
   - Document `.fes2-library.toml` schema in `--help` and `KB_NOT_FOUND` hints, make `fes2 serve --jsonl` emit single-line NDJSON on startup, normalize `fes init .` output path, and avoid emitting SSE `lease.changed` for noop `release`.

## Acceptance Criteria

- Claimed items appear in exactly one `In Progress` lane in `queue board --format json` and `--format text`.
- `orient --budget N --format text` never cites `--max-lines` and preserves Markdown line breaks.
- `fes schema --format json` includes `state_machine.transitions` and `orient_profiles` details.
- Minimal `POST /api/v2/rpc` payloads (`{"op":"queue_ready","params":{}}`, `{"op":"create","params":{...}}` without `tags`) succeed cleanly.
