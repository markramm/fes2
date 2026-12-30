---
id: content-length-takes-digits-only
title: Content-Length takes digits only
type: backlog_item
summary: "The daemon accepts 'Content-Length: +39'; HTTP allows only digits."
effort: XS
kind: bug
priority: low
rank: 0
status: proposed
touches:
  - fes2-surfaces
---

# Content-Length takes digits only

## Problem

Found in the review of [[finish-the-mcp-http-transport]]; older than that change. `Content-Length: +39` is accepted and answered with 200, because Rust's `usize` parser allows a leading `+`. RFC 9110 allows only digits, and the chunk-size parser already refuses signs.

## Acceptance Criteria

- Test: a signed `Content-Length` gets `400`.

## Notes

Code: `body_framing` in `crates/fes2/src/daemon/http/chunked.rs`.
