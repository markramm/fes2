---
id: change-feed-live-events-share-the-log-sequence
title: "Daemon events take their seq from the change log, and announce each lease change once"
type: backlog_item
summary: "Change feed part two: one sequence for fes changes and the live stream, so a client can read then subscribe with no gap."
effort: M
kind: feature
priority: high
rank: 0
status: accepted
touches:
  - fes2-engine
  - fes2-index
  - fes2-surfaces
tags:
  - changes
  - daemon
  - ochre
---

# Daemon events take their seq from the change log, and announce each lease change once

## Problem

Change feed part one (PR #54) logs every change in `idx_change` with one `seq`, but the daemon's live events (SSE `/api/v2/events`, socket `subscribe`) still number themselves from an in-memory counter. A client cannot read `fes changes` and then subscribe without risking a gap or a duplicate, because the two numbers are unrelated. Mark's decision (2026-12-28): one shared sequence for the log and the stream.

Separately, the daemon announces some lease changes twice: once from the request (`lease.changed`) and again when `watch_leases` sees the same change in `.kb/meta/` (`source: "external_watch"`). This predates #52.

## Wanted

- Every daemon event carries the `seq` of its change-log row. Events with no row today (`asset.uploaded`, watcher-found lease changes, `fs.synced`) append one, so the stream and the log are the same sequence.
- Broadcast under the session lock, after the row is committed, so events leave in `seq` order.
- `subscribe {since_seq}` and SSE `Last-Event-ID` replay from the log when the in-memory ring no longer holds the point; `stream.resync_required` only when the log does not reach either. Cursors in the stream use the same `<epoch>:<seq>` form, or the docs say how they map.
- `replay.record` uses the event's `seq`.
- `watch_leases` does not announce a lease change the daemon itself just made.

## Acceptance Criteria

- Test: write through the daemon, read `changes`, subscribe with its `next`, write again: the subscriber gets exactly the second change, and its `seq` is the next log `seq`.
- Test: a claim through the daemon produces one `lease.changed` event, not two.
- Test: replay after the ring is exhausted comes from the log.
- `docs/json-contracts.md` describes one sequence for the stream and the log.
- fmt, clippy (both feature sets), `cargo test --workspace`, check-code-health, pins and `fes lint` green.

## Notes

Code: `crates/fes2/src/daemon/events.rs`, `daemon/watch.rs`, `crates/fes2-engine/src/changes/record.rs` (`dispatch_recording_changes` returns no seq today; `finish_request_changes` returns the last seq), `crates/fes2-index/src/changes.rs`.
