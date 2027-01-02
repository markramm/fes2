---
id: lint-names-the-folder-it-checks
title: "`fes lint <dir>...` checks exactly the folders named, and says which"
type: backlog_item
summary: "A script cannot tell from lint whether the KB it named is the one that was checked."
effort: M
kind: feature
priority: high
rank: 4
status: accepted
touches:
  - fes2-engine
  - fes2-surfaces
tags:
  - hallway-friction
  - cli
  - trust
---

# `fes lint <dir>...` checks exactly the folders named, and says which

## Problem

From an uncoached first-use test on 2026-12-29. The task was a nightly script that checks a list of folders and must never report a folder as fine when it was not checked. It took about 45 lines, most of them working around `lint`:

- **It can check another KB.** `fes -C recipes/sub lint`, where `sub` is an existing folder with no KB, checks `recipes` and exits 0. With a default library configured, a folder outside any KB gets that library checked, also with exit 0. `create` picks its target the same way.
- **It does not say what it checked.** No output format of `lint` gives the KB's path; you have to ask `status --json` or `library which`.
- **Checking nothing passes.** An empty KB, or one whose `kb.yaml` is a zero-byte file, gives `checked=0` and exit 0. So does a library with one unreadable KB and one empty KB.

`refuse-a-directory-that-does-not-exist` covers folders that do not exist. This is about folders that do. Finding the KB from a folder inside it is useful when a person runs `fes`, so this does not ask to remove it.

## Proposal

- `fes lint <dir>...` checks the KB rooted at each folder named. It never uses a parent folder, `FES2_LIBRARY` or the default library.
- It exits non-zero when any named folder is missing, holds no KB, cannot be read, or has no entries to check, and says which folder and why. The other folders are still checked.
- Every `lint` report gives the path of each KB it checked, with or without folder arguments.
- When `-C` names a folder inside a KB, a note on stderr says which KB is used.

## Open Questions

- Should an empty KB fail? The proposal says yes when the folder is named, and leaves plain `fes lint` as it is.
- Should `create` print the same note, or refuse, when `-C` names a folder that is not the KB's root?
- Exit codes: reuse documented ones, and list all of them in `lint --help`, which now lists only 1 and 5.

## Decision

By the maintainer on 2027-01-02:

- A named folder whose KB is empty fails. Plain `fes lint` stays as it is.
- `create` prints the same note about which KB is used. It does not refuse.

Exit codes: reuse documented ones, and list them all in `lint --help`.

## Acceptance Criteria

- Tests that run the binary for each case under Problem, with a default library and `FES2_LIBRARY` set, showing that no other KB is read.
- Plain `fes lint` keeps its exit codes; the added path is documented in `docs/json-contracts.md`.
- The nightly check becomes one command: `fes lint recipes garden`.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
