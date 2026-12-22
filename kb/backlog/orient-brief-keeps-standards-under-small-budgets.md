---
id: orient-brief-keeps-standards-under-small-budgets
title: "Keep coding standards in the dev orient brief under a small budget"
type: backlog_item
effort: S
kind: bug
milestone: M4
priority: medium
rank: 0
status: accepted
tags:
  - orient
  - pi
  - budget
touches:
  - fes2-engine
---

# Keep coding standards in the dev orient brief under a small budget

## Problem

When the Pi `fes2-worker` extension claims a ticket, the brief leaves out the coding standards an implementing agent is held to in review. On `m2b-protocol-slot-lint-and-schema-visibility` the brief listed nine ADRs and left out `val-red-first-and-prepush-suite`, `val-clippy-and-size-budgets`, `conv-boring-rust-and-small-seams`, `conv-guest-in-host-state` and `design` with "exceeded 800-word budget".

Three things combine:

1. `extensions/fes2-worker.ts` always passes `--budget 800` (`DEFAULT_BUDGET`), which overrides the `dev` profile's `budget_words: 5000` in `kb/kb.yaml`.
2. Sections fill in profile order, and `governing_adrs` (cap 1,400 words) comes before `standards` (cap 500), so the standards are left out first.
3. `governing_adrs` follows `touches -> implements`, so a ticket touching `fes2-engine`, `fes2-protocols` and `fes2-surfaces` lists nearly every ADR, though it `tracks` only ADR-0002.

## Proposal

- **Extension:** stop passing `--budget` on claim, so the profile's own budget applies; keep `--budget 400` only for the post-compaction refresh.
- **Engine:** when `--budget` is below the profile's `budget_words`, scale every section's `cap_words` down in proportion, rather than filling sections in order until the budget is gone, so each section keeps at least its first rows.
- **Profile (decided 2026-12-22):** in `kb/kb.yaml`, put `standards` before `governing_adrs`, and list ADRs from `tracks` first, adding `touches -> implements` ADRs only while budget remains.

## Acceptance Criteria

- `/fes-claim` on `m2b-protocol-slot-lint-and-schema-visibility` returns a brief that includes the red-first and clippy/size-budget standards.
- `fes orient dev <id> --budget 800` keeps at least one row of every section that has rows, and lists what it left out.
- Without `--budget`, the profile's `budget_words` applies (unchanged).
- The `dev` profile lists `standards` before `governing_adrs`, and `tracks` ADRs before `touches -> implements` ones.
- Tests cover a budget below the profile's, and section order.
