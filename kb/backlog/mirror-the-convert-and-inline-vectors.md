---
id: mirror-the-convert-and-inline-vectors
title: "Test `fes migrate` against Pyrite's shared convert and inline vectors"
type: backlog_item
summary: "The sync script skips `meta/convert` (12 vectors) and `meta/inline` (5), so nothing checks that both tools move meta out of a file, and back, the same way."
effort: M
kind: feature
priority: high
rank: 9
status: accepted
blocked_by:
  - shared-vectors-follow-pyrite-dev
touches:
  - fes2-engine
  - fes2-model
tags:
  - conformance
  - meta
  - interop
milestone: M5
---

# Test `fes migrate` against Pyrite's shared convert and inline vectors

## Problem

`VECTOR_CLASSES` in `scripts/sync-pyrite-conformance.py` is `hash`, `filename`, `parse`, `rebuild`. Pyrite also publishes `meta/convert` (what `kb meta move` leaves in the file and the ledger) and `meta/inline` (the way back). FeS2 has four vectors of its own for these under `tests/conformance/meta/`, but none of the shared ones.

A KB can be moved by one tool and inlined by the other. Without shared vectors, a difference shows up as changed bytes or lost values in someone's KB.

## Scope

1. Add `convert` and `inline` to `VECTOR_CLASSES` and sync them.
2. Run each through FeS2's conversion. `crates/fes2/tests/meta_format_conformance_convert/` already does this for FeS2's own vectors; extend it to read the mirrored ones if their shape allows.
3. Compare exactly what Pyrite's `conformance/README.md` says is graded. Values a tool chooses for itself, such as record ids, times and author, are compared only where it says so.
4. Each mismatch is one of: a FeS2 bug (fix it here if small, otherwise file it), a Pyrite bug (report it on the PR), or a question the format leaves open (for the maintainer).

## Acceptance Criteria

- All mirrored `convert` and `inline` vectors run in the normal test suite.
- Each one passes, or is listed with a linked ticket and a one-line reason. A listed vector that starts passing fails the test.
- No mirrored vector is edited.
