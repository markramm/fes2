---
id: m3-shadow-queue-ready-exclusions-and-asks-assignee-fallback
title: "Shadow blocker: queue ready future-retest/container exclusions and queue asks flat-field fallback"
type: backlog_item
kind: feature
status: proposed
milestone: M3
priority: high
rank: 18
effort: M
touches:
  - fes2-engine
  - fes2-model
  - fes2-protocols
tracks:
  - adr-0001
  - adr-0003
tags:
  - m3
  - queue
  - shadow-trial
  - blocker
---

# Shadow blocker: `queue ready` future-retest/container exclusions and `queue asks` flat-field fallback

## Goal

Achieve side-by-side dispatch and operator-ask parity on `fes queue ready`, `fes queue pull-next`, and `fes queue asks` against migrated production research and triage KBs.

## Scope

1. **Future `retest_after` and container/human-gated exclusions in `fes queue ready` / `pull-next`:**
   - In shadow parity testing on a 4,177-task research KB, `fes queue ready` returned `40` ready tasks where the legacy dispatch filter returned `9` (`open`, high-priority, dispatchable).
   - Two gaps cause false-positive dispatches:
     1. Open tasks with a strictly future `retest_after` date (even when `parked_awaiting` is unset) are still treated as `ready`.
     2. Container/epic umbrella tasks and human-gated/human-assigned tasks (`assignee: <operator>` or non-agent markers) are returned by `ready` and `pull-next`.
   - Exclude tasks whose `retest_after > today` from `ready` and `pull-next` by default (adding an opt-in flag if full future visibility is desired), and support declarative `protocols.claimable` exclusion rules in `kb.yaml` (`exclude_id_prefixes`, `exclude_assignees`, or `exclude_fields`).
2. **Flat-field ask support in `fes queue asks --for <person>`:**
   - On a migrated triage KB with `93` open tasks assigned via flat frontmatter fields (`assignee: <person>`, `kind`/`ask_kind`, `park_until`), `fes queue asks --for <person>` returned `0` items because `parse_ask_or_fallback` only reads nested `ask: { for, kind }` objects or `parked_awaiting`.
   - Support declarative `claimable` ask-field mapping (falling back to `assignee` + `ask_kind`/`kind` + `park_until` when nested `ask` is absent), and/or convert flat ask metadata cleanly during `fes migrate`.

## Acceptance Criteria

- `fes queue ready` and `fes queue pull-next` exclude future-dated `retest_after` tasks and configured container/human-assigned exclusions by default, matching legacy dispatchable counts on shadow runs.
- `fes queue asks --for <person>` returns open tasks using either nested `ask:` objects or flat `assignee` + `ask_kind`/`kind`/`park_until` fields.
- Automated parity tests verify both `queue ready` exclusions and flat-field `queue asks` matching.
