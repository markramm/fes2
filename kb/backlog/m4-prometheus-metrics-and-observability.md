---
id: m4-prometheus-metrics-and-observability
title: "M4: Prometheus /metrics scraping endpoint and daemon observability"
type: backlog_item
summary: "Expose a Prometheus-format /metrics endpoint on fes serve covering RPC/MCP/SSE latency, index syncs, queue depth, leases, lint gauges, and authz denials."
effort: S
kind: feature
milestone: M5
priority: medium
rank: 7
status: deferred
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0009
  - adr-0010
tags:
  - m4
  - metrics
  - observability
  - daemon
subtask_of: m4-editor-lsp-and-polish
---

# M4: Prometheus `/metrics` scraping endpoint and daemon observability

## Goal

Give operators and external dashboards standard Prometheus-compatible telemetry from `fes serve` without coupling metrics collection to ad-hoc log scraping.

## Scope

- **Prometheus `/metrics` Endpoint (`fes2-surfaces`):** Expose OpenMetrics / Prometheus text exposition format on `fes serve` (guarded by config and optional bearer/network policy consistent with `[[adr-0010]]`).
- **Surface & Engine Instrumentation (`fes2-engine`, `fes2-surfaces`):**
  - Request totals and latency histograms partitioned by transport (`http`, `mcp`, `sse`), verb, and exit/error category.
  - SQLite index sync duration, indexed entry counts by KB/type, and incremental sync error counters.
  - Queue depth by state, active/expired lease gauges, and `lint` error/warning gauges.
  - Authorization denial counters (`authz_denied_total`) without leaking unauthorized collection names in high-cardinality labels.

## Acceptance Criteria

- `GET /metrics` returns valid Prometheus text exposition metrics reflecting live HTTP/MCP/SSE traffic, sync cycles, queue leases, and authz denials without blocking request hot paths.
- High-cardinality user input (entry IDs, raw query strings, rejected collection names) is excluded from metric labels by construction.
