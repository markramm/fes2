---
id: m3-import-v1-registry-config
title: "M3.x: Import legacy v1 config.yaml multi-KB registry into fes2 config.toml"
type: backlog_item
summary: "Provide fes kb import-v1 <config.yaml> to atomically convert a legacy v1 multi-KB registry (spanning multiple root directories and custom KB names) into ~/.config/fes2/config.toml."
kind: feature
status: in_progress
milestone: M3
priority: medium
effort: S
rank: 14
subtask_of: m3-migration-and-production-cutover
blocked_by:
  - m3-5-registry-cli-and-daily-ux-ergonomics
tracks:
  - adr-0003
touches:
  - fes2-engine
  - fes2-surfaces
tags:
  - m3
  - migrate
  - registry
  - cli
---

# M3.x: Import legacy v1 `config.yaml` multi-KB registry into `fes2` `config.toml`

## Goal

Eliminate error-prone manual `fes kb add` scripting when onboarding a multi-KB setup whose v1 `config.yaml` spans multiple parent directories and includes KBs whose registry names differ from their directory names.

## Scope

- **`fes kb import-v1 <path/to/config.yaml>` (`fes2-engine`, `fes2-surfaces`):**
  - Parse the legacy v1 `knowledge_bases:` YAML list (`name`, `path`, optional `read_only` / `description`).
  - Support `--library <NAME>` (defaulting to a named target library in `$FES2_CONFIG` / `~/.config/fes2/config.toml`), `--dry-run`, and `--skip-missing`.
  - Preserve explicit registry names even when the folder basename differs.
  - Skip non-existent paths cleanly when `--skip-missing` is passed, reporting skipped entries explicitly.
  - Write `$FES2_CONFIG` / `~/.config/fes2/config.toml` atomically (temp-file + `rename`) without clobbering existing sibling libraries or top-level TOML settings.

## Acceptance Criteria

- `fes kb import-v1 --dry-run` previews additions, preserved custom names, and skipped missing paths without modifying config files.
- Applying the import updates the target library atomically while preserving unrelated libraries and keys in `$FES2_CONFIG` / `~/.config/fes2/config.toml`.
- Covered by integration tests in `crates/fes2-engine/tests/` and `crates/fes2-surfaces/tests/`.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
