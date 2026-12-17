---
id: m3-guest-write-undolog-library-drift-and-no-env
title: "M3.x: Guest-write UndoLog rollback, library drift diagnostics, and no-ambient-.env guarantee"
type: backlog_item
summary: "Adopt a unified guest-in-host-state write contract with reverse UndoLog rollback and left_behind diagnostics on compound commands, add fes library which/diff drift checks, and enforce zero ambient .env loading."
effort: M
kind: feature
milestone: M3
priority: medium
rank: 28
status: proposed
subtask_of: m3-migration-and-production-cutover
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0003
  - adr-0010
tags:
  - m3
  - reliability
  - security
  - config
---

# M3.x: Guest-write `UndoLog` rollback, library drift diagnostics, and no-ambient-`.env` guarantee

## Goal

Ensure compound commands never leave partial debris on failure, never silently overwrite user-authored host configs or silently shadow competing library definitions, and never load ambient `.env` files from untrusted working directories.

## Scope

- **Guest-in-host-state contract & `UndoLog` (`fes2-engine`, `fes2-surfaces`):**
  - Codify a reusable `UndoLog` rollback helper for multi-step creation commands (`init`, `kb add`, `migrate --out`, MCP/skill config installers): unwind created resources in reverse order, unlink only files whose bytes still match what was written, remove directories only while empty, never touch pre-existing files, and emit structured `left_behind` diagnostics if rollback fails.
  - Refuse lossy rewrites of host/user-owned config files unless `--force` is supplied, and print what was replaced.
- **Library drift diagnostics (`fes2-engine`, `fes2-surfaces`):**
  - Add `fes library which` (showing active library source, config file path, precedence reason, and any shadowed configs) and `fes library diff` (comparing competing/repo-local configs), plus a guard refusing config saves that would silently drop unmentioned registered KBs.
- **No ambient `.env` reading:**
  - Verify and pin via integration test that `fes` never auto-loads `.env` files from `$PWD` or KB roots.

## Acceptance Criteria

- Failure-injection tests verify `UndoLog` unwinds partial `init`/`kb add`/`migrate --out` artifacts cleanly and reports `left_behind` on unwind failure.
- `fes library which` surfaces shadowed/competing configs clearly, and tests confirm ambient `.env` files in `$PWD` have zero effect on `fes` behavior.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
