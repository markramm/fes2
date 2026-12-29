---
id: m4-stateless-change-feed-batch-patch-and-move-link-rewrite
title: "M4: Stateless change feed (changes --since), pre-validated patch --batch, move link rewrites, and dated {slug} templates"
type: backlog_item
summary: "Pre-validated atomic CLI fes patch --batch and distinct {slug} vs {id} path templates with static-site ignore presets (fes changes shipped in #54; move link rewrites split to move-rewrites-links-to-the-moved-entry)."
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

- ~~**Stateless change feed (`fes2-index`, `fes2-engine`, `fes2-surfaces`):**~~ **Shipped** in PR #54 (`15b28bb`) as `fes changes` (live-stream sequence unification tracked in [[change-feed-live-events-share-the-log-sequence]]).
- ~~**Comprehensive `move`/rename link rewriting (`fes2-patch`, `fes2-engine`):**~~ **Split out** and accepted as [[move-rewrites-links-to-the-moved-entry]].
- **Pre-validated `fes patch --batch` (`fes2-engine`, `fes2-surfaces`):**
  - Validate every patch operation against schema and CAS preconditions before writing any file, reporting structured per-item validation failures without partial mutations (distinct from sequential stdin `fes batch`).
- **Path template `{slug}` separation & static-site ignore presets (`fes2-engine`):**
  - Expose `{slug}` distinctly from `{id}` in `default_path` templates (e.g. `{date}--{slug}.md`) to avoid doubled dates, handle long-title slug collisions cleanly, and offer optional static-site ignore presets (such as `_index.md` for Hugo-shaped KBs).

## Acceptance Criteria

- `fes changes --since <cursor>` accurately reports creates, updates, and deletes across restarts with monotonic cursors.
- `fes patch --batch` aborts cleanly with zero disk writes if any item fails validation or CAS.
- `fes move` rewrites all supported wikilink and relative Markdown link forms cleanly.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
