---
id: m4-stateless-change-feed-batch-patch-and-move-link-rewrite
title: "M4: Stateless change feed (changes --since), pre-validated patch --batch, move link rewrites, and dated {slug} templates"
type: backlog_item
summary: "Add stateless delta queries (fes changes --since <cursor>) for periodic conductors, pre-validated CLI fes patch --batch, comprehensive link rewriting on move/rename, and distinct {slug} vs {id} path templates with static-site ignore presets."
effort: M
kind: feature
milestone: M5
priority: medium
rank: 4
status: deferred
subtask_of: m4-editor-lsp-and-polish
touches:
  - fes2-model
  - fes2-patch
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0003
  - adr-0005
tags:
  - m4
  - changes
  - batch
  - links
  - ux
---

# M4: Stateless change feed (`changes --since`), pre-validated `patch --batch`, `move` link rewrites, and dated `{slug}` templates

## Goal

Give periodic conductors, offline sync pipelines, and bulk editorial workflows reliable stateless change tracking, atomic pre-validated batch edits, complete link rewriting on moves/renames, and collision-free dated path templates.

## Scope

- **Stateless change feed (`fes2-index`, `fes2-engine`, `fes2-surfaces`):**
  - Add `fes changes --since <cursor>` (CLI + HTTP RPC) returning `{created, updated, deleted, next_cursor}` without requiring a persistent SSE connection.
  - Include `.kb/meta/` activity grouped by entry, so one call replaces `queue pulse --since` plus `query --since` (folded in from [[delta-since-unified-feed]] on 2026-12-22). Settle first: one command or two, and how it relates to `fes pulse` and `queue pulse`. `--since` accepts the same durations and dates as `query`.
- **Pre-validated `fes patch --batch` (`fes2-engine`, `fes2-surfaces`):**
  - Validate every patch operation against schema and CAS preconditions before writing any file, reporting structured per-item validation failures without partial mutations.
- **Comprehensive `move`/rename link rewriting (`fes2-patch`, `fes2-engine`):**
  - Rewrite all link forms (`[[kb:old]]`, `[[old#heading]]`, `[[old^block]]`, `[[old|alias]]`, and relative Markdown links) under per-file locks when moving or renaming entries, with `--dry-run` preview.
- **Path template `{slug}` separation & static-site ignore presets (`fes2-engine`):**
  - Expose `{slug}` distinctly from `{id}` in `default_path` templates (e.g. `{date}--{slug}.md`) to avoid doubled dates, handle long-title slug collisions cleanly, and offer optional static-site ignore presets (such as `_index.md` for Hugo-shaped KBs).

## Acceptance Criteria

- `fes changes --since <cursor>` accurately reports creates, updates, and deletes across restarts with monotonic cursors.
- `fes patch --batch` aborts cleanly with zero disk writes if any item fails validation or CAS.
- `fes move` rewrites all supported wikilink and relative Markdown link forms cleanly.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
