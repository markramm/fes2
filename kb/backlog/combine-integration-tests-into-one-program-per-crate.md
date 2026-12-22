---
id: combine-integration-tests-into-one-program-per-crate
title: "Combine integration test files into one program per crate to cut build size and link time"
type: backlog_item
effort: M
kind: refactor
milestone: M4
priority: medium
rank: 0
status: proposed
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
3. **CI targets.** `.github/workflows/ci.yml` selects files with `--test <name>` for the case-insensitive filesystem job. Those become module filters, and a filter that matches nothing passes silently, so the job must check that tests ran.
4. **Lints and shared code.** File-level `#![allow(...)]` attributes and `mod common;` declarations move to the program root or into each module.

## Acceptance Criteria

- Every crate builds at most two integration test programs, plus any kept separate for a reason recorded here.
- `cargo test --workspace -- --list` shows the same tests before and after, in both feature modes.
- `target/` size and full-suite time are recorded here before and after, from clean builds in both feature modes.
- The suite passes five times in a row at the default thread count, so shared state is not causing intermittent failures.
- The case-insensitive filesystem CI job runs the same tests as before and fails if its filter matches none.
- `scripts/check-protected-pins.py --verify-manifest` passes with no weakened pins.
