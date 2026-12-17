---
id: m3-queue-cross-kb-blocker-sync-and-ask-extra-fields
title: "M3.x: Preserve extra custom ask object fields in queue asks JSON"
type: backlog_item
effort: S
kind: feature
milestone: M3
priority: low
rank: 30
status: proposed
tags:
  - m3
  - queue
---

# M3.x: Sync cross-KB blockers on single-KB queue commands and preserve ask metadata

## Goal

Ensure remaining single-KB queue commands (`-k <kb>` on `ready`, `check-ready`, `pull-next`, `board`; `retest-due` and `oldest` already sync cross-KB blockers) also sync referenced cross-KB blocker/dependency KBs so cross-KB blocker status is never stale, preserve extra `ask` object fields (such as `question` or `context`) in `queue asks --format json`, and render a `[parked]` badge in `queue board`.

## Acceptance Criteria

- Out-of-band updates to remote blocker KBs are visible immediately to `fes queue ready -k <kb>` and `check-ready`.
- `fes queue asks --format json` retains extra custom `ask` keys alongside `for` and `kind`.
- `fes queue board` labels parked items with `[parked]`.
