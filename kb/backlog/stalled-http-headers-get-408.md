---
id: stalled-http-headers-get-408
title: "A request whose headers stall gets 408, not a system error"
type: backlog_item
summary: Stalled headers get 400 with an operating system error; a stalled body already gets 408.
effort: XS
kind: bug
priority: low
rank: 0
status: proposed
touches:
  - fes2-surfaces
---

# A request whose headers stall gets 408, not a system error

## Problem

Found while doing [[finish-the-mcp-http-transport]]. When a client opens a connection and stops before the end of its HTTP headers, the daemon answers after 10 seconds with `400` and `HTTP read error: Resource temporarily unavailable (os error 35)`. A request body that stalls gets `408` and a plain message.

## Acceptance Criteria

- Test: headers that stop arriving get `408` with a plain message, on Unix (`WouldBlock`) and Windows (`TimedOut`).
- `docs/json-contracts.md` says so.

## Notes

Code: `read_http_head` in `crates/fes2/src/daemon/http/wire.rs`; `read_failed` in `chunked.rs` already does this for bodies.
