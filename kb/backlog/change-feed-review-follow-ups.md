---
id: change-feed-review-follow-ups
title: "Change feed follow-ups: test meta_inline and artifact attribution, untrimmed git paths"
type: backlog_item
summary: Tests for absorbed_op attribution; keep trailing spaces in git -z paths.
effort: XS
kind: bug
priority: medium
rank: 30
status: accepted
touches:
  - fes2-engine
tags:
  - changes
---

# Change feed follow-ups: test meta_inline and artifact attribution, untrimmed git paths

## Problem

Small gaps left after the change feed's review round (PR #54):

- `meta_inline` and artifact requests (`artifact_attach`, `artifact_attach_layer`, `artifact_ingest_proviso`) now log what their sync finds under the caller (`absorbed_op` in `crates/fes2-engine/src/changes/record.rs`), but no test covers either.
- `fes changes --git` reads `git diff --name-status -z` through `run_git_ro`, which trims its output, so a path that ends in a space loses it.

## Acceptance Criteria

- Test: `meta_inline` on a KB with `meta_fields` logs `entry.patched` rows under the caller, none `external`.
- Test: an artifact attach that re-checks entries citing the source logs those entries under the caller.
- Git mode reads untrimmed output; test with a file named `trailing .md`.
- fmt, clippy, `cargo test --workspace` green.
