---
id: fes2-patch
title: "fes2-patch: parses an entry and edits only the bytes a patch names"
type: component
summary: "Parses an entry's Markdown and frontmatter, applies patch operations to its text, and hashes the text a meta record is anchored to; no I/O."
kind: crate
repo_path: "crates/fes2-patch"
owner: core
implements:
  - adr-0001
  - adr-0006
depends_on:
  - fes2-model
tags:
  - crate
  - yaml
  - markdown
  - patcher
---

# `fes2-patch`

Parses an entry's Markdown and frontmatter, and applies patch operations to its text. It also computes anchors: the hashes a meta record keeps of the text it is about. It depends only on [[fes2-model]]; `fes2-protocols`, the index and the engine build on it.

## What it promises

- A patch changes only the bytes the operation names. Key order, comments, quoting, line endings and a byte-order mark stay as written.
- It does no disk or database I/O. Every function works on strings already in memory.
- It refuses frontmatter that a byte-level edit cannot preserve: a flow-style root, merge keys, anchors and aliases.
- Scalars and keys it writes are quoted so that YAML 1.1 and YAML 1.2 parsers read them the same way.
- Anchor hashes of a field are `sha256:` over canonical JSON (RFC 8785); hashes of a block, heading, quote, and of the frontmatter and body layers, are `blake3:`. Older `blake3:` field anchors are still verified. See [[adr-0001]].

## Layout

- `document.rs`: parses an entry into a `ParsedEntry`, with the byte span of each frontmatter key and the body's headings, blocks and links.
- `frontmatter_scan.rs`, `markdown_scan.rs`, `markdown_embeds.rs`: the scanners `document.rs` uses for frontmatter keys, body structure, and wikilinks and embeds.
- `patcher/`: applies patch operations: field edits, list items, list-item sub-keys, body sections and blocks, and wikilink rewrites.
- `yaml_emit.rs`: writes YAML for frontmatter values and for a new entry.
- `anchor/`: anchor hashes, the check that anchored text has not changed, the report for a stale anchor, and reading and writing `.kb/meta/` JSONL lines.

## Where to start reading

1. `crates/fes2-patch/src/document.rs`: `parse_entry` and `ParsedEntry`.
2. `crates/fes2-patch/src/patcher/mod.rs`: `apply_patch_ops`.
3. `crates/fes2-patch/src/anchor/mod.rs`: `compute_target_hash` and `evaluate_verification`.
