---
id: mcp-session-reads-a-kb-again-after-it-is-unlocked
title: A running MCP server reads a KB again once it can be opened
type: backlog_item
summary: "After a KB was unreadable once, a stdio session, and in some cases HTTP /mcp, reports it as unreadable until restarted."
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

# A running MCP server reads a KB again once it can be opened

## Problem

Found in the review of [[a-locked-kb-is-not-an-absent-one]]. After a KB could not be read once, a running server keeps reporting `PERMISSION_DENIED` after the folder is unlocked. The CLI recovers at once.

- **stdio (`fes mcp`):** lock the KB folder, call `kb_lint`, unlock the folder, and call it again. The session drops the KB in `mark_kb_unreadable` (`crates/fes2-engine/src/library/mod.rs`).
- **HTTP `/mcp`, after a write or a background sync:** lock, `kb_lint`, `kb_create` (refused), unlock, `kb_lint`. Without a write the same happens when the KB stays locked during the daemon's background sync, every 30 s by default (`crates/fes2/src/daemon/watch.rs`). HTTP recovers only if neither ran while the KB was locked.
- **HTTP `/mcp`, started while the KB is locked:** it never recovers.

## Acceptance Criteria

- Test, over stdio and over HTTP `/mcp`: a KB that was locked and is unlocked again is read by the next call, for reads and writes, also when a write was refused or, over HTTP, a background sync ran in between.
- Test, over both: the same for a KB that was locked when the server started.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
