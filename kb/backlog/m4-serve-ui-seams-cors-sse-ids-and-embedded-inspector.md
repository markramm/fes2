---
id: m4-serve-ui-seams-cors-sse-ids-and-embedded-inspector
title: "M4: Fix fes2 serve UI seams (CORS, unified errors, SSE changed IDs, dev cookies) and ship embedded GET / inspector"
type: backlog_item
summary: "Add X-Fes2-Token to CORS headers, unify /api/v2/assets error envelopes with FesError, percent-decode HTTP query params, emit changed_ids in fs.synced SSE, normalize lease.changed, fix localhost/127.0.0.1 cookie friction, and embed a lightweight read-only GET / web inspector."
effort: M
kind: feature
milestone: M4
priority: high
rank: 5
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-surfaces
  - fes2-engine
tracks:
  - adr-0003
  - adr-0010
tags:
  - m4
  - http
  - ui
  - sse
  - security
  - wave-c
---

# M4: Fix `fes2 serve` UI seams (CORS, unified errors, SSE changed IDs, dev cookies) and ship embedded `GET /` inspector

## Goal

Eliminate the concrete browser/SPA integration papercuts in `fes2 serve` and give humans an immediate zero-dependency visual inspector on `GET /`:

1. **HTTP & CORS contract cleanup (`daemon_http*.rs`, `daemon_auth.rs`):**
   - Add `X-Fes2-Token` to `Access-Control-Allow-Headers` (`daemon_http_cors.rs`) so SPAs sending the documented token header pass CORS preflight.
   - Unify `/api/v2/assets/*` error responses onto the canonical `FesError` envelope (`{"ok":false,"error":{"code":...,"message":...}}`) matching `/api/v2/rpc`.
   - Percent-decode HTTP query string keys/values cleanly in `daemon_http_wire.rs`.
   - Include active `library` name and mounted `kbs` summary in `GET /api/v2` discovery.
   - Support safe local dev origins (`localhost` <-> `127.0.0.1` guidance/cookie handling and explicit opt-in webview origins via `--allow-origin`) without weakening loopback CSRF or `Host` DNS-rebinding defenses.
2. **Surgical SSE events (`daemon_events.rs`, `daemon_watch.rs`):**
   - Enrich `fs.synced` SSE payloads with `changed_ids`, `removed_ids`, and `changed_paths` (filtered by caller `ReadScope`!) so live UIs surgically refresh edited entries instead of invalidating whole boards.
   - Normalize `lease.changed` event payload shape consistently across `queue_claim`, `queue_release`, `queue_review`, and `orient --claim`.
3. **Lightweight embedded `GET /` Web Inspector + `fes2 serve --open`:**
   - Serve a tiny, zero-dependency, CSP-hardened, read-only local HTML inspector at `GET /` (entry browser, search, queue board, lint & epistemic badges) behind the existing loopback session auth exchange, and print a clean TTY startup banner on `fes2 serve` (keeping `--json`/`--jsonl` machine-parseable).

## Acceptance Criteria

- CORS preflight allows `X-Fes2-Token`; `/api/v2/assets/*` errors match the canonical `FesError` JSON envelope; percent-encoded query strings decode accurately.
- `fs.synced` emits `ReadScope`-filtered `changed_ids`/`removed_ids` on external `.md` edits, and `lease.changed` uses one canonical schema.
- `GET /` serves the read-only embedded inspector over loopback with strict CSP and XSS-safe rendering, with zero weakening of existing `m3_security_daemon_*` / `wave_e_http_*` pins.
