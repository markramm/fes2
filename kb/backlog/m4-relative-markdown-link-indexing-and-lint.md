---
id: m4-relative-markdown-link-indexing-and-lint
title: "M4: Index standard relative Markdown links into idx_edge and lint"
type: backlog_item
summary: "Parse and index standard relative Markdown links ([text](../other.md#heading)) into idx_edge with path-based resolution and broken-link lint diagnostics for Git, Obsidian, and static-site KBs."
effort: M
kind: feature
milestone: M5
priority: medium
rank: 3
status: done
subtask_of: m4-editor-lsp-and-polish
touches:
  - fes2-patch
  - fes2-index
  - fes2-engine
tracks:
  - adr-0001
  - adr-0007
tags:
  - m4
  - links
  - graph
  - markdown
---

# M4: Index standard relative Markdown links into `idx_edge` and `lint`

## Goal

Make standard Git/Markdown/Obsidian relative file links (`[label](../dir/entry.md#heading)`) first-class graph edges alongside `[[wikilinks]]` and frontmatter `ref`/`ref_list` fields, enabling seamless backlinks, `neighbors`, and static-site publishing.

## Scope

- **Markdown link extraction (`fes2-patch`, `fes2-index`):**
  - Extract relative `.md` links outside fenced/inline code spans (excluding external `http://`/`https://`/`mailto:` URLs and image embeds unless configured).
  - Resolve relative target paths against the source entry directory into canonical `(target_kb, target_id)` edges in `idx_edge` while preserving optional `#heading` anchors.
- **Lint & graph parity (`fes2-engine`):**
  - Report broken relative Markdown links cleanly in `fes lint` (distinguishing missing targets from static non-entry asset links) and surface incoming/outgoing Markdown link edges in `fes neighbors`.

## Acceptance Criteria

- Relative Markdown links across sibling and nested folders resolve into `idx_edge` and appear in `fes neighbors` and `graph.neighbors` queries.
- Broken relative `.md` links are reported by `fes lint`, while code-fenced examples and external URLs produce zero false positives.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.

## Shipped

Shipped in PR #53 (`5f29d18`) on 2026-12-28: relative Markdown link extraction, `idx_edge` indexing, `fes neighbors`/`graph.neighbors` parity, and broken-link lint diagnostics.
