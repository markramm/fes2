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
status: proposed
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

## Problem

Four of five CI jobs (`Format, Code Health & Hygiene`, `ubuntu-latest`, `macos-latest`, and `macOS Case-Insensitive FS & Locking`) pass cleanly, while `Build & Test (windows-latest)` is red:

1. **Clippy / compile gating (PR #3, `fix/windows-clippy-cfg-gates`):** Unix-only daemon socket imports/helpers and Unix-only daemon tests failed Windows `-D warnings` clippy on `main`. PR #3 cleared Windows clippy and full workspace compilation.
2. **Windows runtime test failures:** On PR #3's first runtime test pass on `windows-latest`, `fes2-engine` stopped at `crates/fes2-engine/tests/engine_invariants.rs:55` (`move_rejects_absolute_parent_and_symlink_escapes_and_enforced_paths`), where skipping Unix symlink creation left `escape-link/evil.md` triggering `SchemaMismatch` (`enforce_path`) instead of `InvalidArgument`. Because CI runs without `--no-fail-fast`, additional Windows path-separator (`\` vs `/`), symlink-privilege, or lock-semantics test assumptions may surface downstream across `fes2-engine` and `fes2-surfaces`.

## Scope

- Integrate PR #3's `cfg(unix)` clippy/compile gates cleanly onto `main` (preserving all ADR-0006 line limits and protected pins).
- Run `windows-latest` with `--no-fail-fast` (or iteratively on a PR branch) to enumerate every Windows runtime test failure across all 6 crates.
- Fix real Windows path-handling bugs in library code (e.g., normalizing `\` vs `/` in relative KB paths, canonicalization, or lock semantics) and properly gate Unix-only symlink test assertions where Windows runners lack symlink privileges — never weakening security invariants on Unix.
- *(Out of scope for this ticket: porting `fes2 serve` daemon token generation from `/dev/urandom` to `getrandom` and replacing Unix `socketpair` in the HTTP test harness for full Windows daemon support.)*

## Acceptance Criteria

- All 5 CI legs in `.github/workflows/ci.yml` — including `Build & Test (windows-latest)` — pass green on `main`.
- `scripts/check-code-health` and `scripts/check-protected-pins.py --verify-manifest` pass with zero weakened pins.
