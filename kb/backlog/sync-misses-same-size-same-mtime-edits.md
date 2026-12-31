---
id: sync-misses-same-size-same-mtime-edits
title: "Sync misses an edit that keeps a file's size and mtime"
type: backlog_item
summary: "Change detection compares only mtime and size, so some edits leave the index stale until a full rebuild."
effort: S
kind: bug
priority: medium
rank: 16
status: review
touches:
  - fes2-index
tags:
  - sync
  - doc-pass-leads
---

# Sync misses an edit that keeps a file's size and mtime

## Problem

`compute_changed_paths` in `crates/fes2-index/src/sync/links.rs` treats a file as unchanged when its modification time and size both match the stored values. An edit that keeps the size and restores or preserves the mtime is missed, and the index stays stale until a full rebuild. This can happen with `git checkout` on filesystems with coarse timestamps, with tools that preserve mtimes (`rsync -t`, `cp -p`, archive extraction), and with two same-size writes inside one timestamp tick.

## Wanted

Decide and write down what `fes sync` promises here. Options, cheapest first:

1. Document the limit and point to the full rebuild as the remedy.
2. Treat files whose mtime is within the filesystem's timestamp resolution of the last sync as changed (the "racy git" rule).
3. Compare a content hash when mtime and size match, for files below a size limit.

## Decision

Maintainer, 2026-12-29: Option 2, and document the cases it still misses, such as tools that preserve an old mtime, with the full rebuild as the remedy.

## Acceptance Criteria

- The chosen promise is stated in the sync documentation.
- If option 2 or 3 is chosen: a test rewrites a file with the same size and mtime and sees it re-indexed.

## Outcome

The rule itself was already on `main` from PR #11 (2026-12-21), before this ticket was filed; the Problem section describes the code without `sync/racy.rs`. This change states the promise, its limits and the remedies in `docs/architecture.md` ("Which edits sync sees") and `fes sync --help`, and tests them in `crates/fes2-index/tests/sync_racy_mtime.rs`.
