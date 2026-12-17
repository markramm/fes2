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

- **Frontmatter & Markdown Span Parser:** Splits UTF-8 (with optional BOM and LF/CRLF preservation) into exact 1-based line numbers and byte ranges for frontmatter keys (handling quoted keys, block scalars, and column-0 `# comment: colon` lines inside indented blocks/lists without premature truncation), Markdown headings (with subtree bounds), full-block `^block-id` spans (`BlockSpan { start_line, end_line, byte_start, byte_end }` covering multi-line paragraphs, blockquotes, tables, trailing list-item continuations, and standalone whole-list or fenced-code blocks, while ignoring inline math such as `x ^2`, `10 ^6`, `a^b` and 4-backtick/tilde nested fences), and `[[wikilinks]]`. Detects and refuses unsafe YAML constructs (`UNSAFE_YAML_CONSTRUCT` on anchors/aliases, merge keys, duplicate keys, or flow-root mappings).
- **Surgical Patch Engine:** Applies `set`, `append` (preserving existing block-list indentation and header/interior/inline/trailing comments when appending to block sequences), `remove`, `unset`, and heading/full-block body edits (`--replace-block` replacing the full `start_line..=end_line` span, normalizing payload newlines to the document's LF/CRLF ending, and preserving trailing vs. standalone `^block-id` placement without duplicating an explicit marker) directly over raw byte spans, double-quoting YAML 1.1/1.2 ambiguous scalars and `Value::Object` map keys (`format_yaml_key`: `:`, `#`, spaces, backslashes, YAML punctuation, ISO dates, leading-zero numbers, YAML 1.1 keywords) and producing unified diffs for `--dry-run`. Also provides `qualify_bare_wikilinks` (`WikilinkResolution`, `WikilinkRewrite`, `RewrittenWikilinks`) to byte-preservingly rewrite unambiguous bare `[[slug]]` wikilinks in prose while keeping `|alias`, `#heading`, `^block` suffixes, BOM/CRLF, code fences (including nested/mixed ```` ```` ```` / ```` ``` ```` / `~~~` fences), and inline code spans intact.
- **`.kb/meta/` Codec & `value_hash`:** Encodes/decodes `.jsonl` lines and computes deterministic `blake3` hashes for `field` (RFC-8785 JCS), `block` (full paragraph with trailing/standalone `^block-id` marker stripped and ASCII whitespace collapsed so line-wrap reflows keep stable hashes while middle-line edits mark verifications `Stale`), `heading` (ASCII-whitespace-collapsed subtree), and `quote` containment checks.
