---
id: a-locked-kb-is-not-an-absent-one
title: "A KB that cannot be opened is reported, not treated as absent or clean"
type: backlog_item
summary: "A locked `kb/` subfolder falls back to the default library; MCP lint text hides unreadable KBs."
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
touches:
  - fes2-engine
  - fes2-surfaces
tags:
  - hardening
  - trust
  - mcp
---

# A KB that cannot be opened is reported, not treated as absent or clean

## Problem

Two cases found in the review of `refuse-a-directory-that-does-not-exist`:

- `fes -C proj` normally finds the KB in `proj/kb`. When `proj/kb` cannot be opened, `lint` checks the default library and exits 0, and `create` writes there. Discovery tests `kb/kb.yaml` with `is_file()`, which reads "permission denied" as "absent".
- The MCP `kb_lint` tool on a locked KB returns the text `lint checked=0 errors=0 warnings=0` with `isError` false. Only the structured part lists `unreadable_kbs`; the CLI's text shows them.

## Acceptance Criteria

- Test: with `proj/kb` locked and a default library configured, no command run with `-C proj` reads or writes another library.
- Test: the `kb_lint` text names every unreadable KB, and the result is an error when none could be read, as the CLI's exit code is.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
