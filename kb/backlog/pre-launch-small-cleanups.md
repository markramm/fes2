---
id: pre-launch-small-cleanups
title: "Pre-launch cleanups: duplicated helpers, a cargo doc warning, stale component pages, review-lane statuses"
type: backlog_item
summary: Small cleanups noted during the 2026-12 refactor.
effort: S
kind: refactor
priority: low
rank: 0
status: proposed
tags:
  - pre-launch
---

# Pre-launch cleanups: duplicated helpers, a cargo doc warning, stale component pages, review-lane statuses

## Problem

Small pre-launch cleanups noted during the 2026-12 refactor, each too small for its own ticket:

- Duplicated helpers: `sql_err` and `lexically_clean_path` are each defined three times with the same body, plus a few other pairs.
- `cargo doc` warns about one clap help-text link in the `fes2` crate.
- Component pages: `implements:` lists are stale (the fes2-model page omits ADR-0055, ADR-0056 and ADR-0042), and the surfaces page has a stale `lsp` tag.
- Three review-lane backlog items whose work merged are not marked done.
- The `fes2-surfaces` component page still has the old crate name (the crate is `fes2` since #50); rename it and the `touches:` links to it.

## Acceptance Criteria

- One definition of each duplicated helper, in the lowest crate that needs it.
- `cargo doc --workspace --no-deps` has no warnings.
- Component pages match the ADRs they implement; status changes made with `fes queue transition`, not by hand.
- fmt, clippy, `cargo test --workspace`, `fes lint` green.
