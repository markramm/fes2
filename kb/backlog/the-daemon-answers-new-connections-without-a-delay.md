---
id: the-daemon-answers-new-connections-without-a-delay
title: The daemon answers new connections without a delay
type: backlog_item
summary: A 15 ms sleep in the accept loop makes every small HTTP read take about 19 ms.
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
touches:
  - fes2-surfaces
  - fes2-engine
tags:
  - interop
---

# The daemon answers new connections without a delay

## Problem

Found in [[spike-drive-fes2-as-an-engine-from-outside]]. A small read over HTTP takes about 19 ms, against 0.4 ms on an open socket connection. `accept_http_loop` and `accept_unix_loop` in `crates/fes2/src/daemon/mod.rs` sleep 15 ms when no connection is waiting, and HTTP answers with `Connection: close`, so every request pays for it. The CLI pays it too when it goes through the daemon, as it opens a connection per command.

## Acceptance Criteria

- A warm `get` over a new connection takes a few milliseconds at most, over HTTP and the socket: `python3 benches/host-engine-spike/host_engine.py time --fes target/release/fes`.
- An idle daemon does not use more CPU than now, and still shuts down promptly.
- Keeping HTTP connections open is a separate choice; if it is made, an idle connection must not hold a permit for long.
