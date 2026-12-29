---
id: mcp-session-reads-a-kb-again-after-it-is-unlocked
title: A stdio MCP session reads a KB again once it can be opened
type: backlog_item
summary: "After a KB was unreadable once, the session reports it as unreadable until restarted."
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
tags:
  - hardening
  - trust
touches:
  - fes2-engine
---

# A stdio MCP session reads a KB again once it can be opened

## Problem

Found in the review of [[a-locked-kb-is-not-an-absent-one]]. In `fes mcp`, lock the KB folder, call `kb_lint`, unlock the folder, and call it again: it still fails with `PERMISSION_DENIED`. The session drops the KB in `mark_kb_unreadable` (`crates/fes2-engine/src/library/mod.rs`). In the review, HTTP `/mcp` did recover.

## Acceptance Criteria

- Test: in one stdio MCP session, a KB that was locked and is unlocked again is read by the next call, for reads and writes.
- Test: the same for a KB that was locked when the session started.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
