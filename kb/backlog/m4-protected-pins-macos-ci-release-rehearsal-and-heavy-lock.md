---
id: m4-protected-pins-macos-ci-release-rehearsal-and-heavy-lock
title: "M4: Protected pins manifest, macOS CI leg, changelog.d release rehearsal, and cross-worktree heavy_lock"
type: backlog_item
summary: "Add a single-source protected-pins manifest with CI enforcement, a macOS case-insensitive FS CI leg, collision-free changelog.d fragments with dry-run release rehearsal, and a kernel-flock heavy_lock helper for multi-worktree workstations."
effort: S
kind: chore
milestone: M4
priority: medium
rank: 10
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-surfaces
tracks:
  - adr-0006
tags:
  - m4
  - ci
  - release
  - process
---

# M4: Protected pins manifest, macOS CI leg, `changelog.d/` release rehearsal, and cross-worktree `heavy_lock`

## Goal

Codify proven multi-agent release engineering practices into FeS2 CI and developer tooling: explicit protected test pins, cross-platform filesystem coverage, conflict-free changelog assembly, dry-run release rehearsal, and machine-wide serialization for heavy local runs.

## Scope

- **Protected pins manifest & collision-free ratchets (`scripts/`, `AGENTS.md`, `CONTRIBUTING.md`):**
  - Enumerate protected security guards, wire-contract goldens, and schema snapshots in one manifest (`guards`, `goldens`, `contract_tests`) enforced by CI with an explicit agent stop-rule.
  - Check any shrink-only allowlists monotonically over the PR git range rather than pinning shared global count constants that collide across parallel PRs.
- **Cross-platform CI (`macos-latest`):**
  - Add a `macos-latest` CI leg covering case-insensitive filesystem collisions, `flock`, symlink handling, and Unix-socket permissions, with concurrency cancellation on superseded pushes and zero brittle wall-clock timing gates.
- **`changelog.d/` fragments & dry-run release rehearsal (`scripts/release`):**
  - Adopt one-file-per-change `changelog.d/` fragments to eliminate `CHANGELOG.md` merge conflicts across parallel branches, plus a dry-run-first release rehearsal script validating version alignment, clean-install smoke tests, and required CI status before tagging.
- **Cross-worktree heavy-run lock (`scripts/heavy_lock`):**
  - Provide a lightweight kernel-released `flock` wrapper (`$XDG_CACHE_HOME/fes2/heavy.lock`) so concurrent agent worktrees serialize full test/benchmark runs without exhausting workstation RAM or disk.

## Acceptance Criteria

- Protected pins manifest is verified in CI and documented in `AGENTS.md` and `CONTRIBUTING.md`.
- `macos-latest` CI workflow passes and `scripts/release --dry-run` validates version/changelog/smoke preconditions cleanly.
- `scripts/heavy_lock` serializes concurrent invocations cleanly with automatic lock release on crash/exit.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
