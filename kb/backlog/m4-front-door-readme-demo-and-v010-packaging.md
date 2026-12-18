---
id: m4-front-door-readme-demo-and-v010-packaging
title: "M4: Front-door README overhaul, 15-second fes demo, doc drift fixes, and v0.1.0 prebuilt release packaging"
type: backlog_item
summary: "Rewrite README.md around the coding-agent + plain-Markdown wedge, unify repo URLs, add a 15-second fes demo command, fix drifted CLI/doc guides, and finalize v0.1.0 prebuilt binary + Homebrew/installer packaging."
effort: S
kind: feature
milestone: M4
priority: high
rank: 6
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-surfaces
  - fes2-model
tracks:
  - adr-0003
tags:
  - m4
  - docs
  - release
  - onboarding
  - wave-c
---

# M4: Front-door `README.md` overhaul, 15-second `fes demo`, doc drift fixes, and `v0.1.0` packaging

## Goal

Close the gap between a strong engine and a 2-minute install-and-try developer experience:

1. **Front-door `README.md` rewrite & metadata alignment:**
   - Replace the opening *"not ready / use Pyrite"* banner with an honest, clear Alpha pitch leading with the 10x wedge: Git-native typed Markdown memory & multi-agent coordination (surgical CAS writes, zero YAML corruption, sub-5ms SQLite queries, budgeted `orient --claim`, and hash-verified freshness).
   - Structure onboarding as a progressive 3-rung ladder: (1) instant zero-schema search/lint on an existing Markdown folder -> (2) `fes init` + agent skill + `orient --claim` + `fes commit` -> (3) opt-in `.kb/meta/` hash-anchored verification & Proviso sweeps.
   - Reconcile repository URLs across `README.md`, `Cargo.toml`, `package.json`, and `docs/`, and update shipped-vs-planned tables (`SqliteReadPool`, `notify` watcher, `ops_artifact*` are already shipped).
2. **15-second `fes demo` command:**
   - Add `fes demo [--dir <path>]` that seeds a small self-contained software/research KB in a scratch directory (or explicit path) and prints a guided 3-command walkthrough demonstrating ready-queue claiming, budgeted `orient`, and `meta stale-diff` after an edit — zero host config mutation.
3. **Fix concrete doc & help drift:**
   - Fix `fes guide queues` (`cli_help_guides.rs` `--to <state>` vs positional `<to_status>`), `docs/agent-integrations.md` (Pi native `--target pi`), `docs/kb-yaml-reference.md` (`version: 1` vs `version: 2` clarity), and remove references to repo-local `scripts/fes2-legacy-tools.py` in installed-binary CLI error hints when the script is not bundled.
4. **Release & installer readiness (`v0.1.0`):**
   - Verify `.github/workflows/release.yml`, `scripts/release --dry-run`, `changelog.d/`, and add copy-paste Homebrew tap / `curl | sh` / `cargo-binstall` metadata so users can install prebuilt macOS/Linux binaries without compiling Rust/C toolchains.

## Acceptance Criteria

- `README.md` walks a new developer from install to first `orient`/`patch`/`commit` in under 2 minutes with accurate shipped-feature tables and consistent URLs.
- `fes demo` runs cleanly with zero host config side effects and passes an integration test verifying its guided commands succeed.
- All doc-tests (`scripts/run-doc-tests.py`) and `scripts/release --dry-run` pass with zero drift.
