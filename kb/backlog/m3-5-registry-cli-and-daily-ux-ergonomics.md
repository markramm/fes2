---
id: m3-5-registry-cli-and-daily-ux-ergonomics
title: "M3.5: KB registry CLI (kb list/add/discover, library trust), mtime sorting, tags/timeline shortcuts, and software template parity"
type: backlog_item
summary: "Add safe atomic CLI registry commands (kb list/add/remove/discover, library trust), --sort mtime, tags/timeline/link shortcuts, --format markdown, and complete software starter template with convention/validation types and today date defaults."
effort: S
kind: feature
milestone: M3
priority: medium
rank: 8
status: accepted
subtask_of: m3-migration-and-production-cutover
touches:
  - fes2-model
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0005
tags:
  - m3
  - cli
  - ergonomics
  - registry
---

# M3.5: KB registry CLI (`kb list/add/discover`, `library trust`), `mtime` sorting, `tags`/`timeline` shortcuts, and software template parity

## Goal

Eliminate hand-editing `~/.config/fes2/config.toml` and cover the everyday CLI shortcuts expected from both core KB and software-KB workflows.

## Scope

- **Atomic registry & trust CLI (`fes2-engine`, `fes2-surfaces`):**
  - `fes kb list`, `fes kb add <name> <path> [--library NAME]`, `fes kb remove <name> [--library NAME]`, `fes kb discover <root>`.
  - `fes library trust [path]` (adds canonical `.fes2-library.toml` to `trusted_library_files` cleanly via temp-file + `rename` without clobbering sibling TOML keys/libraries).
- **Daily query & output ergonomics (`fes2-index`, `fes2-surfaces`):**
  - Index & sort by file `mtime` (`--sort mtime` / `--sort updated`, `--sort -mtime` / `-updated`).
  - Ergonomic shortcuts: `fes tags` (faceted tag counts across KBs), `fes timeline` (temporal range query shortcut), `fes link <src> <rel> <dst>` (wrapper over `patch --append`), and `--format markdown`.
- **Software starter template parity (`fes2-model`, `fes2-engine`):**
  - Include `convention` and `validation` types + `validates` / `governs` fields in `InitTemplate::Software` (`fes init --template software`) and support `default: today` on `FieldType::Date` fields (e.g. `adr.date`).

## Acceptance Criteria

- `fes kb add`, `fes kb discover`, and `fes library trust` safely update `$FES2_CONFIG` / `~/.config/fes2/config.toml` atomically without losing existing libraries or producing invalid TOML.
- `fes query --sort -mtime`, `fes tags`, `fes timeline`, `fes link`, `--format markdown`, and `fes init --template software` (`convention` + `validation` + auto-date on `create -t adr`) are verified end-to-end by integration tests.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
