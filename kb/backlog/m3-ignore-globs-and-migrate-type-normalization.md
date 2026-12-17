---
id: m3-ignore-globs-and-migrate-type-normalization
title: "M3.x: Support kb.yaml ignore_globs and --normalize-types in fes migrate"
type: backlog_item
summary: "Add declarative ignore_globs in kb.yaml v2 for non-entry Markdown files and an opt-in --normalize-types / --type-map option in fes migrate to collapse legacy type spelling drift cleanly."
kind: feature
status: in_progress
milestone: M3
priority: high
effort: M
rank: 10
subtask_of: m3-migration-and-production-cutover
tracks:
  - adr-0001
  - adr-0002
touches:
  - fes2-model
  - fes2-patch
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tags:
  - m3
  - schema
  - migrate
  - lint
---

# M3.x: Support `kb.yaml` `ignore_globs` and `--normalize-types` in `fes migrate`

## Goal

Real-world v1 KB directories often contain auxiliary non-entry Markdown files (READMEs, provenance sidecars, dataset tables, raw exports) alongside historical `type:` spelling drift (such as underscore, space, and hyphen variants). Support excluding non-entry files declaratively in `kb.yaml` v2 and normalizing type drift cleanly during migration.

## Scope

- **Declarative `ignore_globs` in `kb.yaml` v2 (`fes2-model`, `fes2-index`, `fes2-engine`):**
  - Support an optional top-level `ignore_globs: [...]` list in `kb.yaml` (for example `**/README*.md`, `**/*.PROVENANCE.md`, `datasets/**`).
  - Honor `ignore_globs` consistently across `sync`, `lint`, `orient`, and `migrate` so matched files neither fail frontmatter parsing nor emit false unindexed-file warnings.
- **Type normalization in `fes migrate` (`fes2-patch`, `fes2-engine`, `fes2-surfaces`):**
  - Add opt-in `--normalize-types` (collapsing separator/case drift like underscores or spaces into canonical kebab-case schema type names) and `--type-map <file>` (explicit legacy-to-canonical type mappings).
  - Support `--dry-run` unified diff preview and rewrite `type:` via byte-preserving `fes2-patch` without re-serializing untouched frontmatter or body bytes.

## Acceptance Criteria

- `sync`, `lint`, `orient`, and `migrate` all honor `kb.yaml` `ignore_globs` identically, verified by glob-exclusion integration tests.
- `fes migrate --normalize-types` and `--type-map` rewrite `type:` fields byte-preservingly, pass round-trip idempotency tests, and leave unmatched bytes verbatim.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
