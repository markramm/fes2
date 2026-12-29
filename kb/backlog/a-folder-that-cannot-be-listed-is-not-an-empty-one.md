---
id: a-folder-that-cannot-be-listed-is-not-an-empty-one
title: A folder that cannot be listed is not taken for one without a KB
type: backlog_item
summary: "With -C, a mode 111 folder uses the default library; library diff --other calls a locked folder NOT_FOUND."
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
tags:
  - hardening
  - trust
touches:
  - fes2-engine
---

# A folder that cannot be listed is not taken for one without a KB

## Problem

Cases left after [[a-locked-kb-is-not-an-absent-one]]:

- `fes -C notes`, where `notes` has no `kb.yaml` and may be entered but not listed (mode 111), uses the default library, for writes too. If it could be listed and held notes, it would be a KB itself. A `kb` subfolder in that state is already refused.
- `fes library diff --other <locked folder>` fails with `NOT_FOUND: no .fes2-library.toml or kb.yaml found`. It cannot know that; `PERMISSION_DENIED` is right.
- `fes library which` does not check the library name in a `.fes2-library.toml`. With an invalid name it reports that library, while other commands refuse the file or, for a locked KB, pass it over.

## Decision needed (maintainer)

The first case also covers folders such as `/home`, which many systems make mode 711. `fes -C /home query` uses the default library today and would fail instead. Proposed: fail only when `-C` is given.

## Acceptance Criteria

- Tests for the three cases; without `-C`, the first is unchanged.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
