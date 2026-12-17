---
id: m3-hallway-chaos-daemon-rpc-meta-text-and-batch
title: "Hallway & Chaos Fix 3 (Surfaces/Daemon): show meta IDs in text, fix /api/v2/rpc unit params & discovery, reject duplicate Authorization, and polish batch/config/help"
type: backlog_item
summary: "Expose m-... IDs and status in meta text output, accept empty params on unit-variant HTTP RPC ops, auto-list all rpc_ops in GET /api/v2, reject duplicate Authorization headers, fix missing FES2_CONFIG fallback, unify batch error envelopes, and add kb.yaml v2 reference."
kind: bug
priority: high
rank: 21
status: accepted
tags:
  - m3
  - daemon
  - cli
  - hallway
  - chaos
---

# Hallway & Chaos Fix 3 (Surfaces/Daemon): show meta IDs in text, fix /api/v2/rpc unit params & discovery, reject duplicate Authorization, and polish batch/config/help

## Scope
Fixes High & Medium surface, HTTP daemon, and discoverability bugs discovered in Chaos (`c3`) and Zero-Coaching Hallway Testing (`H1`, `H3`, `H4`):

1. **[High] `meta list` / `meta challenge` text output omits `m-...` IDs:** Print record `id` (`m-...`), verdict, and `[OPEN]`/`[RESOLVED]` state in text mode so TTY users can run `meta resolve --challenge m-...` and `meta verify --supersedes m-...`.
2. **[High] `POST /api/v2/rpc` rejects `{"op":"health","params":{}}` + incomplete `GET /api/v2` `rpc_ops`:** Accept optional/empty `"params": {}` on unit-variant ops like `health`, and derive the complete `rpc_ops` list in `GET /api/v2` directly from all supported `Request` ops (`get_many`, `section`, `move`, `delete`, `meta_resolve`, `neighbors`, etc.).
3. **[Medium] Duplicate `Authorization` headers accepted (last-header-wins):** Reject duplicate `Authorization` headers in `daemon_http.rs` with `400 Bad Request` (matching duplicate `Origin` / `Content-Length`).
4. **[Medium] Missing `$FES2_CONFIG` fallback & `fes batch` envelope & CLI help polish:**
   - When `FES2_CONFIG` points to a non-existent file alongside a local `.fes2-library.toml` / `kb.yaml`, treat user config as empty instead of returning misleading `KB_NOT_FOUND`.
   - Emit consistent `{"ok": false, "step": <n>, "error": {...}}` on malformed JSON lines in `fes batch` and document the envelope in `fes batch --help`.
   - Summarize provenance/tier rules in `fes meta verify --help` without relying on internal `ADR-0008`, group global flags under a `Global Options` clap heading, and add `docs/kb-yaml-reference.md`.

## Acceptance Criteria
- `fes meta list --format text` and `fes meta challenge --format text` print `m-...` IDs, verdicts, and `[OPEN]`/`[RESOLVED]` state.
- `POST /api/v2/rpc` accepts both `{"op":"health"}` and `{"op":"health","params":{}}` with `200 OK`; `GET /api/v2` lists every supported RPC op.
- Duplicate `Authorization` headers return HTTP `400 Bad Request`.
- Missing `FES2_CONFIG` falls back cleanly to empty user config when local KB/library exists; `fes batch` malformed lines include `"ok": false` and `"step"`.
- `docs/kb-yaml-reference.md` documents the full `kb.yaml` v2 grammar and passes link/hygiene checks; regression tests pass and `check-code-health` stays green.
