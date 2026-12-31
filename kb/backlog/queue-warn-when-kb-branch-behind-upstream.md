---
id: queue-warn-when-kb-branch-behind-upstream
title: Warn on queue ready/claim when a Git-backed KB is off main or behind its remote
type: backlog_item
summary: "Warn when queue ready/claim/orient --claim reads a Git-backed KB whose checkout is on a feature branch or behind its upstream ref, preventing agents from claiming already-merged tickets."
effort: S
kind: feature
milestone: M4
priority: medium
rank: 0
status: proposed
touches:
  - fes2-engine
  - fes2-surfaces
tags:
  - queue
  - git
  - ux
  - hallway
---

# Warn on queue ready/claim when a Git-backed KB is off main or behind its remote

## Problem

During a real coding-agent session, PRs #22, #24, and #25 merged on `origin/main` while the local `fes2` checkout was still on a feature branch cut from an older `main`. Running `fes queue ready` and `fes orient dev <id> --claim` read the stale local `kb/` tree and let the agent claim an already-merged ticket with no warning.

## Proposed Scope

- On `queue ready`, `queue pull-next`, `queue claim`, and `orient --claim`, check the KB's Git HEAD (cheap local ref read, no network fetch):
  - Emit a non-blocking warning when HEAD is not on the default branch (or is detached), or when the local tracking ref is behind its already-fetched `origin/<branch>` (via local rev-list count).
  - Never run `git fetch` implicitly (offline-safe, zero network latency).
- Surface the warning in both text output and JSON `warnings`.

## Acceptance Criteria

- Claiming or listing ready items from a Git-backed KB whose HEAD is behind a fetched upstream ref or off the default branch emits a clear, non-blocking warning.
- No network calls are made; non-Git KBs and up-to-date default-branch checkouts emit no warning.
