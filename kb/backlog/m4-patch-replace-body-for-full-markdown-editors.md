---
id: m4-patch-replace-body-for-full-markdown-editors
title: "M4.x: Add PatchOp::ReplaceBody for full-body Markdown saves preserving frontmatter under CAS"
type: backlog_item
summary: "Add PatchOp::ReplaceBody to fes2-model, fes2-patch, fes2-engine, and fes2-surfaces so Markdown editors can save full body edits under blake3 CAS without re-serializing YAML frontmatter bytes."
kind: feature
status: proposed
milestone: M4
priority: medium
effort: S
rank: 0
subtask_of: m4-editor-lsp-and-polish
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

- **`PatchOp::ReplaceBody { content: String }` (`fes2-model`, `fes2-patch`, `fes2-engine`):**
  - Add `ReplaceBody { content: String }` to `PatchOp` in `crates/fes2-model/src/request.rs`.
  - Implement byte-preserving body replacement in `fes2-patch` so the frontmatter fence, comments, key ordering, quoting, and trailing delimiter remain untouched byte-for-byte.
  - Reject stale edits via `expect_hash` CAS and run standard post-patch link/epistemic/index updates.
- **Surface parity (`fes2-surfaces`):**
  - Expose `--replace-body <FILE|->` on CLI `fes patch`, `replace_body` on MCP `kb_patch`, and `ReplaceBody` over HTTP `/api/v2/rpc`.

## Acceptance Criteria

- `proptest` and unit byte-preservation tests verify untouched YAML frontmatter (including comments, blank lines, and custom formatting) survives `ReplaceBody` byte-for-byte.
- Integration tests verify `expect_hash` CAS conflict rejection and full CLI, HTTP RPC, and MCP `kb_patch` parity.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
