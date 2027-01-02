---
id: the-event-stream-refuses-an-unknown-kb-or-parameter
title: The event stream refuses a KB or parameter it does not know
type: backlog_item
summary: A misspelled kb gives a stream that stays silent; a misspelled since_seq skips the replay without a warning.
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
touches:
  - fes2-surfaces
---

# The event stream refuses a KB or parameter it does not know

## Problem

Found in a run through the HTTP API at `e7b8a15`. `GET /api/v2/events` answers `200` and `: connected` for any `kb` and any unknown parameter name, so a typing mistake looks like a quiet KB. In a library with KBs `one` and `two`, and six changes in the log:

| Query | Answer |
|---|---|
| `?kb=two&since_seq=0` | the five events of `two` |
| `?kb=Two&since_seq=0` | `200`, no events, and none when `two` is then written |
| `?kb=nope&since_seq=0` | `200`, no events |
| `?since=0` (for `since_seq`) | `200`, no replay and no warning |
| `?kb=two&kbs=one` | `200`, `kbs` ignored |

A client that resumes with a misspelled `since_seq` misses changes without knowing it. Elsewhere the daemon refuses both mistakes: `changes` with an unknown `kb` gets `KB_NOT_FOUND` and the KB names, RPC refuses unknown fields, and the Unix socket's `subscribe` refuses unknown fields. But `subscribe` with `kb: "Two"` also answers `stream.subscribed` and sends nothing.

## Acceptance Criteria

- Test: a `kb` that is not in the library gets an error before the stream starts, over HTTP and the socket.
- Test: a query parameter the events route does not define gets `400` and names it.
- A KB the caller may not read gets the same answer as one that does not exist, so the error does not reveal it.
- `docs/json-contracts.md` says so.

## Notes

Code: `handle_sse` in `crates/fes2/src/daemon/http/sse.rs`; `stream_subscription` in `crates/fes2/src/daemon/unix_session.rs`.
