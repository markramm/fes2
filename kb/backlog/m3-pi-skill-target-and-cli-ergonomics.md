---
id: m3-pi-skill-target-and-cli-ergonomics
title: "M3.x: Add SkillTarget::Pi (fes skill install --target pi), lean Pi SKILL.md, and Pi skill package"
type: backlog_item
summary: "Add SkillTarget::Pi to fes skill install, ship a lean CLI-first Pi SKILL.md and zero-dependency package.json Pi skill package, and audit CLI exit codes for Pi's bash tool."
kind: feature
status: accepted
milestone: M3
priority: high
rank: 7
effort: XS
subtask_of: m3-migration-and-production-cutover
touches:
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0009
tags:
  - m3
  - pi
  - skills
  - cli
  - wave-e
---

# M3.x: Add `SkillTarget::Pi` (`fes skill install --target pi`), lean Pi `SKILL.md`, and Pi skill package

## Goal

Deliver a first-class CLI-first experience for the Pi coding agent (`earendil-works/pi`) with zero MCP schema bloat and clean `bash` tool exit-code ergonomics.

## Scope

- **Extend `SkillTarget` (`crates/fes2-surfaces/src/setup_skill.rs`):**
  - Add `SkillTarget::Pi` (`--target pi`), installing `.pi/skills/fes2/SKILL.md` (and documenting `--global` `~/.pi/agent/skills/fes2/SKILL.md` placement).
- **Lean CLI-first Pi `SKILL.md` & zero-dependency `package.json`:**
  - Keep the Pi-installed `SKILL.md` strictly CLI-first (`fes orient`, `fes query`, `fes get`, `fes patch`, `fes lint`, `fes meta`, `fes kb`), omitting MCP tool schemas from its prompt footprint.
  - Document `LEASE_HELD` (exit `4`), `fes lint` (exit `1`), and lockstep `proviso` (`--exit-zero` / `PROVISO_EXIT_ZERO=1`, `--out <path>`) handoffs into `fes meta sweep/verify --from-proviso` (aligning with `proviso` lockstep CLI flags).
  - Add a minimal zero-dependency `package.json` (`"keywords": ["pi-package"]`, `"pi": { "skills": ["./skills"] }`) so `pi install` works directly without Node runtime dependencies.
- **CLI exit-code audit:**
  - Verify via contract tests that non-error query/status/verification subcommands always exit `0` (preserving `4` for `LEASE_HELD`, `1` for `fes lint` errors, and `FesError` codes) so Pi's `bash` tool never misclassifies healthy results as `isError: true`.

## Acceptance Criteria

- `fes skill install --target pi` writes `.pi/skills/fes2/SKILL.md` cleanly with zero MCP schema bloat and documents `LEASE_HELD` (`4`), `fes lint` (`1`), and `proviso` `--from-proviso` handoffs.
- Repository includes a minimal zero-dependency `package.json` Pi skill manifest validated in tests/docs.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
