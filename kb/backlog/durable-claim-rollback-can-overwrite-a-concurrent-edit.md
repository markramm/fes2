---
id: durable-claim-rollback-can-overwrite-a-concurrent-edit
title: A failed durable claim can overwrite an edit made at the same moment
type: backlog_item
summary: The rollback restores the old bytes without checking that the file is unchanged.
effort: S
kind: bug
milestone: M4
priority: medium
rank: 0
status: done
touches:
  - fes2-engine
tags:
  - queue
---

# A failed durable claim can overwrite an edit made at the same moment

## Problem

A durable claim patches the ticket's frontmatter, then appends a record to `.kb/meta/`. If the append fails, `ops_queue_write_through.rs` puts the original bytes back with `atomic_write_bytes`, without checking that the file still holds what the claim wrote. fes2's write lock keeps other `fes` processes out, but not a text editor. An edit saved between the patch and the rollback would be lost without a message.

Found by reading the code on 2026-12-22 (main @ e205384). It has not been reproduced. The window is very short and needs the append to fail.

## Decision (2026-12-22)

Taken out of [[m4-opspec-single-registry-and-index-dep-closure]] (its item 4) and accepted for M4, because it can lose a person's edit while the rest of that ticket is a refactor. It does not block v0.1.0.

## Scope

- Roll back only when the file still has the content hash that the claim wrote. Otherwise leave the file alone and say so in the error.
- Check that no other durable claim or queue write changes a `.md` file outside the hash-checked patcher.

## Acceptance Criteria

- A test makes the append fail after another writer has changed the file: the other writer's bytes survive, and the error names the file and its half-finished claim.
- A failed append with no other writer still restores the original bytes.
- The audit's result is recorded here.

## Outcome (2026-12-22)

Fixed for v0.1.0 at the maintainer's request. `ops_queue_rollback.rs` restores the original bytes only while the file still has the content hash that the claim wrote. Otherwise it leaves the file alone, and the error names the file and the claim or release left in it.

**Reproduced first.** With a pause added before the append and a second writer editing the file during it, the old code lost the edit for a durable claim and for a durable release. With the fix the edit survives in both. The pause is not in the tree. The unit tests in `ops_queue_rollback.rs` cover the changed-file, unchanged-file and removed-file cases, and `m3_cold_review2_queue_write.rs` covers a failed append through the engine for both operations.

**Audit of other queue writes.** Only the durable claim and the durable release had this rollback, and both now use the shared check. Every other queue write (submit, review, transition, park and its expiry) goes through the hash-checked patcher and does not write the file a second time. Outside the queue, `UndoLog` already checks the hash before it restores a file.

**Left as it is.** The patcher reads the file, checks the hash and then replaces the file, so an editor that saves between those steps can still lose that save. That holds for every `fes` write, not only claims.
