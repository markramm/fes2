---
id: daemon-callers-learn-of-an-index-rebuild
title: Callers of the daemon and MCP server learn that the index was rebuilt
type: backlog_item
summary: "The rebuild warning reaches only stderr, and event numbers start again."
effort: M
kind: bug
priority: low
rank: 0
status: proposed
---

# Callers of the daemon and MCP server learn that the index was rebuilt

## Problem

Found while doing [[cache-recovers-from-a-damaged-index]]. When a damaged index is rebuilt, the warning goes to stderr. A caller of `fes serve` (HTTP, `/mcp`, or the CLI through the daemon's socket) or of `fes mcp` does not see it; it is only in the server's log. The new change log also starts again at 1, so until it passes the old number a running daemon sends its events with no `seq`. A client that resumes with a bare number once the new log has passed it can miss the rows before it; an `<epoch>:<seq>` cursor is told to resynchronize.

## Wanted

A caller of the daemon or MCP server learns that the index was rebuilt, and a resuming event client is always told to resynchronize.

## Acceptance Criteria

- Test: the index is damaged under a running daemon; the reply or the event stream says it was rebuilt.
- Test: a client that resumes with a bare number from the old log is told to resynchronize.
