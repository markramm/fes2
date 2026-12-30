---
id: open-sessions-recover-a-damaged-index-on-windows
title: "On Windows, a daemon or MCP server recovers from a damaged index by itself"
type: backlog_item
summary: "An open session holds the damaged file, so on Windows it cannot move it."
effort: M
kind: bug
priority: medium
rank: 0
status: proposed
---

# On Windows, a daemon or MCP server recovers from a damaged index by itself

## Problem

Found in review of [[cache-recovers-from-a-damaged-index]] (PR #92). From reading the code, not run: `EngineSession` and the read pool still hold the index open while `set_aside_or` tries to move it. Windows does not move an open file, so the move should fail after about 2 seconds, and the advice to stop `fes serve` is then about the process itself. The three tests with an open session are `cfg(unix)`.

## Wanted

A session lets go of its own handles before the move. If another process still holds the file, the error says which kind of process to stop.

## Acceptance Criteria

- The tests in `crates/fes2-engine/tests/damaged_index_sessions.rs` that damage the index under one open session run and pass on Windows.
- Test on Windows: when another process holds the file, the error says what to stop.
