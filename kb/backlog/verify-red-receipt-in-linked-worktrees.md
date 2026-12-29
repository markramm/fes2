---
id: verify-red-receipt-in-linked-worktrees
title: verify-red writes its receipt in a linked worktree
type: backlog_item
kind: bug
priority: medium
rank: 0
status: proposed
---

# verify-red writes its receipt in a linked worktree

## Problem

Found while fixing `verify-red-rebuilds-head-after-base`. `scripts/verify-red` writes its receipt to `<checkout>/.git/fes2-red-receipt.json`. In a linked worktree `.git` is a file, so the write fails with `Not a directory` and the script exits 1. This happens after the test was red on the base and green on the working tree, and it hides that result. `--bootstrap` and `--refactor` fail the same way, and `--check-receipt` always reports a missing receipt. `CONTRIBUTING.md` tells every contributor to work in a linked worktree.

## Proposal

Take the receipt path from `git rev-parse --git-dir`, which is private to each worktree, so two worktrees do not overwrite each other's receipt. Update the path named in `CONTRIBUTING.md`.

## Acceptance Criteria

- [ ] In a linked worktree, `verify-red <test> <base>` exits 0 for a red-green test, and `--check-receipt` then passes.
- [ ] `--bootstrap` and `--refactor` work there too.
- [ ] In a plain checkout the receipt stays at `.git/fes2-red-receipt.json`.
- [ ] A test in `scripts/tests/test_verify_red.py` covers the linked worktree.
