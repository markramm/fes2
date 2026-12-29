---
id: finish-the-mcp-http-transport
title: "Finish MCP over HTTP: GET 405, chunked bodies, batch replies, protocol version"
type: backlog_item
summary: "Streamable HTTP gaps from the 2026-12-26 hardening review, still open."
effort: S
kind: bug
priority: medium
rank: 11
status: accepted
touches:
  - fes2-surfaces
tags:
  - hardening
  - mcp
  - http
---

# Finish MCP over HTTP: GET 405, chunked bodies, batch replies, protocol version

## Problem

From `notes/hardening-review-2026-12-26.md` item 8, still true on `main` (2026-12-28): MCP over HTTP is incomplete against the Streamable HTTP transport the docs name.

- `GET /mcp` returns 404; the transport expects 405 when the server offers no `GET` stream.
- Chunked request bodies are not read ("Parse error: EOF").
- A JSON-RPC batch gets 202 with an empty body over HTTP, and silence over stdio, so the caller waits forever.
- `initialize` always answers protocol `2024-11-05`, which predates that transport.

## Acceptance Criteria

- Tests for each point: `GET /mcp` → 405 with `Allow: POST`; a chunked POST is answered; a batch gets either an array of answers or a clear JSON-RPC error, over HTTP and stdio; `initialize` negotiates a protocol version that includes Streamable HTTP when the client asks for it.
- Check against the MCP specification; note the version in `docs/agent-integrations.md`.
- fmt, clippy, `cargo test --workspace` green.

## Notes

Code: `crates/fes2/src/daemon/http/mod.rs` (`("POST", "/mcp")`), `crates/fes2/src/mcp/`.
