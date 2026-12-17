---
id: m4-http-ui-surface-batch-cors-sse-replay-and-schema
title: "M4.x: Web UI daemon ergonomics — HTTP RPC batch, loopback CORS, SSE Last-Event-ID replay, and JSON Schema contract"
type: backlog_item
summary: "Upgrade fes2 serve for browser SPAs and IDE plugins with POST /api/v2/rpc/batch, verified loopback CORS + OPTIONS preflight, SSE Last-Event-ID replay buffer, full discovery, and /api/v2/schema.json."
kind: feature
status: accepted
milestone: M4
priority: high
effort: M
rank: 1
subtask_of: m4-api-ui-readiness-and-public-launch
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
blocked_by:
  - m3-daemon-notify-watcher-and-concurrent-wal-readers
---

# M4.x: Web UI daemon ergonomics — HTTP RPC batch, loopback CORS, SSE `Last-Event-ID` replay, and JSON Schema contract

## Goal

Make `fes2 serve` ergonomic for browser SPAs, local desktop shells, and IDE plugins without requiring custom BFF shims or hand-maintained client types.

## Scope

- **HTTP batch RPC (`POST /api/v2/rpc/batch`):**
  - Execute an ordered JSON array of `Request` objects in a single HTTP request (matching `fes batch` semantics) and return an ordered array of `RpcEnvelope` results.
- **Verified loopback CORS + `OPTIONS` preflight & session ergonomics:**
  - Expose CLI `--allow-origin` on `fes serve`, respond to `OPTIONS` preflight requests before auth, and emit `Access-Control-Allow-Origin` and `Access-Control-Allow-Credentials: true` strictly for validated loopback / explicitly allowed origins while keeping DNS-rebinding protections intact.
  - Add `GET /api/v2/whoami` and `POST /auth/logout` for clean browser session lifecycle management.
- **SSE `Last-Event-ID` replay & enriched event envelope:**
  - Attach monotonic `id:` fields and `: ping` keepalives to `/api/v2/events` frames, emit normalized `{seq, ts, op, kb, id, actor, changed_layers}` payloads, and maintain a bounded in-memory ring buffer so reconnecting `EventSource` clients passing `Last-Event-ID` receive missed events cleanly.
- **Persistent multiplexed Unix-socket RPC + push stream (`daemon_unix.rs`) — *Deferred to Phase 3B (`Ochre` / `Fes2Kit`)*:**
  - Keep the existing one-shot `RpcWireRequest` Unix-socket handler unchanged in Wave E; persistent multiplexed NDJSON connections and `Subscribe` push event streams move to Phase 3B so they ship alongside `Fes2Kit`.
- **Complete discovery & `/api/v2/schema.json`:**
  - Keep `GET /api/v2` `rpc_ops` discovery aligned with every `Request` variant (including `get_many`, `section`, `neighbors`, `queue_pulse`, `meta_resolve`, `move`, `delete`).
  - Expose `/api/v2/schema.json` generated from `fes2-model` (`Request`, `Outcome`, `FesError`) so TypeScript, Swift, Python, and IDE clients can generate typed bindings directly, validating real serialized `Request`/`Outcome` payloads against the emitted schema in tests while keeping `schemars` derives within the ADR-0006 600-line ceiling.

## Acceptance Criteria

- HTTP integration tests verify `POST /api/v2/rpc/batch`, loopback CORS allow vs. non-loopback origin rejection, SSE `Last-Event-ID` replay across disconnects, complete `GET /api/v2` operation discovery, and `/api/v2/schema.json` validation against real serialized `Request`/`Outcome` payloads (while keeping touched `.rs` files `< 600` LOC).
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
