---
id: m3-hallway-queue-board-bounds-and-ready-filters
title: "Hallway: bound queue board output/settled lanes and add type/tag/where filters to queue ready"
type: backlog_item
kind: feature
status: accepted
milestone: M3
priority: high
rank: 20
effort: M
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0005
tags:
  - m3
  - queue
  - hallway-test
  - ux
---

# Hallway: bound `queue board` output/settled lanes and add type/tag/where filters to `queue ready`

## Goal

Prevent `fes queue board` from overflowing agent context windows on real multi-thousand-entry KBs and give `fes queue ready` the same composable filtering ergonomics as `fes query`.

## Scope

1. **Bounded `fes queue board` (`--limit`, `--lane`, `--summary`, `--include-settled`):**
   - In M3 hallway testing, `fes queue board -k <research-kb> --format text` emitted `1,228,083` bytes (~1.2 MB), and `fes queue board -k <triage-kb>` emitted `207,474` bytes opening with `51` `[cancelled]` entries before showing `[open]`. Long/multi-line `awaiting=...` parked notes also bloat `[blocked]`.
   - Exclude settled states (`done`, `cancelled`, `wont_do`, `retired`) from `queue board` by default (opt-in via `--include-settled`), apply a sensible default per-lane cap (configurable via `--limit <N>` / `--limit 0`), add `--lane <LANE>` and `--summary`, and collapse/truncate long `awaiting=...` strings in text rendering.
2. **Filtering on `fes queue ready`:**
   - Support `-t/--type`, `--tag`, and `-w/--where` filters on `fes queue ready` (consistent with `fes query`) so agents can narrow ready work without dumping `--limit 0` and scanning manually.

## Acceptance Criteria

- `fes queue board` omits settled lanes by default, caps per-lane rows in text mode, truncates long `awaiting=...` values, and supports `--limit`, `--lane`, `--summary`, and `--include-settled`.
- `fes queue ready` supports `-t/--type`, `--tag`, and `-w/--where` filtering matching `fes query` syntax.
