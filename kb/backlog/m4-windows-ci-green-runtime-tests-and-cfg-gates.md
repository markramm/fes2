---
id: m4-windows-ci-green-runtime-tests-and-cfg-gates
title: "M4: Get windows-latest CI green (merge cfg(unix) clippy gates and fix Windows runtime test failures)"
type: backlog_item
summary: "Land PR #3's cfg(unix) clippy/compile gates and resolve Windows-specific runtime test failures (symlink fixtures, path-separator assumptions, and file-locking semantics) so Build & Test (windows-latest) passes cleanly in CI."
effort: S
kind: bug
milestone: M4
priority: high
rank: 10
status: accepted
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-engine
  - fes2-surfaces
  - fes2-index
tracks:
  - adr-0006
tags:
  - m4
  - ci
  - windows
---

# M4: Get `windows-latest` CI green (merge `cfg(unix)` clippy gates and fix Windows runtime test failures)

## Status (checked 2026-12-21, main @ 927d761)

All five CI legs, including `Build & Test (windows-latest)`, passed on [PR 4](https://github.com/markramm/fes2/pull/4), which is merged. That covers the two regressions listed below. **Remaining:** one green run of all five legs on `main` itself. The first run there failed on `ubuntu-latest` because of [[concurrent-first-commits-race-on-unborn-repo]], which is not a Windows problem.

## Problem (as filed)

Four of five CI jobs (`Format, Code Health & Hygiene`, `ubuntu-latest`, `macos-latest`, and `macOS Case-Insensitive FS & Locking`) pass cleanly, while `Build & Test (windows-latest)` is red.

Wave E (`747917a`..`f4c8eb7`) merged PR #3's `cfg(unix)` gates, Waves A–D daemon test gates, initial Windows path/symlink runtime fixes, and the 8 MiB MSVC stack fix (`x86_64-pc-windows-gnu clippy -D warnings` clean). Two CI regressions remain:
1. `crates/fes2-surfaces/tests/m4_leases_watch_and_daemons_registry.rs` needs `#[cfg(unix)]` gating for Windows daemon tests.
2. `crates/fes2-surfaces/tests/m3_guest_write_and_no_env.rs:412` fails on Windows and needs runtime investigation/fix.

## Scope

- Gate Unix-only daemon assertions in `m4_leases_watch_and_daemons_registry.rs` with `#[cfg(unix)]` (keeping Windows parity on daemon-less client code).
- Fix the failing Windows test at `crates/fes2-surfaces/tests/m3_guest_write_and_no_env.rs:412` and any remaining Windows path/lock assumptions surfaced on `windows-latest`.
- Verify `Build & Test (windows-latest)` passes green on `main` without weakening security invariants or protected pins.
- *(Out of scope for this ticket: porting `fes2 serve` daemon token generation from `/dev/urandom` to `getrandom` and replacing Unix `socketpair` in the HTTP test harness for full Windows daemon support.)*

## Acceptance Criteria

- All 5 CI legs in `.github/workflows/ci.yml` — including `Build & Test (windows-latest)` — pass green on `main`.
- `scripts/check-code-health` and `scripts/check-protected-pins.py --verify-manifest` pass with zero weakened pins.
