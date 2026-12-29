---
id: move-misses-links-in-another-letter-case
title: "A move misses relative Markdown links in another letter case"
type: backlog_item
summary: "On a case-insensitive disk [y](Old.md) opens old.md, but a move neither rewrites nor reports it."
effort: S
kind: bug
priority: low
status: proposed
touches:
  - fes2-engine
tags:
  - move
  - links
---

# A move misses relative Markdown links in another letter case

## Problem

On a case-insensitive disk `[y](Old.md)` opens `old.md` and lint is clean. `fes move old new.md` compares paths exactly, so the link is neither rewritten nor reported, and lint then reports an error. Found in the cold review of PR #63.

## Acceptance Criteria

- The link is rewritten, or listed in `warnings`, when it opens the moved file on this disk. On a case-sensitive disk it is left alone.
