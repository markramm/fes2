---
id: each-dropped-index-error-says-why
title: Each dropped index error says why
type: backlog_item
summary: Three index reads in the engine and the daemon still drop an error with no reason given.
effort: XS
kind: chore
priority: low
rank: 0
status: proposed
touches:
  - fes2-engine
  - fes2-surfaces
---

# Each dropped index error says why

## Problem

Left over from [[index-reads-do-not-drop-sqlite-errors]], which asks that no index read discards a SQLite error without saying why. PR #102 made the reads that answer a query pass the error on, and put a comment on most of the few that still drop it. The review of that PR found one without a comment. A search of `main` at `7a9bfdf2` finds three places:

- `locate_indexed_entry` in `crates/fes2-engine/src/read/locate.rs`: `ensure_indexed_kb_accessible(…).is_ok()` takes any error for "the part before the colon is not a KB".
- `change_log_epoch().unwrap_or_default()` in `crates/fes2/src/daemon/unix_session.rs`: a subscriber gets no `epoch`, as if the log had none.
- `sync_kbs_per_kb(…).ok()` and `sync_all_per_kb().ok()` in `crates/fes2/src/daemon/watch.rs`: a background sync that fails says nothing.

From reading the code, none of them shortens the answer to a query. None was tried on a damaged index.

## Wanted

At each place, either pass the error on or say in a comment why it is safe to drop.

## Acceptance Criteria

- Each of the three places passes the error on, or has a comment that says why it does not.
- A place that changes what a caller sees has a test on a damaged index.
