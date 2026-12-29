---
id: cache-recovers-from-a-damaged-index
title: "A damaged index database is rebuilt, or the error names a command that rebuilds it"
type: backlog_item
summary: cache gc keeps a damaged live DB; sync --help names a rebuild that does not rebuild.
effort: S
kind: bug
priority: medium
rank: 10
status: accepted
touches:
  - fes2-engine
  - fes2-index
  - fes2-surfaces
tags:
  - hardening
  - cache
---

# A damaged index database is rebuilt, or the error names a command that rebuilds it

## Problem

From `notes/hardening-review-2026-12-26.md` item 6, still true on `main` (2026-12-28): with a damaged index database, `query` and `sync` fail with `INDEX_ERROR: file is not a database` (exit 3) and no suggestion. The documented rebuild, `fes cache gc` then `fes sync` (in `fes sync --help`), does not help: `cache gc` only deletes databases whose KB folder is gone, so it exits 0 and leaves the damaged file. The user has to find and delete it by hand.

## Wanted

A damaged or unreadable index is a cache, so FeS2 rebuilds it: either automatically (move the bad file aside, rebuild, warn), or with a documented command that does it (`fes cache rebuild [-k kb]`), and the error names that command. The help text describes what actually works.

## Decision

Maintainer, 2026-12-29: Rebuild automatically: move the damaged file aside, never delete it, rebuild, and warn. If the database held anything that a sync cannot rebuild, the warning says so. No new command.

## Acceptance Criteria

- Test: junk in the database file, then `fes query` either recovers with a warning or fails with a hint naming a command that recovers; that command works.
- `fes sync --help` no longer names a rebuild that does not rebuild.
- fmt, clippy, `cargo test --workspace` green.

## Notes

Adding a command is the maintainer's call; the automatic path needs none.
