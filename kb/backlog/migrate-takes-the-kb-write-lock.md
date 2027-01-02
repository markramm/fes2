---
id: migrate-takes-the-kb-write-lock
title: "Migrate must hold the KB write lock, so it does not drop a record written meanwhile"
type: backlog_item
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
touches:
  - fes2-engine
tags:
  - meta
  - migrate
---

# Migrate must hold the KB write lock, so it does not drop a record written meanwhile

## Problem

`fes migrate` reads every entry and ledger of a KB, then writes them, without the KB's write lock. `fes meta log`, `fes meta verify`, `fes patch` and `fes meta inline` do take it, but that does not help when `fes migrate` does not. A record that another command appends between the read and the write of a ledger is lost, although that command reported success. An edit to an entry file in the same time would be overwritten too.

Seen in the review of PR #106: `fes meta log` while a migrate ran lost its record in about 1 of 96 tries, with that change and without it. The entry file case comes from reading the code and was not tried.

[[migrate-keeps-ledger-lines-it-cannot-read]] asks that `fes migrate` never changes a line that is already in a ledger. That holds when nothing else writes at the same time.

## Fix

Hold `KbWriteLock` (`crates/fes2-engine/src/files/lock.rs`) from the first read to the last write, for `--in-place` and for a KB in an output directory used before. `exec_migrate` (`crates/fes2-engine/src/migrate/mod.rs`) has no `KbHandle`, which `KbWriteLock::acquire` takes today. `exec_migrate_inline` (`crates/fes2-engine/src/meta/inline.rs`) takes no lock either and needs the same.

## Acceptance Criteria

- [ ] A record that `fes meta log` reports as written while `fes migrate --in-place` runs is in the ledger afterwards.
- [ ] An entry edited with `fes patch` while `fes migrate --in-place` runs keeps the edit.
- [ ] A dry run writes no lock file.
