---
id: debug-builds-take-less-disk
title: "Debug builds take less disk"
type: backlog_item
summary: "One checkout's debug build folder reached 11 GB, and each worktree gets its own. Measure line-tables-only debug info and builds without incremental state, and adopt what helps."
effort: S
kind: chore
priority: medium
rank: 18
status: accepted
tags:
  - build
  - tooling
  - disk
milestone: M5
---

# Debug builds take less disk

## Problem

On a 228 GB Mac with several agents working at once, `fes2` builds have repeatedly brought free disk close to zero. Measured on 2026-12-29 in a checkout used for a day's work:

| Part of `target/debug` | Size |
|---|---|
| `build/` (compiled crates and test programs) | 7.5 GB |
| `incremental/` | 3.0 to 4.7 GB (a build was running) |

`incremental/` held 27 saved sets for the `integration` test program and 20 for `fes2`. The release binary is 52 MB. Dependencies already build without debug info (`[profile.dev.package."*"] debug = false`), so what is left is mostly this workspace's own crates.

## Scope

1. From an empty target folder, run the usual development sequence (clippy, then the workspace tests, with and without default features) and record the size of `target/` and the time. Then make one small edit in `fes2-model` and time the rebuild.
2. Repeat with `debug = "line-tables-only"` for the workspace's own crates.
3. Repeat with `CARGO_INCREMENTAL=0`.
4. Adopt the first for everyone if it saves space and backtraces still show file and line. Suggest the second only for short-lived worktrees and agent runs, since it slows small rebuilds.
5. Say in the contributor docs how to clean up: `cargo clean --profile dev` clears debug output and keeps a release build that may be installed by symlink. Temporary builds outside the repository are deleted by whoever made them.

Do not recommend one shared `CARGO_TARGET_DIR` for several worktrees: it has led to testing the wrong branch.

Run one build at a time through `scripts/heavy_lock`, and check there is at least 15 GB free before starting.

## Acceptance Criteria

- The PR has a table of size, full-build time and small-edit rebuild time for the three setups, with the commands.
- The chosen profile change is in `Cargo.toml`, or the PR says why none was worth it.
- A panic in a test still reports the file and line in workspace code.
- The contributor docs cover cleaning up, including the release-build warning.
