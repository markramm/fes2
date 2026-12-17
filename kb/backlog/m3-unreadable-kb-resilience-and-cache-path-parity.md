---
id: m3-unreadable-kb-resilience-and-cache-path-parity
title: "M3.x: Graceful per-KB degradation for unreadable folders, index-only read fallback, and cache-path doc parity"
type: backlog_item
summary: "Degrade gracefully per-KB when a library contains unreadable or sandbox-blocked folders, support explicit --from-index read fallback, and align macOS cache-path docs with actual runtime paths."
kind: feature
status: in_progress
milestone: M3
priority: medium
effort: S
rank: 13
subtask_of: m3-migration-and-production-cutover
tracks:
  - adr-0001
  - adr-0003
  - adr-0005
touches:
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tags:
  - m3
  - resilience
  - agent-ux
  - docs
---

# M3.x: Graceful per-KB degradation for unreadable folders, index-only read fallback, and cache-path doc parity

## Goal

When a multi-KB library spans multiple folders or runs inside a workspace-scoped agent sandbox, one unreadable or permission-denied KB directory should never crash whole-library operations (`health`, `orient`, `query`, `lint`) or flood stderr with per-KB warnings. Additionally, read-only/sandboxed callers with cache access should be able to opt into index-backed reads, and `docs/shadow-trial.md` should match actual runtime cache paths.

## Scope

- **Per-KB graceful degradation (`fes2-engine`, `fes2-surfaces`):**
  - Catch `PermissionError` / `EACCES` / `EPERM` and missing-root errors per KB across `health`, `orient`, `query`, and `lint`.
  - Report affected KBs in a structured `unreadable_kbs` field in JSON output and emit at most one rolled-up summary warning on stderr rather than one warning per KB.
- **Explicit `--from-index` read fallback (`fes2-index`, `fes2-engine`, `fes2-surfaces`):**
  - Add `--from-index` to `fes get` (and `fes orient`) so sandboxed or disk-restricted callers can read indexed entry content when the source KB directory is unreadable, clearly marking the response with `from_index: true` so stale-cache caveats remain explicit.
- **Cache-path documentation parity:**
  - Align `docs/shadow-trial.md` macOS cache-directory documentation with the actual runtime cache path used by `fes2 health`.

## Acceptance Criteria

- Integration tests with unreadable (`chmod 000`) KB directories verify `health`, `orient`, `query`, and `lint` succeed for readable KBs, populate `unreadable_kbs` cleanly, and emit at most one summary stderr line.
- `fes get --from-index` and `fes orient --from-index` return indexed content with `from_index: true` when the source KB folder is unreadable.
- `docs/shadow-trial.md` matches the actual cache path reported by `fes2 health`.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
