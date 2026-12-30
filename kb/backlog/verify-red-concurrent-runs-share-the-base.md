---
id: verify-red-concurrent-runs-share-the-base
title: Two verify-red runs at once can record a false result
type: backlog_item
kind: bug
priority: low
rank: 0
status: proposed
---

# Two verify-red runs at once can record a false result

## Problem

Found in review of `verify-red-rebuilds-head-after-base`; the race is older than that fix. `scripts/verify-red` checks out the base and then builds it in a directory that other runs in the same target directory share. If run A checks out its base, and run B then builds a different base, B's build is newer than A's files. Cargo takes it as up to date for A, and A tests B's base. The reviewer started `verify-red answer_is_two HEAD~1` and `verify-red answer_is_two HEAD` together in a demo crate whose `HEAD` has the fix. The second reported "compiled and failed on HEAD" and exited 0.

`scripts/heavy_lock` avoids this, and `CONTRIBUTING.md` asks for it, but `verify-red` does not check.

## Proposal

Hold a kernel lock on the base's target directory from before the checkout until the base run ends, as `scripts/heavy_lock` does for its own lock. It must also work when the caller already holds the heavy lock.

## Acceptance Criteria

- [ ] Two runs started together against different bases each report the result for their own base.
- [ ] A run that is killed leaves no lock behind.
- [ ] `scripts/heavy_lock -- scripts/verify-red ...` does not deadlock.
