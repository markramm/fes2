---
id: m3-pin-ids-lowercase-case-folded-links
title: "M3.x: Align wikilink rewriting with case-folded pinned IDs"
type: backlog_item
effort: S
kind: refactor
milestone: M3
priority: low
rank: 34
status: proposed
tags:
  - m3
  - migrate
  - pin-ids
---

# M3.x: Align wikilink rewriting with case-folded pinned IDs

## Goal

Ensure wikilink target rewriting matches lowercased case-folded IDs pinned by `fes migrate --pin-ids` so mixed-case legacy wikilinks resolve cleanly without false broken-link warnings.

## Acceptance Criteria

- Mixed-case wikilinks targeting entries whose IDs were pinned/lowercased resolve via case-folded match or are consistently rewritten.
- Covered by integration tests in `crates/fes2-engine/tests/`.
