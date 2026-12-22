---
id: lease-key-shared-across-git-worktrees
title: "Share local leases across Git worktrees of the same repository"
type: backlog_item
effort: M
kind: bug
milestone: M4
priority: medium
rank: 0
status: proposed
tags:
  - leases
  - queue
  - worktrees
  - multi-agent
---

# Share local leases across Git worktrees of the same repository

## Problem

`<cache_dir>/leases.db` keys a lease by `canonical_kb_root_key` (the canonical KB directory) and entry id. Agents working in parallel usually run in separate Git worktrees of one repository, so each worktree's KB has a different canonical root. Two agents on the same machine can then claim the same ticket, and neither sees the other's lease.

`lease_scope.rs` already warns that a lease in the local cache is invisible to *other machines* when the KB has a Git remote, and points to `--durable`. Same-machine worktrees have no such warning, though they are the common multi-agent case.

## Proposal

- When the KB sits inside a Git worktree, key the lease by the repository's common Git directory (`git rev-parse --git-common-dir`, read from the filesystem as `dir_has_git_remote` does) plus the KB's path relative to the worktree root. Outside Git, keep today's key.
- Check whether this should be the default or opt-in, and how existing `leases.db` rows migrate (a lease is short-lived, so dropping them on upgrade may be acceptable).
- Document the pattern for worktree swarms either way.

## Acceptance Criteria

- Two worktrees of one repository, each with the same KB, cannot both claim one entry: the second claim fails with the lost-race error.
- Two unrelated KBs, and a KB outside Git, behave exactly as today.
- Library aliases pointing at one KB still share leases (`canonical_kb_root_lease_contention_shared_across_two_distinct_libraries` still passes).
