---
id: m3-image-embed-lint-fix-and-mount-read-only
title: "M3.x: Fix ![[asset]] embed broken-link false positive and enforce mount-level read_only in .fes2-library.toml"
type: backlog_item
summary: "Stop parsing Obsidian-style ![[assets/image.png]] embeds as broken entry wikilinks in fes2-patch and enforce mount-level read_only = true (mount.read_only || schema.read_only) in ScopedLibrary so reference KBs stay writable for authors and immutable for consumers."
effort: S
kind: bug
milestone: M3
priority: medium
rank: 0
status: proposed
subtask_of: m3-migration-and-production-cutover
touches:
  - fes2-model
  - fes2-patch
  - fes2-engine
tracks:
  - adr-0001
  - adr-0003
  - adr-0010
tags:
  - m3
  - links
  - lint
  - authz
  - read-only
---

# M3.x: Fix `![[asset]]` embed broken-link false positive and enforce mount-level `read_only`

## Goal

Eliminate two sharp friction points discovered when designing reusable KB libraries and visual/comp workflows: (1) Markdown image embeds (`![[assets/foo.png]]`) currently trigger false-positive `broken_link` lint errors, and (2) `read_only: true` currently only lives in `kb.yaml` rather than at the consumer mount level in `.fes2-library.toml` / `config.toml`.

## Scope

- **Distinguish image/file embeds from entry wikilinks (`fes2-patch/src/markdown_scan.rs`, `ops_lint.rs`):**
  - Stop treating `!`-prefixed non-Markdown embeds (`![[assets/diagram.png]]`, `![[file.pdf]]`, etc.) as broken entry wikilinks in `scan_body_wikilink_spans` / `lint_links.rs` (while optionally checking that referenced static asset paths exist within the KB root).
- **Mount-level `read_only = true` (`fes2-engine/src/library.rs`, `authz.rs`):**
  - Support `read_only = true` on KB mount entries in `.fes2-library.toml` and `config.toml`, and enforce `mount.read_only || schema.read_only` in `ScopedLibrary` (`authz.rs`).
  - Solves the author-vs-consumer paradox: upstream reference KB authors can keep editing their own repo normally while downstream consumers mount the repo strictly read-only.

## Acceptance Criteria

- Entries embedding `![[assets/mockup.png]]` produce zero `broken_link` errors in `fes lint` (while real broken `[[missing-entry]]` wikilinks still report cleanly).
- A KB mounted with `read_only = true` in `.fes2-library.toml` or `config.toml` rejects all write/meta/queue mutations with `PERMISSION_DENIED` even when its `kb.yaml` has `read_only: false`.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
