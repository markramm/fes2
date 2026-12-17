---
id: m4-patch-replace-body-for-full-markdown-editors
title: "M4.x: Add PatchOp::ReplaceBody for full-body Markdown saves preserving frontmatter under CAS"
type: backlog_item
summary: "Add PatchOp::ReplaceBody to fes2-model, fes2-patch, fes2-engine, and fes2-surfaces so Markdown editors can save full body edits under blake3 CAS without re-serializing YAML frontmatter bytes."
kind: feature
status: accepted
milestone: M4
priority: high
effort: S
rank: 5
subtask_of: m4-api-ui-readiness-and-public-launch
tracks:
  - adr-0001
  - adr-0003
touches:
  - fes2-model
  - fes2-patch
  - fes2-engine
  - fes2-surfaces
tags:
  - m4
  - patch
  - editor
  - ui
---

# M4.x: Add `PatchOp::ReplaceBody` for full-body Markdown saves preserving frontmatter under CAS

## Goal

Enable local Markdown editors and web draft UIs to save arbitrary full-body edits (including lead prose above the first heading or reordered sections) under `blake3` `expect_hash` CAS while preserving the entry's YAML frontmatter bytes verbatim.

## Scope

- **`PatchOp::ReplaceBody { content: String }` & Disjoint-Layer CAS (`fes2-model`, `fes2-patch`, `fes2-engine`):**
  - Add `ReplaceBody { content: String }` to `PatchOp` in `crates/fes2-model/src/request.rs`.
  - Implement byte-preserving body replacement in `fes2-patch` so the frontmatter fence, comments, key ordering, quoting, and trailing delimiter remain untouched byte-for-byte.
  - Add optional disjoint-layer CAS preconditions (`expect_body_hash` / `expect_frontmatter_hash` alongside `expect_hash`) and structured CAS conflict metadata (`current_hash`, `current_body_hash`, `current_frontmatter_hash`) so a background agent patching frontmatter (`tags`, `status`, relations) never triggers a false save conflict while a human edits prose (and true body conflicts render clean inline merge diffs in one round-trip).
  - Enforce the **post-merge re-parse & epistemic staleness invariant**: when a body save (or frontmatter patch) merges cleanly after a concurrent disjoint-layer edit, re-parse the merged post-patch document before updating SQLite projections and evaluating `.kb/meta/` staleness, emitting `changed_layers: ["body"]` (or `["frontmatter"]`) so verifications never anchor to a stale pre-merge `body_hash`.
- **Surface parity (`fes2-surfaces`):**
  - Expose `--replace-body <FILE|->` on CLI `fes patch`, `replace_body` on MCP `kb_patch`, and `ReplaceBody` over HTTP `/api/v2/rpc`.

## Acceptance Criteria

- `proptest` and unit byte-preservation tests verify untouched YAML frontmatter (including comments, blank lines, and custom formatting) survives `ReplaceBody` byte-for-byte.
- Integration tests verify `expect_hash` CAS conflict rejection and full CLI, HTTP RPC, and MCP `kb_patch` parity.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
