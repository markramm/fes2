---
id: fes2-patch
title: "fes2-patch: Pure byte-preserving YAML/Markdown span patcher and .kb/meta/ JSONL codec"
type: component
summary: "Pure &[u8] frontmatter/body span parser, YAML 1.1+1.2 safe scalar emitter, unified diff generator, and value_hash calculator."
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

Pure byte/string transformation crate (`depends_on: [fes2-model]`, zero disk or SQLite I/O) implementing `ADR-0001` §3–§4.

## Public Seam (`src/lib.rs`)

- **Frontmatter & Markdown Span Parser:** Splits UTF-8 (with optional BOM and LF/CRLF preservation) into exact 1-based line numbers and byte ranges for frontmatter keys, Markdown headings (with subtree bounds), `^block-id`s, and `[[wikilinks]]`. Detects and refuses unsafe YAML constructs (`UNSAFE_YAML_CONSTRUCT` on anchors/aliases, merge keys, duplicate keys, or flow-root mappings).
- **Surgical Patch Engine:** Applies `set`, `append`, `remove`, `unset`, and heading/block body edits directly over raw byte spans, double-quoting YAML 1.1/1.2 ambiguous scalars (`"yes"`, `"0005"`, `: `, ` #`) and producing unified diffs for `--dry-run`. Also provides `qualify_bare_wikilinks` (`WikilinkResolution`, `WikilinkRewrite`, `RewrittenWikilinks`) to byte-preservingly rewrite unambiguous bare `[[slug]]` wikilinks in prose while keeping `|alias`, `#heading`, `^block` suffixes, BOM/CRLF, code fences (including nested/mixed ```` ```` ```` / ```` ``` ```` / `~~~` fences), and inline code spans intact.
- **`.kb/meta/` Codec & `value_hash`:** Encodes/decodes `.jsonl` lines and computes deterministic `blake3` hashes for `field` (RFC-8785 JCS), `block`, `heading` (ASCII-whitespace-collapsed subtree), and `quote` containment checks.
