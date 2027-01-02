---
id: patch-fixes-from-pr-91-without-the-experiment
title: "Land the patch fixes from PR #91 without the experiment"
type: backlog_item
effort: M
kind: bug
priority: high
rank: 2
status: accepted
---

# Land the patch fixes from PR #91 without the experiment

## Problem

Draft PR #91 (branch `claude/beautiful-rubin-czveq2`) fixes bugs in `fes patch`, but it also carries an experiment of about 11,900 lines, its review asked for changes, and it conflicts with `main`. The maintainer decided on 2027-01-02 to land the fixes on their own and leave the experiment out.

This ticket covers the `patch` fixes, in commits `c4af658` and `cd30a8a`:

- `patch --set id=...` changed the id. It could give two files one id, and left the records under the old id.
- A reason that `patch --reason` required for a status change was not stored anywhere.
- Setting a key whose value is a list, a mapping or block text dropped the comment on the key's own line.

The fix for unreadable entries, `e67369c`, belongs to [[an-unreadable-entry-is-not-a-missing-one]].

## Scope

Take the two commits to a new branch from `main`, without anything under `experiments/`. Then settle these points from the review of `e8b58f9` on PR #91:

1. `patch --reason` must not change the file and then fail to store the reason. A retry after the cause is fixed must store it.
2. Repairing an id that several files share: record a reason given in the same call under the new id, or refuse other edits together with a new id. Refuse an id that has a leftover ledger or that an unreadable file states. Allow the repair when two ids differ only in letter case.
3. The smaller points under "4" that concern `patch`, fixed or filed.

Leave PR #91 and its branch alone.

## Acceptance Criteria

- Each of the three bugs has a test that fails on `main`.
- Tests for points 1 and 2.
- No file under `experiments/` is added.
- The PR says that it replaces this part of #91.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
