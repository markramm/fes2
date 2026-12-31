---
id: a-failing-disk-under-the-wal-moves-the-index
title: A failing disk under a free page in the WAL moves the index aside
type: backlog_item
summary: "The re-read looks in the main file, so the index stays and commands keep failing."
effort: S
kind: bug
priority: low
rank: 0
status: proposed
---

# A failing disk under a free page in the WAL moves the index aside

## Problem

Found in review of [[cache-recovers-from-a-damaged-index]] (PR #92). When SQLite cannot read a free or overflow page, its integrity check does not say why, so `disk_fails_at` in `crates/fes2-index/src/recover.rs` reads the page again from the main `.db` file. If the newest copy of the page is in `-wal`, that read works and the index stays, though the disk fails with `EIO` under the WAL. Every command that needs the page then fails with `database disk image is malformed`. The same error on a table page moves the index.

It needs `EIO` in the WAL, on a free or overflow page, while another process keeps the WAL from being emptied. No sound index is moved.

## Wanted

The index is moved aside, as for the same error in the main file.

## Acceptance Criteria

- Test: with the first free page in the WAL and `EIO` on reads of the WAL, a command that needs the page moves the index aside and rebuilds it.
- Test: with `ETIMEDOUT` instead, the index stays.
