---
id: an-unreadable-entry-is-not-a-missing-one
title: "An entry whose file cannot be parsed is reported as missing"
type: backlog_item
summary: "`fes get river` answers NOT_FOUND when river's file has broken frontmatter, and `fes create --id river` then makes a second entry with the same id."
effort: S
kind: bug
priority: high
rank: 3
status: accepted
touches:
  - fes2-engine
  - fes2-model
tags:
  - hardening
  - trust
  - interop
---

# An entry whose file cannot be parsed is reported as missing

## Problem

When an entry's frontmatter has a syntax error or a duplicate key, or the file is not UTF-8, `fes get`, `patch`, `move` and `delete` answer `NOT_FOUND` with no hint that the file is there. `fes lint` reports the file, and `fes query` lists it under `skipped_files`, so FeS2 already knows.

The answer invites the wrong next step. Reproduced at `223b051`:

1. `old-name.md` has `id: river` and an unclosed quote in `title:`.
2. `fes get river` says `entry 'river' not found`.
3. `fes create --type note --title River --id river` succeeds and writes `river.md`.
4. Someone fixes the quote. Now two files have the id `river`, and `fes get river` answers `AMBIGUOUS`.

If the broken file is itself named `river.md`, create refuses with `DUPLICATE_ID`. No file was overwritten in any case tried.

Pyrite answers `ENTRY_UNREADABLE` when a file that may hold the id cannot be read or parsed.

## Proposal

When an id is not found, look at the files that could not be indexed. If one may hold the id, by its path or by a readable `id:` line, say so and name the file and the reason. `create` refuses in the same case.

If a skipped file's id cannot be read at all, a plain `NOT_FOUND` stays, with a note that some files could not be read.

**For the maintainer:** a new error code, `ENTRY_UNREADABLE`, as in Pyrite, or `NOT_FOUND` with a hint. *Recommended:* the new code. A script can act on it, and the two tools then agree. It is an addition to the public error list.

## Decision

By the maintainer on 2027-01-02: add the code `ENTRY_UNREADABLE`, as in Pyrite, for every cause (refused YAML, a syntax error, a duplicate key, bad UTF-8). ADR-0001 promises `UNSAFE_YAML_CONSTRUCT` for `patch` and needs a line on this.

Commit `e67369c` on the branch of draft PR #91 already names the file and the reason, with other codes. Start from it on a new branch from `main`, and take nothing from `experiments/`. See point 3 of the review on that PR. Do this after [[patch-fixes-from-pr-91-without-the-experiment]].

## Acceptance Criteria

- Test: for a syntax error, a duplicate key and a file that is not UTF-8, `get`, `patch`, `move` and `delete` name the unreadable file and change nothing.
- Test: `create` with an id that a broken file states, under any file name, is refused and writes nothing.
- An id no file could hold still answers `NOT_FOUND`.
- A file in a KB the caller may not read is never named.
- The CLI, MCP and HTTP give the same answer, and `docs/json-contracts.md` describes it.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
