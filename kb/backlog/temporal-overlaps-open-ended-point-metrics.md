---
id: temporal-overlaps-open-ended-point-metrics
title: "Treat `temporal` protocols without an `end` mapping as point-in-time in `temporal.overlaps`"
type: backlog_item
summary: "Entries declaring `protocols: { temporal: { start: start_date } }` with no `end` field match future `temporal.overlaps=YYYY` queries as if they extend to +∞."
effort: S
kind: bug
priority: medium
rank: 0
status: accepted
touches:
  - fes2-protocols
  - fes2-index
tags:
  - temporal
  - query
  - hallway-friction
milestone: M4
---

# Treat `temporal` protocols without an `end` mapping as point-in-time

## Problem

In that test, `lore:metric` declares only a start date (a single snapshot, not a range):

```yaml
protocols:
  temporal: { start: start_date }
```

- **Command:** `fes query --where "temporal.overlaps=2051" --type metric --json`
- **Expected:** Zero metric snapshots overlap 2051 (metrics exist at `2026-01-01`, `2055-01-01`, `2080-01-01`, `2126-01-01`, `2039-10-01`, `2058-06-01`, `2068-01-01`).
- **Observed (exit 0):** Returned **3 metrics**: `met-co2-2026` (`2026-01-01`), `met-ewaste-2026` (`2026-01-01`), and `met-fusion-q-2039` (`2039-10-01`).
- **Hypothesis:** When projecting `temporal` rows, an absent `end` binding is treated identically to a declared-but-null `end_date` (open-ended `[start, +∞)`). Open-ended `[start, +∞)` makes sense for living characters (`death_date` omitted) or ongoing eras/factions, but produces false positives for point-in-time events, scenes, and snapshots that have no `end` slot at all.

## Scope

1. Distinguish two schema cases in the `temporal` protocol projector:
   - Schema **does not bind `end`** (point-in-time type): project `[start, start]`.
   - Schema **binds `end`** and an entry leaves that field unset (ongoing interval): project open-ended `[start, +∞)`.
2. Alternatively, allow an explicit `open_ended: true|false` option in `protocols.temporal` and document default behavior in `fes guide schema` and `fes guide query-syntax`.

## Acceptance Criteria

- A type with `protocols.temporal: { start: start_date }` (no `end`) at `2026-01-01` matches `temporal.overlaps=2026` and does **not** match `temporal.overlaps=2051`.
- A type with `protocols.temporal: { start: birth_date, end: death_date }` with `death_date` omitted still matches `temporal.overlaps=2051` when `birth_date <= 2051`.
- Regression tests cover both cases.
