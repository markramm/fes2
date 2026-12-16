---
id: m4-research-pipeline-status-ui
title: "M4: External research and editorial pipeline status UI over the fes2 API"
type: backlog_item
summary: "Build an external status UI over the fes2 HTTP/SSE API tracking research/editorial queue stages, reviews, asks, retest-due items, epistemics, and throughput."
effort: M
kind: feature
milestone: M4
priority: medium
rank: 23
status: proposed
touches:
  - fes2-surfaces
  - fes2-engine
tracks:
  - adr-0008
  - adr-0009
  - adr-0010
tags:
  - m4
  - ui
  - research
  - pipeline
  - external-app
---

# M4: External research and editorial pipeline status UI over the `fes2` API

## Goal

Provide an external web status dashboard over the versioned `fes2` HTTP/SSE API (`[[m4-api-versioning-and-cli-version-management]]`) and collection authorization (`[[authz-collection-acls-scoped-tokens-and-retention]]`) for monitoring live research and editorial workflows at a glance.

## Scope

- **Live Pipeline Stage Board:** Real-time lane views (`queue board`, `queue ready`, `review-queue`, active leases, and SSE event stream updates).
- **Review, Asks, Parked & Retest Queues:** Dedicated views for human `asks`, `parked_awaiting` bottlenecks, `retest-due` expirations, and `oldest` queue age outliers.
- **Epistemic Health & Throughput:** Surface verified vs. `stale` vs. `compromised` vs. `contested` claim counts, open challenges, evidence coverage, and pipeline throughput (pairing naturally with `[[m4-prometheus-metrics-and-observability]]`).

## Acceptance Criteria

- Dashboard connects strictly via `fes serve` `/api/v2/*` + SSE with collection-scoped authz and reflects live queue transitions, asks, and epistemic verification updates in real time.
- End-to-end integration test or Playwright/HTTP harness verifies multi-KB pipeline status filtering without private/unauthorized collection leakage.
