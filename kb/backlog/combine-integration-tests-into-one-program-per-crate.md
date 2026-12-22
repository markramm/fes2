---
id: combine-integration-tests-into-one-program-per-crate
title: "Combine integration test files into one program per crate to cut build size and link time"
type: backlog_item
effort: M
kind: refactor
milestone: M4
priority: medium
rank: 0
status: done
touches:
  - fes2-model
  - fes2-patch
  - fes2-protocols
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tags:
  - tests
  - build
  - ci
---

# Combine integration test files into one program per crate to cut build size and link time

## Problem

Cargo builds every file directly under a crate's `tests/` as its own program and links everything it uses into each one. The workspace has more than 230 of these files, most of them in `fes2-surfaces` (about 100) and `fes2-engine` (about 80).

Measured on macOS arm64 with `CARGO_PROFILE_DEV_DEBUG=0`:

- With `--no-default-features`, test programs average about 27 MB, and `target/` is over 5 GB.
- With default features, the ONNX runtime is linked in as well (`fes` itself is 97 MB). Building both feature modes into one `target/` reached 17 GB and filled the disk before the second mode finished linking.

Each worktree needs its own `target/`, because sharing one can run another branch's binaries. Two or three active worktrees can therefore fill a developer machine.

## Proposal

Give each crate one integration test program: a `main.rs` in a subdirectory of `tests/` that declares the existing files as modules. Tests keep their names and gain a module prefix. Start with `fes2-index`, measure, then do `fes2-engine` and `fes2-surfaces`.

## Risks to settle first

1. **Environment variables.** Eleven `fes2-engine` test files call `std::env::set_var` / `remove_var` for `FES2_CONFIG` and `FES2_LIBRARY`, each behind its own file-local lock. In one program those locks do not exclude each other, and tests that only read the environment are not protected at all. Use one shared lock, pass the config in explicitly, or leave those files as a separate program.
2. **Protected tests.** `scripts/protected_pins.json` names 20 test files by path, 15 of them in `fes2-surfaces`. Either leave those files where they are and declare them with `#[path]`, or get the maintainer's approval to move them. No protected test may be dropped or weakened.
3. **macOS-only coverage.** The case-insensitive filesystem, `flock`, symlink and socket-permission tests no longer have a CI job of their own. Since [PR 12](https://github.com/markramm/fes2/pull/12) they run in the whole-workspace step of the single macOS job, which selects no files by name. No CI filter needs rewriting, but a file that is not declared as a module is dropped silently, so compare the test list before and after on macOS as well as Linux.
4. **Lints and shared code.** File-level `#![allow(...)]` attributes and `mod common;` declarations move to the program root or into each module.

## Acceptance Criteria

- Every crate builds at most two integration test programs, plus any kept separate for a reason recorded here.
- `cargo test --workspace -- --list` shows the same tests before and after, in both feature modes.
- `target/` size and full-suite time are recorded here before and after, from clean builds in both feature modes.
- The suite passes five times in a row at the default thread count, so shared state is not causing intermittent failures.
- The macOS CI job runs the same tests as before, including every file the former filesystem job selected (listed in `.github/workflows/ci.yml` at `26cc47e`).
- `scripts/check-protected-pins.py --verify-manifest` passes with no weakened pins.

## Outcome (2026-12-22)

Every crate builds one test program, `integration`. `fes2-engine` also has `env`, for the 11 files that change environment variables; every test in it holds one shared lock. No test file moved: `tests/<program>/main.rs` declares each one with `#[path]`, and `autotests = false` stops Cargo from building them separately. `scripts/check-code-health` fails if a file is undeclared, declared twice, or changes the environment outside `env`.

Measured on Linux x86-64 (4 cores) with `--no-default-features`, `CARGO_PROFILE_DEV_DEBUG=0` and clean builds:

| | Before | After |
|---|---|---|
| Integration test programs | 237 | 7 |
| Clean build of the tests | 110 s | 49 s |
| `target/` | 7.2 GB | 1.6 GB |
| Full test run | 69 s | 31 s |

- The 926 integration tests have the same names before and after, each with its file name as a prefix.
- The suite passed five times in a row at the default thread count. An earlier run failed once in `m3_large_corpus_daemon`. The cause was an old race in the test: the daemon frees a connection's slot just after the client sees the connection close, and the test did not wait for that. A 2 ms delay in the daemon reproduced it every time. The test and one other with the same pattern now wait.
- Protected files are still where the manifest names them. Those that had `mod common;` now have `use crate::common;`.

**Checked in CI** on [PR 16](https://github.com/markramm/fes2/pull/16) at `f607374`: default features and `--no-default-features` both pass on macOS, Ubuntu and Windows. The macOS job runs every test it ran before this change ([PR 15](https://github.com/markramm/fes2/pull/15), 2,127 results over both modes), plus four new ones for the durable claim fix. Running tests side by side also exposed four that depended on a fast machine; they no longer do.
