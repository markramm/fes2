---
id: m4-http-ui-surface-batch-cors-sse-replay-and-schema
title: "M4.x: Web UI daemon ergonomics — HTTP RPC batch, loopback CORS, SSE Last-Event-ID replay, and JSON Schema contract"
type: backlog_item
summary: "Upgrade fes2 serve for browser SPAs and IDE plugins with POST /api/v2/rpc/batch, verified loopback CORS + OPTIONS preflight, SSE Last-Event-ID replay buffer, full discovery, and /api/v2/schema.json."
kind: feature
status: proposed
milestone: M4
priority: medium
effort: M
rank: 0
subtask_of: m4-editor-lsp-and-polish
tracks:
  - adr-0003
  - adr-0005
  - adr-0009
touches:
  - fes2-model
  - fes2-surfaces
tags:
  - m4
  - daemon
  - http
  - sse
  - ui
  - dx
---

# M4.x: Web UI daemon ergonomics — HTTP RPC batch, loopback CORS, SSE `Last-Event-ID` replay, and JSON Schema contract

## Goal

Make `fes2 serve` ergonomic for browser SPAs, local desktop shells, and IDE plugins without requiring custom BFF shims or hand-maintained client types.

## Scope

- **HTTP batch RPC (`POST /api/v2/rpc/batch`):**
  - Execute an ordered JSON array of `Request` objects in a single HTTP request (matching `fes batch` semantics) and return an ordered array of `RpcEnvelope` results.
- **Verified loopback CORS + `OPTIONS` preflight:**
  - Respond to `OPTIONS` preflight requests and emit `Access-Control-Allow-Origin` and `Access-Control-Allow-Credentials: true` strictly for validated loopback origins (`127.0.0.1`, `localhost`, `[::1]`) while keeping DNS-rebinding protections intact.
- **SSE `Last-Event-ID` replay:**
  - Attach monotonic `id:` fields to `/api/v2/events` frames and maintain a bounded in-memory ring buffer so reconnecting `EventSource` clients passing `Last-Event-ID` receive missed events cleanly.
- **Complete discovery & `/api/v2/schema.json`:**
  - Keep `GET /api/v2` `rpc_ops` discovery aligned with every `Request` variant (including `section`, `neighbors`, `queue_pulse`, `meta_resolve`, `move`, `delete`).
  - Expose `/api/v2/schema.json` generated from `fes2-model` (`Request`, `Outcome`, `FesError`) so TypeScript, Python, and IDE clients can generate typed bindings directly.

## Acceptance Criteria

- HTTP integration tests verify `POST /api/v2/rpc/batch`, loopback CORS allow vs. non-loopback origin rejection, SSE `Last-Event-ID` replay across disconnects, complete `GET /api/v2` operation discovery, and valid JSON Schema output at `/api/v2/schema.json`.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
