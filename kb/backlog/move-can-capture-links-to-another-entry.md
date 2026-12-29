---
id: move-can-capture-links-to-another-entry
title: "A move can take over links that resolved to another entry"
type: backlog_item
summary: "A wikilink that found another entry by its last path part resolves to the moved entry if the move puts a file at exactly that path. Warn about it."
effort: S
kind: bug
priority: low
status: proposed
touches:
  - fes2-engine
  - fes2-index
tags:
  - move
  - links
---

# A move can take over links that resolved to another entry

## Problem

`[[arch/foo]]` resolves to the entry with id `foo` by its last path part when nothing has the id or path `arch/foo`. Move another entry to `arch/foo.md` and the same link resolves to that entry, because an exact path wins. No file changes, and nothing is reported. This follows from the resolution order in `resolve_link_target`; `fes create` should be able to do the same (from reading, not tried). Reproduced while fixing PR #63: `fes neighbors` on the linking note showed `foo` before the move and the moved entry after it.

## Acceptance Criteria

- `fes move` and `--dry-run` list links that resolve to a different entry after the move, or the maintainer decides this is expected.
