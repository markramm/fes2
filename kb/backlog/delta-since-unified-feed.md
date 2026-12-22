---
id: delta-since-unified-feed
title: "Design a unified fes delta --since feed of entry and meta changes"
type: backlog_item
effort: M
kind: feature
milestone: M4
priority: low
rank: 0
status: deferred
tags:
  - delta
  - pulse
  - design
---

# Design a unified `fes delta --since` feed of entry and meta changes

## Decision (2026-12-22)

Folded into the change feed in [[m4-stateless-change-feed-batch-patch-and-move-link-rewrite]] and deferred with it to M5. Kept for its problem statement.

## Problem

To catch up on a KB, an agent joins two calls by hand: `fes queue pulse --since` for `.kb/meta/` activity, and `fes query --since` for Markdown edits, then groups the results by entry.

## Proposal

A new command and RPC op, `fes delta --since <duration|date|rfc3339>`, that returns both kinds of change grouped by entry.

This adds a public command, so the shape is the maintainer's call. Settle first:

- A new top-level command, or a `--group-by entry` option on an existing one.
- Whether it is a separate RPC op or a combination of the existing `queue_pulse` and `query` ops.
- Its output contract, and how it relates to `fes pulse` and `queue pulse`.

## Acceptance Criteria

- A decision on the shape above, recorded on this ticket, before any code.
- If built: `fes delta --since 2h` returns entry and `.kb/meta/` changes grouped by entry, in every output format, with the same `--since` semantics as `query` (including the date-only handling fixed in `m3-upstream-cli-artifact-nonkb-and-subday-fixes`).
