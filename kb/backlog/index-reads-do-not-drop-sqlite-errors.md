---
id: index-reads-do-not-drop-sqlite-errors
title: "An index read that fails is an error, not a shorter answer"
type: backlog_item
summary: "On a damaged index, lint can report checked=0 errors=0 and exit 0."
effort: M
kind: bug
priority: high
rank: 0
status: proposed
---

# An index read that fails is an error, not a shorter answer

## Problem

Found in review of [[cache-recovers-from-a-damaged-index]]. Several index reads drop the errors SQLite gives them, for example `filter_map(Result::ok)` in `crates/fes2-index/src/read_ops.rs` (near line 194). On a damaged index they return fewer rows and report success, so the automatic rebuild, which starts from an error, never runs.

With the root page of `idx_entry` zeroed: `fes lint --summary` reports `checked=0 errors=0` and exits 0 where it had found an error; `fes sync` reports `indexed=0`, exit 0. `neighbors` loses edges and titles, and `query` loses snippets, when their pages are damaged. A lint gate can pass on a damaged index.

## Wanted

An index read that fails is an error, so the index is rebuilt and the command answers from a sound one.

## Acceptance Criteria

- Test: with the root page of `idx_entry` zeroed, `fes lint` rebuilds the index and reports what it did before the damage.
- No index read discards a SQLite row error without saying why.
