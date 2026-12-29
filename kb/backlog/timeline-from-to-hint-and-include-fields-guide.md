---
id: timeline-from-to-hint-and-include-fields-guide
title: "Improve `fes timeline` `--from`/`--to` error hint and document `--include-fields`"
type: backlog_item
summary: "`fes timeline --from ... --to ...` suggests `--format` instead of positional `START..END` or `--since`/`--until`; default query/timeline JSON omits `fields` without explicit signposting."
effort: XS
kind: docs
priority: low
rank: 70
status: accepted
touches:
  - fes2-surfaces
tags:
  - cli
  - timeline
  - hallway-friction
milestone: M4
---

# Improve `fes timeline` `--from`/`--to` hint and document `--include-fields`

## Problem

Two minor CLI discovery rough edges observed during a multi-KB stress test:

1. **Command:** `fes timeline --from 2045-01-01 --to 2065-12-31 --json`
   - **Observed (exit 2):** `INVALID_ARGUMENT: unexpected argument '--from' found` with tip: `a similar argument exists: '--format'` — unhelpful when the user wanted a range (`START..END` or `--since`/`--until`).
2. **Command:** `fes query --where "temporal.overlaps=2051" --type metric --json`
   - **Observed:** Hit objects omit frontmatter `fields` unless `--include-fields` (or `--fields`) is passed, so scripts reading `x.get('fields', {}).get('start_date')` silently get `None`.

## Scope

1. Update `fes timeline` clap help / arg handling (or add hidden aliases / clearer hint) so `--from`/`--to` directs users to `START..END` or `--since`/`--until`.
2. Mention `--include-fields` / `--fields` in `fes guide query-syntax` and `fes timeline` usage examples.

## Acceptance Criteria

- Running `fes timeline --from 2045-01-01 --to 2065-12-31` either mentions `START..END` and `--since`/`--until` clearly in the error suggestion, or is rejected with an explicit pointer instead of suggesting `--format`.
- `fes guide query-syntax` includes an example showing `--include-fields` / `--fields` when reading frontmatter values from JSON hits.
