---
id: verify-red-rebuilds-head-after-base
title: verify-red must not test HEAD with code built from the base
type: backlog_item
kind: bug
priority: medium
rank: 9
status: done
---

# verify-red must not test HEAD with code built from the base

## Problem

`scripts/verify-red` builds the base worktree and the working tree into one `CARGO_TARGET_DIR`. On PR #61, `scripts/verify-red map_split_record_is_stale origin/main` failed in its last step, the run on the working tree. Cargo printed `Finished` in 0.12 s and compiled nothing, and the test failed as it does on the base. After `touch` on every `.rs` file, cargo rebuilt the crates and the same test passed.

The likely cause: both trees map to the same artifacts, and the working tree's files are older than what the base run just built, so cargo takes them as up to date. A later `cargo test` in that target directory can then run base code too, and could pass or fail wrongly.

## Fix

Give the base run its own target directory, or force the workspace crates to rebuild before the working-tree run and after the script ends.

## Acceptance Criteria

- [x] `verify-red` passes for a test that fails on the base and passes on the working tree, when the working tree was built before and not touched since.
- [x] After `verify-red`, `cargo test` in the working tree runs the working tree's code.

Left to its own ticket: in a linked worktree the script exits 1 after the red and green runs, because it cannot write its receipt. See [[verify-red-receipt-in-linked-worktrees]].
