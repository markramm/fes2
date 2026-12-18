---
id: m4-seam-orient-footgun-cards-and-single-bet-type
title: "M4: Zero-touch Seam footgun cards in fes orient and lean 1-file convergence_record starter preset"
type: backlog_item
summary: "Inject compact stack-matched footgun cards (~300-500 tokens) from mounted read-only Seam packs during fes orient, and offer a lean 4-core-type + 1 convergence_record software preset."
effort: S
kind: feature
milestone: M4
priority: medium
rank: 0
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0002
  - adr-0005
tags:
  - m4
  - orient
  - seam
  - convergence-review
---

# M4: Zero-touch Seam footgun cards in `fes orient` and lean 1-file `convergence_record` starter preset

## Problem

Convergence Review #1 (`kb-fes2-ecosystem:2026-12-18-convergence-review-stealth-sw-dev-loop`) found two usability bottlenecks preventing daily leverage from mounted reference packs and set-based learning:

1. **Reference packs require manual 3-step queries:** Even when read-only `seam` packs are mounted in `.fes2-library.toml`, agents rarely remember to query them mid-task—and when they do, full entries consume too much context budget.
2. **Over-normalized set-based schemas go unused:** Splitting set-based learning into 4 separate entry types + 5 relations (`assumption`, `experiment`, `tradeoff_curve`, `convergence_review`) yielded 0 real instances across >1,300 KB entries, whereas a single plain-Markdown `convergence_record` / `bet` entry captures assumptions, trade-off curves, harvested ideas, and eliminated branches atomically in `<5` minutes.

## Scope

1. **Compact pack footgun cards in `orient_profiles`:**
   - Support an optional `orient_profiles` section (e.g., `source: pack_cards` or tag/stack-matched cross-KB snippet query against `read_only: true` mounted packs) that injects the top 3–5 matching compact footgun/decision bullets (`~300–500` tokens total) into `fes orient` automatically.
2. **Lean software preset update (`templates.rs`):**
   - Keep the starter software `kb.yaml` ultra-lean (4 proven core types: `backlog_item`, `adr`, `note`, `goal`) plus **1 opt-in `convergence_record` type** (recording dominant risk, assumptions tested, trade-off curve, harvested ideas, and eliminated rationale in one plain-Markdown file).

## Acceptance Criteria

- Mounting a local `read_only = true` Seam pack in `.fes2-library.toml` surfaces compact stack-matched footgun/decision bullets in `fes orient` within a strict `<= 500`-token budget.
- `fes init --template software` scaffolds a lean `kb.yaml` v2 with the optional single-file `convergence_record` type passing `fes lint` with 0 errors and 0 warnings.
