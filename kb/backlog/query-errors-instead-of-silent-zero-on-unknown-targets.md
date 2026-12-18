---
id: query-errors-instead-of-silent-zero-on-unknown-targets
title: "Query: error instead of a silent zero on unknown fields, relations, anchors and unbound protocols"
type: backlog_item
effort: S
kind: bug
milestone: M3
priority: high
rank: 0
status: proposed
touches:
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tags:
  - agent-ux
---

# Query: error instead of a silent zero on unknown fields, relations, anchors and unbound protocols

## Problem

Several query mistakes return `match=None total=0` with exit 0, indistinguishable from a real empty result. Design principle 8 says empty results are empirical findings; these are not findings, they are malformed queries. An agent will report "nothing happened" instead of fixing its query.

## Reproduction (main @ f7c6fb2, migrated 7.8k-entry timeline KB)

| `--where` | Result | Should be |
|---|---|---|
| `importnce>=9` (field typo) | `total=0` | error: unknown field, `did_you_mean: importance` |
| `importance>=nine` (non-number vs number field) | `total=0` | error: not a number |
| `temporal.overlaps=2025-03` on a KB with no `temporal` binding | `total=0` | error: no type in this KB binds `temporal` |
| `graph.reachable(relatd_events)=<id>` (relation typo) | `total=0` | error: unknown relation, `did_you_mean` |
| `graph.reachable(related_events)=pt:no-such-entry` | `total=0` | error: anchor entry not found |

By contrast, protocol column typos (`temporal.overlap`), bad ranges (`2025-13`) and bad operators (`importance=>9`) already fail with clear `INVALID_ARGUMENT` messages, so the pattern exists.

## Related

- [[m2b-protocol-slot-lint-and-schema-visibility]] covers protocol misconfiguration in `kb.yaml` and `did_you_mean` for protocol columns; this item covers query-time targets.
- `fes timeline` falls back to the `date` field when nothing binds `temporal`, while `temporal.*` does not, so the two answer the same question differently. Either both fall back (and say so) or both refuse.
- Migration could propose obvious bindings (a required `date` field means `temporal: { point: date }`) in its report.

## Acceptance

- Each case above returns `INVALID_ARGUMENT` (exit 1) with a `did_you_mean` where a near match exists, on CLI, REST and MCP.
- Fields declared on any type in the queried KBs, or present in the dynamic field index, are not errors.
- A field that exists in some searched KBs but not others is reported in `filters`, not as an error.
## Also: `IN` cannot quote values containing commas

`IN` splits on commas with no quoting, so a value such as `washington, dc` cannot appear in a list: `--where 'locatable.address IN washington, dc,washington d.c'` is parsed into the wrong values and returns a wrong count, with no error. This affects every field. Add quoting (for example `IN "washington, dc","washington d.c"`), document it, and reject an unbalanced quote with `INVALID_ARGUMENT`.

