---
id: m2a-coordination-leases-orient-commit-mcp
title: "M2a: Daemon service foundation, WAL leases, role orient, commit, MCP, and ADR-0008 epistemics"
type: backlog_item
blocked_by:
  - m1-storage-patcher-and-core-cli
effort: M
kind: milestone
milestone: M2
priority: high
rank: 0
status: accepted
subtask_of: m2-core-protocols-queues-and-daemon
touches:
  - fes2-model
  - fes2-index
  - fes2-protocols
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0002
  - adr-0003
  - adr-0005
  - adr-0008
  - adr-0009
---

# M2a: Daemon service foundation, WAL leases, role `orient`, `commit`, MCP, and `ADR-0008` epistemics

## Goal

Ship the persistent service daemon foundation and multi-agent coordination loop—enabling CLI, MCP tools, and downstream apps to share one warm `fes2 serve` engine (with zero-ceremony local WAL fallback when stopped), claim queued items over SQLite WAL leases, orient cleanly within word budgets, commit scoped changes without colliding on `.git/index`, and enforce `[[adr-0008]]` primary-source verification rules.

## Scope

1. **Service Daemon Foundation & Wire Contract (`fes2 serve`, `[[adr-0003]]`, `[[adr-0009]]`)**
   - Add `Serialize + Deserialize` on `Request`, tagged RPC outcome envelopes, and explicit `Principal` context on `Engine::execute`.
   - Ship core `fes2 serve` (loopback `127.0.0.1` + optional Unix socket) holding a warm `EngineSession`, OS `notify` watcher, serialized write queue, `/api/v2/*` REST + `/api/v2/events` SSE (`Host`/`Origin` guards + `0600` token + `HttpOnly` cookie exchange), and Streamable HTTP `/mcp`.
   - Auto-route local CLI calls through a running local daemon socket/loopback with clean fallback to direct SQLite WAL when stopped.
2. **`claimable` Protocol & WAL Queue Engine (`[[adr-0002]]`)**
   - Implement `idx_lease` atomic `BEGIN IMMEDIATE` TTL leases (`claim`, `heartbeat`, `release`), projecting `effective_status = in_progress` without dirtying `.md` files.
   - Pull-kanban `queue` commands (`board` lanes/WIP/gates, `ready`, `oldest`, `retest_due`, `claims`, `transition`, `log`, `submit`, `review`, `absorb`).
3. **Complete Role-Profiled `orient` (`[[adr-0003]]`, `[[adr-0005]]`)**
   - Enforce `keep` field filtering, `cap_words`, `meta_tail` slices, cross-KB `via` hop annotations, and `fes2 orient <profile> <id> --claim WHO --ttl 45m` (exiting `4` with empty stdout if the lease race is lost).
4. **Safe Path-Scoped Git Commit (`fes2 commit`, `[[adr-0003]]` §4)**
   - Lock `.git/index.lock` briefly and advance *both* `HEAD` and specified `.md` + `.kb/meta/` paths (including moved/deleted paths) while leaving unrelated staged changes intact.
5. **Core Static MCP Server & Bundled Skills (`fes2 mcp`, `mcp-setup`, `skill install`)**
   - Expose read (`readOnlyHint: true`) and write (`readOnlyHint: false`, including `kb_feedback`) MCP tools over stdio and the daemon's Streamable HTTP `/mcp`, `isError: true` refusals with `did_you_mean`, `fes2 mcp-setup [--project]`, and `fes2 skill install`.
6. **`ADR-0008` Epistemic Policy & Proviso Ingest (`[[adr-0008]]`, `[[adr-0001]]`)**
   - Enforce `source_tier` (`1A`|`1B`|`2`|`3`) validation so bare `kb:*` self-citations or Tier `3` alone cannot promote entries to `verified`.
   - Record double-ended metadata (`source_hash`, `layer_hash`, `source_locator`, `source_excerpt`, `as_of`), editorial verdicts (`verified`/`wrong`/`overstated`/`understated`/`unconfirmed`), `status: verified` vs. `epistemic_state` lint warnings, and `meta sweep --from-proviso -` (accepting only clean `VerifiedAbsence`).

## Acceptance Criteria

- With `fes2 serve` running, CLI, Streamable HTTP `/mcp`, and an SSE client observe the same writes and live events; with `fes2 serve` stopped, identical CLI workflows succeed against direct SQLite WAL.
- Two concurrent workers calling `fes2 orient dev <id> --claim ...` result in one exit `0` (with context + active WAL lease) and one exit `4` (empty stdout), zero `.md` byte mutations, and a subsequent `queue submit` (`accepted -> review`) succeeding cleanly on disk.
- `fes2 commit <id>` in a repo with unrelated staged changes commits only `<id>`'s `.md` and `.kb/meta/` files and leaves `git status` showing unrelated staged hunks intact.
- Attempting `meta verify` citing only another `kb:*` entry fails tier policy validation under default `kb.yaml`, and importing a `RateLimited`/`AccessBlocker` Proviso payload via `--from-proviso -` is refused as a negative sweep.
- Full `pyrite sw` 5-Act workflow passes end-to-end across CLI and MCP in CI and passes a fresh Zero-Coaching Hallway Agent Test.
