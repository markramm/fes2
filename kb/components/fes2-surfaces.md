---
id: fes2-surfaces
title: "fes2-surfaces: the CLI, daemon, MCP server and output rendering that people and agents use"
type: component
summary: "Turns CLI arguments, HTTP requests and MCP tool calls into engine requests and renders the outcomes; it never opens the index itself."
kind: crate
repo_path: "crates/fes2-surfaces"
owner: core
implements:
  - adr-0003
  - adr-0005
  - adr-0006
  - adr-0009
  - adr-0007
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

Everything a person or an agent touches: the `fes` and `fes2` binaries, the `fes serve` daemon with its HTTP server and Unix socket, the MCP server, output rendering, and agent setup. Each surface turns its input into a `Request`, hands it to `fes2-engine`, and renders the `Outcome` that comes back. The crate depends on `fes2-model` and `fes2-engine` and has no SQLite dependency, so it never opens the index itself. A few commands touch files on their own: `fes adopt` scans a folder, `fes edit` reads the file back after the editor closes, `fes meta merge-driver` merges ledger files for git, the asset routes serve non-entry files, and the setup commands write agent configuration.

## What it promises

- The CLI, the HTTP RPC endpoint and the MCP tools all build the same `Request` type and get the same `Outcome` type back. See [[adr-0003]] for the MCP tool set and [[adr-0009]] for the daemon.
- An error is the same `FesError` on every surface, with the same code. The CLI exit code is derived from that code. MCP rewrites only the message and suggestion, so that they name MCP tools and parameters instead of CLI flags.
- `--format json` prints the outcome as serialised. The only adjustments are the ones the request asked for, such as leaving out entry `fields`.
- Text and Markdown output escapes terminal control characters in KB content. JSON, JSONL and YAML output is not altered.
- The CLI sends a request to a running daemon when it finds one, and otherwise runs it in-process. A write that was sent but not answered is not run again locally.
- The daemon accepts only loopback `Host` headers and allowed origins, and requires a bearer token or a session minted from it.
- Over HTTP a move, a delete, or a body or section replacement must supply `expect_hash`, and `force` is refused.
- `fes mcp --read-only` advertises only the read tools and refuses the write tools.

## Layout

All paths are under `crates/fes2-surfaces/src/`.

- `lib.rs`: `run_cli`, which parses arguments, picks the output format and dispatches.
- `bin/`: the `fes` and `fes2` binaries, which both call `run_cli`.
- `cli/`: argument definitions (`*_args.rs`), their conversion to requests (`*convert.rs`), and the commands that run outside the engine, such as `status`, `pulse`, `demo`, `adopt`, `edit`, completions and help.
- `daemon/`: `fes serve`. Authentication, the Unix socket, event broadcast and replay, file watching, connection limits, and the registry of running daemons.
- `daemon/http/`: the HTTP side. Request parsing, origin checks, RPC, the event stream, asset routes, route discovery and the inspector page.
- `mcp/`: the MCP server over stdio or HTTP. Tool schemas, argument validation, request builders and response summaries.
- `render/`: text, Markdown, JSON, JSONL and agent-format output for every outcome, and terminal escaping.
- `setup/`: `fes skill install` and `fes mcp-setup`.
- `proviso_common.rs`: reads a Proviso JSON payload from a file or stdin.

## Where to start reading

Paths are again under `crates/fes2-surfaces/src/`.

1. `lib.rs`: follow `run_cli_from` from argument parsing to an exit code.
2. `cli/convert.rs`: `into_engine_request` shows how each subcommand becomes a `Request`.
3. `render/mod.rs`: how an `Outcome` becomes output in each format.
4. `daemon/mod.rs`, then `mcp/mod.rs`: the same request path behind the daemon and behind MCP.
