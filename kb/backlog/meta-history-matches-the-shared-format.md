---
id: meta-history-matches-the-shared-format
title: "Meta records that the file or a later record overrides are reported as history"
type: backlog_item
summary: "Pass the seven rebuild vectors Pyrite added or changed on 2026-12-23."
effort: M
kind: bug
priority: high
rank: 0
status: accepted
touches:
  - fes2-model
  - fes2-engine
tracks:
  - adr-0001
tags:
  - meta
  - conformance
  - interop
---

# Meta records that the file or a later record overrides are reported as history

## Problem

Pyrite's format conformance suite (level L0, `dev` at `8995bbdd`) run against FeS2 through `scripts/conformance-adapter.py` gives 219 passed, 8 failed. Pyrite added and changed `meta/rebuild` vectors on 2026-12-23, after our pinned copy. FeS2 did not regress, but the two tools now disagree about which records are current.

| Rule | Vectors that fail |
| --- | --- |
| A record that the entry file overrides is listed as `history`, not only its path under `both` | `file-carries-the-sub-key`, `file-null-wins`, `whole-field-in-the-file` |
| An `inlined` marker retires the records it names | `inlined-marker-takes-plain-ids`, `inlined-records-are-history`, `inline-partial-then-the-rest` |
| A list item recorded after a whole value that is not a list is history, and does not replace the value | `whole-field-item-after-value` |
| `steps[]` sub-keys declared as meta | `superseded-is-history` (see Decision) |

## Decision

Decided by the maintainer on 2026-12-29: `steps[].done` cannot be declared as meta. FeS2 keeps refusing it (`docs/meta-format.md`, 1.1), so a record's hash never depends on `kb.yaml`. Pyrite's vector is the side that changes; until it does, `superseded-is-history` is a recorded known gap here, with this reason. FeS2 already treats a superseded record as history; keep a test for that on a field that may be declared.

## Acceptance Criteria

- The seven vectors in the first three rows pass, both in the Rust tests that read the vendored copy and through Pyrite's runner.
- The vendored copy in `tests/conformance/pyrite/` is refreshed with `scripts/sync-pyrite-conformance.py` from the Pyrite commit named above, and its pin updated. `superseded-is-history` is an explicit known gap that fails the test if it starts to pass.
- No vector that passed before fails now, and FeS2's own meta vectors still pass.
- Reading a ledger written before this change gives the same current values, except where a rule above says otherwise. Nothing rewrites existing ledgers.
- `docs/meta-format.md` states the three rules.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
