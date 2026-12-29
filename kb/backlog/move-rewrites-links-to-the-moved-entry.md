---
id: move-rewrites-links-to-the-moved-entry
title: fes move rewrites wikilinks and relative Markdown links that point at the moved entry
type: backlog_item
summary: "Rewrite every link form to a moved entry, by byte span, with --dry-run."
effort: M
kind: feature
priority: high
rank: 20
status: accepted
touches:
  - fes2-patch
  - fes2-engine
  - fes2-index
tags:
  - links
  - move
  - ochre
---

# fes move rewrites wikilinks and relative Markdown links that point at the moved entry

## Problem

`fes move` renames the file and re-syncs; links that pointed at the old place break. For an Obsidian-style vault this matters on day one. Approved by Mark (2026-12-28) as step 2 of the Ochre groundwork, after relative Markdown links were indexed in #53.

## Wanted

When an entry moves (new path, and new id if the id changes), rewrite every link in the KB that points at it:

- wikilinks: `[[old]]`, `[[kb:old]]`, `[[old#heading]]`, `[[old^block]]`, `[[old|alias]]` (keep the anchor and alias);
- relative Markdown links `[text](../old.md)` and `[text](../old.md#anchor)`, recomputed relative to each linking file; and the moved file's own outgoing relative links, which change when its folder changes.

Use the byte spans in `MarkdownLinkRef` (from #53) and the wikilink spans, so only the link text changes and the rest of each file is byte-for-byte the same. Each rewritten file is a normal FeS2 write (per-file lock, CAS), logged in the change feed under the mover.

`--dry-run` lists every file and link that would change. Links in other KBs (`[[kb:old]]` from a sibling KB) are rewritten if that KB is writable, reported otherwise.

## Acceptance Criteria

- Tests for each link form above, including anchors and aliases, a link from a deeper and a shallower folder, a link inside a code span or fenced block (left alone), and the moved file's own relative links.
- `move --dry-run` writes nothing and reports the same set the real move changes.
- A failure partway leaves every file either old or new, never a half-rewritten link, and says which files changed.
- Docs: `docs/how-fes2-edits-your-files.md` and the `move` help text say links are rewritten.
- fmt, clippy (both feature sets), `cargo test --workspace`, check-code-health, pins and `fes lint` green.

## Notes

Split out of `m4-stateless-change-feed-batch-patch-and-move-link-rewrite` (deferred), whose change-feed part shipped in #54. Parser: `crates/fes2-patch` body links; resolver: `resolve_relative_link` in `crates/fes2-index/src/body_links.rs`.
