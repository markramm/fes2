# FeS2

**$\text{FeS}_2$ — Pyrite, distilled in Rust.** Headless, single-binary knowledge and work-queue engine for humans and AI agents (CLI `fes2` / `fes`, localhost REST+SSE, MCP, and LSP).

## Workspace Layout

This parent folder (`pyrite-rust/`) holds two independent Git repositories:

- **`fes2/`** *(this repo)* — Rust workspace source code, conformance tests, and bundled agent skills.
- **`../fes2-kb/`** — Project knowledge base (governing design principles, ADRs, prior-art research, and milestone backlog).

## Status

Pre-implementation design review. Read [`../fes2-kb/design.md`](../fes2-kb/design.md) and [`../fes2-kb/adrs/`](../fes2-kb/adrs/) before scaffolding crates or writing code.
