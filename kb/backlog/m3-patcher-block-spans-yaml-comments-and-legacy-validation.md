---
id: m3-patcher-block-spans-yaml-comments-and-legacy-validation
title: "M3.x: Fix multi-line ^block-id spans, colon-in-comment YAML slicing, map-key quoting, fence nesting, and legacy patch validation"
type: backlog_item
summary: "Expand ^block-id anchors to full paragraphs (with wrap-insensitive verification), fix column-0 comment colon truncation in frontmatter key spans, quote YAML map keys, handle nested/mixed code fences, and allow patching legacy entries with undeclared fields."
kind: bug
status: accepted
milestone: M3
priority: high
effort: M
rank: 18
subtask_of: m3-migration-and-production-cutover
tracks:
  - adr-0001
  - adr-0002
  - adr-0008
touches:
  - fes2-patch
  - fes2-engine
tags:
  - m3
  - patch
  - yaml
  - markdown
  - p0
---

# M3.x: Fix multi-line `^block-id` spans, colon-in-comment YAML slicing, map-key quoting, fence nesting, and legacy patch validation

## Goal

Eliminate subtle byte-corruption and verification blind spots in `fes2-patch` and make `fes patch` safe on migrated legacy entries that carry historical fields or multi-line Markdown paragraphs.

## Scope

- **Full-paragraph `^block-id` spans & wrap normalization (`crates/fes2-patch/src/markdown_scan.rs`, `anchor.rs`, `patcher.rs`):**
  - Expand `BlockSpan` from single-line matching to full paragraphs (and standalone `^block-id` lines), avoid false positives on inline math such as `x ^2`, and normalize hard line-wraps per `[[adr-0001]]` so edits anywhere in a multi-line paragraph properly mark verifications `Stale` and `--replace-block` replaces the whole paragraph cleanly.
- **Fix frontmatter span slicing on comments with colons (`crates/fes2-patch/src/document.rs`):**
  - Fix `scan_frontmatter_key_spans` so column-0 `# comment: with colon` lines inside indented YAML blocks/lists do not terminate the parent key's `value_end` prematurely and leave orphaned list items on `--remove` or `--unset`.
- **YAML emitter & Markdown fence fixes (`yaml_emit.rs`, `markdown_scan.rs`):**
  - Quote `Value::Object` map keys containing `:`, `#`, spaces, or YAML 1.1 keywords in `crates/fes2-patch/src/yaml_emit.rs`.
  - Improve list-append emission to preserve block formatting/comments where possible, and fix fence state tracking on nested/mixed fences (```` / ``` / `~~~`).
- **Permissive / touched-field-scoped validation on `patch` (`crates/fes2-engine/src/validate.rs`):**
  - Allow patching unrelated fields or status transitions on legacy entries that contain an undeclared field or legacy type without failing the whole-entry validator on untouched fields.

## Acceptance Criteria

- `proptest` and unit tests verify multi-line paragraph `^block-id` anchors detect middle-line edits as `Stale`, ignore `x ^2`, survive line-wrap reflows, and replace cleanly with `--replace-block`.
- Frontmatter patch tests cover column-0 `# comment: colon` inside YAML lists, special-character map keys, and nested/mixed code fences with zero orphaned bytes.
- Integration tests confirm `fes patch` can update status/tags on a legacy entry that has pre-existing undeclared frontmatter fields.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
