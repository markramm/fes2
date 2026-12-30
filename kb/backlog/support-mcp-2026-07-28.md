---
id: support-mcp-2026-07-28
title: "Support MCP 2026-07-28, which has no initialize"
type: backlog_item
summary: The current MCP revision replaces initialize with per-request metadata and server/discover.
effort: M
kind: feature
priority: medium
rank: 0
status: proposed
touches:
  - fes2-surfaces
---

# Support MCP 2026-07-28, which has no initialize

## Problem

Found while doing [[finish-the-mcp-http-transport]]. The current MCP revision, `2026-07-28`, drops the `initialize` handshake: each request carries its version in `_meta` and in HTTP headers, and servers must answer `server/discover`. FeS2 supports the versions up to `2025-11-25`. A client that speaks both kinds falls back to `initialize`; a client that speaks only the new one cannot use FeS2.

## Wanted

Both kinds of client work on the same `fes2 mcp` process and the same `/mcp` path.

## Acceptance Criteria

- Tests over stdio and HTTP: `server/discover` lists the supported versions; a request with `2026-07-28` metadata is answered without `initialize`; an unknown version gets `UnsupportedProtocolVersionError` (`-32022`).
- HTTP checks the headers that revision requires against the body.
- Clients that use `initialize` keep working.
