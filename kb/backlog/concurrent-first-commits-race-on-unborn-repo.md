---
id: concurrent-first-commits-race-on-unborn-repo
title: "Concurrent first commits in a new Git repository fail when one sees the other's staged files"
type: backlog_item
effort: XS
kind: bug
milestone: M4
priority: high
rank: 0
status: done
touches:
  - fes2-engine
tags:
  - commit
  - concurrency
---

# Concurrent first commits in a new Git repository fail when one sees the other's staged files

## Problem

When two agents run `fes commit` at the same time in a Git repository with no commits yet, one can fail with:

```text
INVALID_ARGUMENT: cannot run path-scoped commit on an unborn Git repository with unrelated staged files; create an initial commit first
```

Nothing unrelated is staged: the files belong to the other `fes commit`, which is between its `git add` and `git commit`. The error is marked not retryable, so an agent gives up although a retry would work.

It also makes CI fail at random. `concurrent_unborn_repo_commits_isolate_entries_into_distinct_commits` (`crates/fes2-engine/tests/commit_regressions.rs`) failed this way on `ubuntu-latest` for `main` @ `927d761`, after passing on the pull request with the same code.

## Cause

`exec_commit` (`crates/fes2-engine/src/ops_commit.rs`) calls `ensure_unborn_has_no_unrelated_staged` before it takes `UnbornCommitLock`. `execute_unborn_commit` repeats the check while holding the lock, so for a real commit the first check adds only the race.

## Proposal

Run the early check only for `--dry-run`, which never reaches the locked path. A dry run can still see another commit's staged files, so its error should be retryable or taken under the same lock.

## Acceptance Criteria

- Two concurrent first commits both succeed as two commits, one entry each, whatever the timing.
- A test makes the overlap certain (one committer paused while holding the lock with files staged) and fails without the fix.
- Files that a person staged by hand before the first commit are still refused with the current message.

## Resolution

Fixed in [PR 11](https://github.com/markramm/fes2/pull/11) (`9c079e9`). The check for unrelated staged files now runs only while holding `UnbornCommitLock`, for real commits and for `--dry-run`, so another first commit is waited for instead of refused.

`first_commit_waits_for_another_first_commit_in_flight` and its dry-run counterpart in `crates/fes2-engine/tests/commit_regressions.rs` hold the lock with another entry staged, which makes the overlap certain. Files staged by hand are still refused.
