---
id: suggest-serve-when-sync-is-slow
title: "Measure CLI sync on large libraries and suggest fes2 serve when it is slow"
type: backlog_item
effort: S
kind: feature
milestone: M4
priority: low
rank: 0
status: deferred
tags:
  - performance
  - daemon
  - sync
---

# Measure CLI sync on large libraries and suggest `fes2 serve` when it is slow

## Decision (2026-12-22)

Deferred. Pick it up when a large-library user reports slow CLI reads, starting with the measurement.

## Problem

Each direct CLI read runs a stat-based incremental sync first. On a 24,504-entry library, `fes status` stalled for several seconds. A running `fes2 serve` avoids this, and the CLI already finds a registered daemon's socket from the current directory (`daemon_registry.rs`, `discover_matching_socket`). But a user with a large library has no sign that the daemon would help.

## Proposal

- First measure: cold and warm `fes status` and `fes query` on a library of about 25k entries, with time split between the stat walk, the reindex and the query.
- If sync time passes a threshold (for example 500 ms) and no daemon serves the library, print a one-line text-mode hint suggesting `fes2 serve`. JSON output stays unchanged.
- Fix any cost the measurement finds in the stat walk itself before relying on the hint.

## Acceptance Criteria

- The measurements are recorded on this ticket.
- A slow sync without a daemon prints the hint once per invocation in text mode; a fast sync, a daemon-routed call or JSON output prints nothing.
