---
id: fes2-surfaces
title: "fes2-surfaces: Thin CLI (fes2/fes), loopback REST+SSE, static 15-tool MCP, and LSP adapters"
type: component
summary: "Transport-only crate translating CLI args, loopback HTTP/SSE, MCP JSON-RPC, and LSP into Engine::execute calls with zero direct DB or file access."
kind: crate
repo_path: "crates/fes2-surfaces"
owner: core
implements:
  - adr-0003
  - adr-0005
  - adr-0006
depends_on:
  - fes2-model
  - fes2-engine
tags:
  - crate
  - cli
  - rest
  - mcp
  - lsp
---

# `fes2-surfaces`

Top of the crate DAG (`depends_on: [fes2-model, fes2-engine]` **only**—physically isolated from `rusqlite` and `fes2-patch` by Cargo).

## Public Seam & Binaries

- **Binaries (`fes2` and `fes`):** Both `[[bin]]` targets invoke `fes2_surfaces::cli::run()`, rendering JSON/YAML/human-text outcomes and mapping `Outcome` / `FesError` exhaustively (no `_ =>` wildcard) to exit codes `0`/`1`/`2`/`3`/`4`.
- **Loopback REST + SSE (`serve`, M2):** Enforces `127.0.0.1` `Host` & `Origin` checks, `0600` token + `HttpOnly; SameSite=Strict` cookie exchange for `EventSource` SSE, and `notify` filesystem watching.
- **Static 15-Tool MCP (`mcp`, M2):** 8 read-only tools (`readOnlyHint: true`) + 7 write tools (`readOnlyHint: false`), `isError: true` on all `FesError`s, unknown write-arg rejection (`did_you_mean`), plus `skill install` and `mcp-setup`.
- **Stdio LSP (`lsp`, M4):** Completion, hover with staleness badges, go-to-definition, and live `kb.yaml` / link diagnostics for VS Code, Zed, and Neovim.
