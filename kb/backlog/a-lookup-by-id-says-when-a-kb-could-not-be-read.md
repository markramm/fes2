---
id: a-lookup-by-id-says-when-a-kb-could-not-be-read
title: A lookup by id says when it could not read a KB
type: backlog_item
summary: "get, patch and delete answer NOT_FOUND for a locked KB; only the hint names it, and its advice can fail."
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
touches:
  - fes2-engine
tags:
  - hardening
  - trust
---

# A lookup by id says when it could not read a KB

## Problem

Found in the review of [[a-locked-kb-is-not-an-absent-one]]. With `proj/kb` locked:

- `fes -C proj get <id>` fails with `NOT_FOUND: entry '<id>' not found`. It cannot know that. Only the hint names the unreadable KB. `patch` and `delete` do the same. `get <kb>:<id>` answers `PERMISSION_DENIED`.
- The hint says to pass `--from-index`. `patch` has no such option. For `get` it did not help either: the KB is called `hk` in its `kb.yaml`, but while locked it is called `kb`, after its folder, and `get <id> --from-index` found nothing although the entry had been indexed.

[[an-unreadable-entry-is-not-a-missing-one]] covers single files that cannot be parsed. [[write-by-id-ignores-an-unreadable-kb]] covers a write that finds a copy in another KB.

## Decision needed (maintainer)

Keep `NOT_FOUND` and name the unreadable KBs in the message, or fail with `PERMISSION_DENIED` when no KB in scope could be read. Proposed: the second, as `lint` does, and the first when some KBs were read.

## Acceptance Criteria

- Test: `get`, `patch` and `delete` with an id, when every KB or only some are locked, name the unreadable KBs in the error message.
- Test: the hint suggests `--from-index` only for commands that have it, and only when it can find the entry.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
