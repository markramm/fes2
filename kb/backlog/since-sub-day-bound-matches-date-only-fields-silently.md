---
id: since-sub-day-bound-matches-date-only-fields-silently
title: "query/timeline --since: sub-day bounds match date-only fields silently, and --since is not modification time"
type: backlog_item
effort: S
kind: bug
milestone: M3
priority: medium
rank: 0
status: proposed
touches:
  - fes2-index
  - fes2-surfaces
tags:
  - agent-ux
---

# query/timeline --since: sub-day bounds match date-only fields silently, and --since is not modification time

## Problem

`query --since` and `timeline --since` accept an RFC3339 timestamp, but date-only fields (`YYYY-MM-DD`) match any timestamp on that day. On a migrated timeline KB, `--since 2026-12-17T23:45:00Z` returns the same 3 entries as `--since 2026-12-17`. A caller asking a sub-day question gets whole-day answers with no warning. (`--since 15m` is rejected; relative values are converted by callers.)

There is a second, larger confusion behind the report: callers wanted "entries changed in the last 15 minutes", but `--since` filters on the entry's own date field, not on when it changed. That question belongs to the change feed in [[m4-stateless-change-feed-batch-patch-and-move-link-rewrite]].

## Reproduction (main @ 3369a86)

```bash
fes query --since 2026-12-17T23:45:00Z --json | jq .total   # 3
fes query --since 2026-12-17 --json | jq .total             # 3
```

## Acceptance

- Results or `filters` state the precision used when a sub-day bound meets date-only values (for example `since_precision: day`), or the comparison is defined and documented (date-only = whole-day interval; matches if the interval overlaps).
- `--help` for `--since` says it filters on the entry's date field, and points to the change feed for modification time.

## Source

Reported by the companion-tool work (Lodestone filters client-side); reproduced here.
