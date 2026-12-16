---
id: m3-migrate-cross-kb-wikilinks-and-crlf
title: "M3.x: Preserve cross-KB wikilinks and CRLF frontmatter in migrate"
type: backlog_item
effort: S
kind: feature
milestone: M3
priority: low
rank: 0
status: proposed
tags:
  - m3
  - migrate
---

# M3.x: Preserve cross-KB wikilinks and CRLF frontmatter in migrate

## Goal

Preserve cross-KB wikilink prefixes (`[[other-kb:slug]]`) and handle CRLF frontmatter edge cases during `fes migrate` without stripping namespaces or introducing spurious diffs.

## Acceptance Criteria

- `fes migrate` preserves `[[kb:id]]` cross-KB wikilinks intact.
- CRLF frontmatter rewriting normalizes line endings predictably and passes round-trip idempotency tests.
