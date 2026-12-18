---
id: m4-agent-compact-format-and-pull-next-orient
title: "M4: Compact --format agent output, single-call queue pull-next --orient, and native multi-KB pulse"
type: backlog_item
summary: "Eliminate 2.7x-5.9x piped agent JSON token bloat via --format agent, add single-call fes queue pull-next --orient <profile> --worker <w>, and add native multi-KB fes pulse."
effort: M
kind: feature
milestone: M4
priority: high
rank: 0
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0005
tags:
  - m4
  - agent-ux
  - performance
  - convergence-review
---

# M4: Compact `--format agent` output, single-call `queue pull-next --orient`, and native multi-KB `pulse`

## Problem

Convergence Review #1 (`kb-fes2-ecosystem:2026-12-18-convergence-review-stealth-sw-dev-loop`) measured a severe token and subprocess tax in the real coding-agent hot path even though bare release `fes` runs in 6–9ms:

1. **2.7×–5.9× piped agent token bloat (`fes2-surfaces/src/lib.rs:119`):** Non-TTY piped execution auto-switches to pretty-printed JSON (`fes orient`: 1,387B text vs. 8,181B JSON; `orient builder`: 6,009B vs. 18,528B). Coding agents running CLI calls over `bash` pay this JSON overhead on every read.
2. **Multi-turn agent dispatch overhead:** Claiming a ready item and hydrating its `orient` context requires multiple CLI round-trips, and companion tools currently fork 4–24 `fes` subprocesses per multi-KB pulse/triage snapshot.

## Scope

1. **Add `--format agent` (and `FES2_FORMAT=agent`):**
   - Emit compact, token-efficient Markdown/text output plus a terse machine-parseable footer carrying `entry_ref`, `content_hash`, `frontmatter_hash`, `body_hash`, and `match_verdict` so CLI-first coding agents get structured CAS handles without paying 3–6× pretty-JSON overhead.
2. **Single-call `fes queue pull-next --orient <profile> --worker <w>`:**
   - Atomically claim the top ready item and return its budgeted `orient` context (plus `content_hash` / lease TTL) in one `<15ms`, `<1,500`-token call.
3. **Native multi-KB `fes pulse` / triage summary:**
   - Aggregate Tier-1 blockers (`asks`, stale leases, lint errors), Tier-2 ready work, and active leases across all KBs in the active library in one native Rust pass without Node subprocess fan-out.

## Acceptance Criteria

- `--format agent` reduces byte/token output on `orient` and `query` by `>= 2.5×` compared to `--format json` while preserving `entry_ref` and CAS hashes.
- `fes queue pull-next --orient <profile> --worker <w>` claims and returns oriented context in one command with atomic lease acquisition.
- Multi-KB `fes pulse` runs in `<50ms` across a 5-KB library with zero subprocess fan-out.
