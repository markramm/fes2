---
id: a-text-range-works-when-its-bound-looks-like-a-number
title: A text range works when its bound looks like a number
type: backlog_item
summary: "A range on path finds nothing in a folder named 2024, because the bound is taken for a number."
effort: XS
kind: bug
priority: low
rank: 0
status: proposed
touches:
  - fes2-index
tags:
  - interop
---

# A text range works when its bound looks like a number

## Problem

Found in the review of [[spike-drive-fes2-as-an-engine-from-outside]]. With an entry at `2024/year.md`, `fes query --where 'path>=2024/' --where 'path<20240'` finds nothing, though `path>=sub/` with `path<sub0` finds the entries in `sub/`. `builtin_ord` in `crates/fes2-index/src/query/where_clause.rs` leaves out the text comparison when the bound parses as a number. No error or note says so. A high character as the upper bound (`path<2024/` followed by U+10FFFF) works.

## Acceptance Criteria

- Test: a range on `path`, `id` or `title` compares as text, whatever the bound looks like.
- Ranges on number and date fields give the same answers as now.
