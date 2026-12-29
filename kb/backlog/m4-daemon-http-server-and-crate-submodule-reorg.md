---
id: m4-daemon-http-server-and-crate-submodule-reorg
title: "M4: Replace hand-rolled HTTP/1.1 accept loop + global session Mutex, and group flat crates into submodules"
type: backlog_item
summary: "Replace the hand-rolled HTTP/1.1 parser, 15ms polling accept loop, and coarse global write Mutex<EngineSession> with proper HTTP/1.1 keep-alive/chunked framing and per-KB locking (crate submodule reorg has shipped)."
effort: L
kind: refactor
milestone: M5
priority: medium
rank: 28
status: deferred
subtask_of: m4-editor-lsp-and-polish
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0006
  - adr-0009
tags:
  - m4
  - daemon
  - architecture
  - refactor
  - neon-review
---

# M4: Replace hand-rolled HTTP/1.1 accept loop + global session `Mutex`, and group flat crates into submodules

## Decision (2026-12-22)

Deferred to M5. The daemon accepts only loopback connections, and reads no longer wait on writes.

## Status (checked 2026-12-21, main @ 927d761)

- **Shipped:**
  - Read-only requests run on a separate `EngineReadSession` (`SqliteReadPool`), so they no longer take the session mutex.
  - Crate submodule reorganization has shipped: `crates/fes2-engine/src/` and `crates/fes2/src/` are organized into topic submodules (`changes/`, `lint/`, `meta/`, `queue/`, `cli/`, `daemon/`, `mcp/`, `render/`, etc.).
- **Remaining (checked 2026-12-29):** writes to every KB still share one `Mutex<EngineSession>`; the accept loop still sleeps 15 ms between polls; responses still send `Connection: close`, with no keep-alive or chunked request bodies (chunked MCP bodies also noted in [[finish-the-mcp-http-transport]]).

## Goal

Address the two structural scalability and maintainability issues flagged by the Neon systems-architecture review:

1. **Daemon HTTP server & concurrency model:**
   - Replace the hand-rolled HTTP/1.1 request parser and `15ms` non-blocking polling accept loop in `fes2-surfaces` with event-driven I/O and proper HTTP/1.1 keep-alive + `Transfer-Encoding: chunked` support (evaluating `tiny_http` / `hyper` vs. minimal mio/epoll wake pipe so binary size and dependency footprint stay tight).
   - Replace the coarse global `Mutex<EngineSession>` that serializes every read RPC behind slow semantic/write operations with concurrent SQLite WAL readers plus per-KB write serialization so SSE streams, `query`, and `orient` stay responsive during writes or syncs.
2. **Coherent crate submodule organization:**
   - Group the flat 75+ source files in `crates/fes2-engine/src/` and `crates/fes2-surfaces/src/` into logical subdirectories (`ops/`, `sync/`, `meta/`, `queue/` in `fes2-engine`; `cli/`, `daemon/`, `mcp/`, `render/` in `fes2-surfaces`) so new contributors can navigate the workspace in seconds without altering any public APIs or ADR-0006 file-size limits.

## Acceptance Criteria

- Daemon supports HTTP/1.1 persistent connections and chunked request bodies without busy-polling (`0` wakeups/sec when idle).
- Concurrent read RPCs (`query`, `get`, `orient`) do not block behind an in-flight write or sync on a different KB.
- `crates/fes2-engine/src/` and `crates/fes2-surfaces/src/` are organized into clear topic submodules with every file `<= 600` lines and `scripts/check-code-health` green.
- All 11 socket-binding daemon integration suites and protected pins pass unchanged.
