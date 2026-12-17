---
id: m4-api-ui-readiness-and-public-launch
title: "M4: API/UI Readiness, Quality Gates & Public Launch"
type: backlog_item
summary: "Engine API/daemon ergonomics, body-only CAS, asset routes, stale-diff/Proviso RPC parity, API/CLI versioning, help overhaul, single-source bounds, executable docs, CI pins, and public README."
effort: L
kind: milestone
milestone: M4
priority: high
rank: 16
status: planned
tracks:
  - adr-0003
  - adr-0006
  - adr-0009
tags:
  - m4
  - milestone
  - launch
---

# M4: API/UI Readiness, Quality Gates & Public Launch

## Goal

Deliver the headless API/daemon ergonomics, quality gates, versioning policy, and public documentation required for external web/desktop UIs and public open-source launch.

## Acceptance Criteria

- All M4 API/UI enabler items (HTTP batch/CORS/SSE replay/Unix push stream, `PatchOp::ReplaceBody` + disjoint CAS, static asset routes, `meta.stale_diff`) and public launch quality items (API/CLI versioning, `--help` overhaul, single-source bounds, executable docs, protected pins, README/contributor/agent guides) are complete and green.
