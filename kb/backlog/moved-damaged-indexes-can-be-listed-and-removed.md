---
id: moved-damaged-indexes-can-be-listed-and-removed
title: Damaged indexes that were moved aside can be listed and removed
type: backlog_item
summary: Each round of damage leaves a full copy; fes cache gc shows and removes none.
effort: S
kind: feature
priority: medium
rank: 0
status: proposed
---

# Damaged indexes that were moved aside can be listed and removed

## Problem

Found in review of [[cache-recovers-from-a-damaged-index]] (PR #92). A damaged index is kept as `<name>.db.damaged-<time>`, and nothing limits how many there are: 18 rounds of damage left 18 full copies. An index with embeddings can be hundreds of MB, so a failing disk could fill up. `fes cache gc` neither lists nor removes them.

## Wanted

`fes cache gc` lists the moved files with their size, and removes them on an explicit flag. Removing them without being asked would change the decision "never delete it", so that is the maintainer's call.

## Acceptance Criteria

- Test: with a moved index in the cache folder, `fes cache gc` names it and its size and leaves it there.
- Test: with the flag, it and its `-wal` and `-shm` files are gone, and the live index is untouched.
