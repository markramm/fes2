---
id: queue-submit-optional-commit-or-clean-tree-hint
title: Support optional path-scoped --commit (or dirty-tree hint) on fes queue submit
type: backlog_item
summary: Add an optional --commit flag (or post-submit commit hint) to fes queue submit so status and .kb/meta/ transitions do not linger as unstaged diffs carried across branch switches.
effort: S
kind: feature
milestone: M4
priority: low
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

# Support optional path-scoped --commit (or dirty-tree hint) on fes queue submit

## Problem

When a KB lives inside the code repository (`fes2/kb/`), `fes queue submit <id> --worker <w>` edits the ticket's `.md` file and appends to `.kb/meta/<id>.jsonl` in the working tree. If the agent switches branches for the next ticket without manually committing those two paths, Git carries the unstaged `kb/` edits onto the next feature branch.

## Proposed Scope

- Add an optional `--commit` flag to `fes queue submit` (and `fes queue review`) that delegates to FeS2's existing path-scoped `commit` primitive for just the transitioned entry + its `.kb/meta/<id>.jsonl` file.
- When `--commit` is not passed on a Git-backed KB, include a one-line hint in text output pointing at `fes commit <id>`.

## Acceptance Criteria

- `fes queue submit <id> --worker <w> --commit` transitions the entry and commits only the entry and its companion meta file (never unrelated working-tree edits).
- Default behavior without `--commit` remains non-committing.
