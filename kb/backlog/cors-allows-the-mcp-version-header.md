---
id: cors-allows-the-mcp-version-header
title: Browser MCP clients can send MCP-Protocol-Version across origins
type: backlog_item
summary: The CORS preflight answer does not list the header that MCP requires.
effort: XS
kind: bug
priority: low
rank: 0
status: proposed
touches:
  - fes2-surfaces
---

# Browser MCP clients can send MCP-Protocol-Version across origins

## Problem

Found while doing [[finish-the-mcp-http-transport]]. MCP over HTTP requires clients to send an `MCP-Protocol-Version` header after `initialize`. The daemon's `OPTIONS` answer does not list it in `Access-Control-Allow-Headers`, so a browser blocks those requests from an origin allowed with `--allow-origin`. Clients outside a browser are not affected.

## Acceptance Criteria

- Test: the preflight answer for an allowed origin lists `MCP-Protocol-Version`.
- `docs/json-contracts.md` and the two tests that pin the exact header list (`http_ui_surface.rs`, `serve_ui_inspector.rs`) are updated.
