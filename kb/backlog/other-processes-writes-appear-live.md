---
id: other-processes-writes-appear-live
title: "Changes the daemon logs or finds but does not broadcast appear on the live stream"
type: backlog_item
summary: "A connected subscriber never sees rows written by another FeS2 process on the same cache, or by meta_inline and sync; only a replay or fes changes shows them."
effort: M
kind: feature
priority: medium
rank: 0
status: proposed
touches:
  - fes2-surfaces
  - fes2-engine
tags:
  - changes
  - daemon
---

# Changes the daemon logs or finds but does not broadcast appear on the live stream

## Problem

The daemon's event stream and the change log share one `seq` (PR #58), and a subscriber that resumes gets every row it may read. A subscriber that is already connected does not. These rows are logged with no live event:

- A write by another FeS2 process that uses the same cache: `--no-daemon`, stdio MCP, `fes edit`. That process updates the shared index, so the daemon's own sync finds nothing changed. (Lease changes are the exception: the lease watcher announces them. It compares states, so a claim and release in quick succession still go unannounced.)
- `meta_inline`, and `sync` sent to the daemon.
- The files in which a `move` rewrote links. The `entry.moved` event lists those in its own KB only.
- An outside edit found while a request runs, after the sync that runs before it.

The next live event then carries a later `seq`, so a client that keeps only the newest `seq` moves past the row without knowing.

## Proposal

After each request, and when the watcher sees the index database change, read the log rows after the last broadcast `seq` that no event reported, and broadcast them in order under the session lock. `daemon/replay.rs` already turns a row into an event.

Settle first: whether a row from another process carries only the log's fields (as in a replay) or the daemon loads the full payload.

## Acceptance Criteria

- Test: a subscriber connected to the daemon sees a write made by a second process on the same cache, once, with its log `seq`.
- Test: `meta_inline` through the daemon reaches a connected subscriber.
- `docs/json-contracts.md` drops the exception for these changes.
