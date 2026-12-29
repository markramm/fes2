---
id: remove-old-name-re-exports-and-move-process-docs
title: "Decide: remove pre-refactor re-exports, and move process docs out of docs/"
type: backlog_item
summary: "Two pre-launch tidy-ups that need the maintainer's call first."
effort: S
kind: chore
priority: medium
rank: 0
status: proposed
touches:
  - fes2-surfaces
  - fes2-engine
tags:
  - pre-launch
  - decision
---

# Decide: remove pre-refactor re-exports, and move process docs out of docs/

## Problem

The `lib.rs` files still re-export pre-refactor module names (`cli_args`, `daemon_registry`, `library_archives` and others) so old paths keep compiling. The tests have been renamed; nothing in the repo needs them. Separately, `docs/` mixes user and contributor documentation with process and history documents (`shadow-trial.md`, `org-transfer-checklist.md`, `adr-0005-benchmark.md`, `yaml-parser-migration.md`, `v1-cutover-and-extension-boundaries.md`).

## Decision needed (maintainer)

1. Remove the old-name re-exports now (only Mark depends on these crates), or keep them with a deprecation note naming a removal release.
2. Move process and history documents out of `docs/` (to `kb/notes/` or an archive folder), so `docs/` is what a user or contributor reads.

## Acceptance Criteria

- The decisions recorded here.
- If removing: no re-export of an old name remains; the workspace builds; the changelog notes the removal.
- If moving: every link to a moved document is updated; `docs/README.md` lists only what remains.
