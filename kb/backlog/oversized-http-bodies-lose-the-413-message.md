---
id: oversized-http-bodies-lose-the-413-message
title: A client that sends too large a body can read the 413 answer
type: backlog_item
summary: "The daemon closes without reading the rest, so the client can lose the message."
effort: S
kind: bug
priority: low
rank: 0
status: proposed
touches:
  - fes2-surfaces
---

# A client that sends too large a body can read the 413 answer

## Problem

Found in the review of [[finish-the-mcp-http-transport]]; older than that change. When a body is over 4 MiB, the daemon sends `413` and closes while the client is still sending. The connection is reset: a 5 MiB test client got the headers but not the JSON message, or a broken pipe.

## Acceptance Criteria

- Test: a client that sends a 5 MiB body reads the whole `413` answer, with `Content-Length` and with chunks.
- What the daemon reads and discards is limited in bytes and in time.

## Notes

Code: `read_guarded_http_request` in `crates/fes2/src/daemon/http/mod.rs`.
