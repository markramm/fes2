---
id: sync-notices-a-damaged-index
title: A sync that finds nothing changed says so on a damaged index
type: backlog_item
summary: fes sync reports indexed=0 and exits 0 on an index whose entries cannot be read.
effort: S
kind: bug
priority: low
rank: 0
status: proposed
---

# A sync that finds nothing changed says so on a damaged index

## Problem

Left over from [[index-reads-do-not-drop-sqlite-errors]]. A sync compares the files with `idx_file_stat` and stops when nothing changed. It does not read `idx_entry`, so with the root page of that table zeroed `fes sync` reports `indexed=0` and exits 0. No read fails, so nothing is hidden, and the next command that reads the page rebuilds the index. But a person who runs `fes sync` to check or repair the index is told that all is well.

## Wanted

Decide whether an explicit `fes sync` should also check the index for damage. `PRAGMA quick_check` reads the whole file, which takes seconds on a large index, so the sync that runs before every other command must not do it.

## Acceptance Criteria

- Test: with the root page of `idx_entry` zeroed and no file changed, `fes sync` rebuilds the index and says so, or its help says that it does not look for damage.
