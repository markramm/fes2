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

Top of the crate DAG (`depends_on: [fes2-model, fes2-engine]` **only**—physically isolated from `rusqlite` and `fes2-patch` by Cargo).

## Public Seam & Binaries

- **Binaries (`fes2` and `fes`):** Both `[[bin]]` targets invoke `fes2_surfaces::run_cli()`, rendering JSON/JSONL/ids/YAML/human-text outcomes and mapping `Outcome` / `FesError` exhaustively (no `_ =>` wildcard) to exit codes `0`/`1`/`2`/`3`/`4`. In Milestone 2 (`[[adr-0009]]`), routes automatically through a running local daemon (with direct WAL fallback when stopped) or connects remotely via `FES2_URL`.
- **Service Daemon REST + SSE (`serve`, M2, `daemon.rs`, `daemon_http.rs`, `daemon_limits.rs`):** Long-running daemon on laptop loopback/Unix socket or trusted server enforcing loopback `Host` & exact bound `Origin` checks (blocking cross-port localhost CSRF unless explicitly allowlisted via `DaemonHandle::allow_origin`), `Content-Type: application/json` enforcement on `POST /api/v2/rpc` and `POST /mcp`, `0600` bearer token / `DaemonHandle::issue_token` server-bound `Principal` derivation (ignoring caller-supplied `X-Fes2-Actor` and `wire.principal` under policy auth), `POST /auth/session` ephemeral TTL-bounded `HttpOnly; SameSite=Strict` session cookies (disabling `GET /auth/session` and `?token=` URL minting and never exposing the static master token as a cookie), private `0700` staging-dir + `0600` atomic `rename` Unix socket publishing without a world-accessible TOCTOU window, blocking `set_nonblocking(false)` accepted streams with fallible `thread::Builder::spawn`, bounded concurrent connection (`DEFAULT_MAX_CONCURRENT_CONNECTIONS = 64`) and clamped SSE subscriber (`DEFAULT_MAX_SSE_SUBSCRIBERS = 32`, with RAII `Drop` subscriber cleanup and 15s `: keepalive` heartbeats) permits returning `503 Service Unavailable` (`Retry-After: 1`, `{"error": ...}`) on HTTP saturation and retryable `RpcEnvelope` `IO_ERROR` on Unix socket saturation, lightweight `discover_library_roots`-backed `cwd_belongs_to_library` checks avoiding repeated `kb.yaml` parsing, Streamable HTTP `/mcp`, and `notify` filesystem watching.
- **Static 15-Tool MCP (`mcp`, M2):** 7 read-only tools (`readOnlyHint: true`) + 8 state/lease-mutating tools (`readOnlyHint: false`), stdio and Streamable HTTP `/mcp` transports, `isError: true` on all `FesError`s, unknown write-arg rejection (`did_you_mean`), plus `skill install` (generating FeS2-native skills with zero legacy Python references in `setup_skill.rs`) and `mcp-setup` (supporting `--command <BIN>` and `--no-cwd` for `$FES2_CONFIG` / `FES2_LIBRARY`-driven discovery).
- **M3.1, M3.2 & Migration Hygiene CLI/Schema Additions (`cli_args.rs`, `cli_meta_args.rs`, `cli_query_args.rs`, `cli_query_convert.rs`, `render_schema.rs`):** Adds `fes init --template editorial` (`CliTemplate::Editorial` -> `InitTemplate::Editorial`), `fes migrate --pin-ids`, `--normalize-types`, and `--type-map <FILE>` (`MigrateArgs.pin_ids`, `MigrateArgs.normalize_types`, `MigrateArgs.type_map` with `pin_ids=true` / `ids_pinned` / `ids_preserved` / `types_normalized` text & JSON output), `CliMetaKind::{PassLog, Absorption}` (`--kind pass-log` and `--kind absorption`) for `fes meta log` / `fes meta list` parity, `duplicate_dedupe_key` in `fes lint --rule` help/validation, and `render_schema_text` (`render_type_summary`) rendering nested `Object{...}` / `List[Object{...}]` shapes, `state_requirements` (`(non-empty)`, `(present)`, message, and `[any: k=v]`), and `unique_while_open` (with effective `settled` states) alongside JSON/MCP `SchemaOutcome` projections.
- **M3.3 Orient & Cold-Copy Parity (`cli_args.rs`, `cli_convert.rs`, `render.rs`, `mcp_schemas.rs`, `mcp_tools.rs`, `mcp_summary.rs`, `daemon_http.rs`):** Adds `--cold-copy` on `fes orient` (`OrientArgs.cold_copy`), `cold_copy` on MCP `kb_orient`, and `cold_copy: false` in `/api/v2` `orient` RPC discovery. In cold-copy mode, `render_orient_text` and `summarize_orient` emit prose body only (plus truncation notice when `body_truncated`), while JSON/RPC responses carry `cold_copy: true` with stripped `fields`, `meta_tail`, `epistemic`, and `sections`. Standard `render_orient_text` also renders `file` section `snippet` text and `omitted older: <kind>=<count>` `meta_tail` lines.
- **M3.4 Queue Workflow Surface Parity (`cli_queue_args.rs`, `cli_queue_actions.rs`, `render_queue.rs`, `mcp_schemas.rs`, `mcp_tools.rs`, `mcp_write_schemas.rs`, `mcp_write_tools.rs`, `mcp_summary.rs`, `daemon_http.rs`, `daemon_events.rs`):**
  - **CLI (`fes queue` & `fes orient`):** Adds `check-ready`, `review-queue`, `oldest`, `retest-due` (`--undated`), `asks` (`--for`, `--kind`), `claim` (`--durable`), `release` (`--force`), `transition` (`--worker`, `--force`), `pull-next` (`--worker`, `--run-id`, `--ttl`, `--durable`), `submit` (`--worker`, `--force`, `--note`, `--reason`, `--expect-hash`), `review` (`--approve` / `--request-changes`, `--reviewer`, `--reason`, `--expect-hash`), `park` (`--awaiting`, `--retest-after`, `--worker`, `--force`, `--expect-hash`), `absorb` (`--worker`, `--note`), and `orient --durable` (paired with `--claim`) across `text`, `json`, `jsonl`, and `ids` renderers.
  - **MCP (15 tools unchanged):** Expands `queue_inspect` (`check_ready`, `review_queue`, `oldest`, `retest_due`, `asks`, plus `id`, `undated`, `for`, `kind`), `queue_act` (`pull_next`, `submit`, `review`, `park`, `absorb`, plus `durable`, `force`, `note`, `verdict`, `reviewer`, `awaiting`, `retest_after`), and `kb_orient` (`claim_durable`) with concise `mcp_summary.rs` summaries.
  - **Daemon RPC & SSE:** Advertises `queue_check_ready`, `queue_review_queue`, `queue_oldest`, `queue_retest_due`, `queue_asks`, `queue_pull_next`, `queue_submit`, `queue_review`, `queue_park`, and `queue_absorb` in `/api/v2` discovery and `/api/v2/rpc`; `daemon_events::event_for_request` emits `lease.changed` for `QueuePullNext` (when claimed), `QueueSubmit`, and `QueueReview`, `entry.patched` for `QueuePark`, and `meta.appended` for `QueueAbsorb`.
- **M3.5 Registry CLI & Daily UX Ergonomics (`cli_args.rs`, `cli_query_args.rs`, `cli_query_convert.rs`, `cli_registry.rs`, `render_markdown.rs`):**
  - **Operator Registry & Trust (`cli_registry.rs`):** Adds `fes kb list [--library]`, `fes kb add <name> <path> [--library]`, `fes kb remove <name> [--library]`, `fes kb discover <root> [--library]`, `fes kb import-v1 <path> [--library] [--dry-run] [--skip-missing]` (supporting `text`, `json`, `jsonl`, `ids`, `yaml`, and `markdown` outputs), and `fes library trust [path]` over `fes2_engine` registry functions.
  - **Daily Query & Write Shortcuts (`cli_query_args.rs`, `cli_query_convert.rs`):** Adds `fes tags` (`group_by: "tags"`), `fes timeline [RANGE]` (`YYYY`, `YYYY-MM` leap-aware month bounds, `START..END`, `START..`, `..END`, defaulting to `date:asc` and projecting `date`), `fes link <SRC> <REL> <DST>` (idempotent `PatchOp::Append` wrapper with `--dry-run` / `--expect-hash`), and `--sort mtime|updated` (`-mtime`, `mtime:asc`, etc.).
  - **Markdown Output (`OutputFormat::Markdown`, `render_markdown.rs`):** Supports `--format markdown` (and `FES2_FORMAT=markdown|md`) across query, tags, timeline, entry, orient, neighbors, meta, lint, schema, health, queue board/ready, and registry outcomes with pipe-escaped Markdown tables.
- **Stdio LSP (`lsp`, M4):** Completion, hover with staleness badges, go-to-definition, and live `kb.yaml` / link diagnostics for VS Code, Zed, and Neovim.

## Dotted Query & Aggregation Parity (CLI, MCP, HTTP RPC)

- **Unified `WhereClause` & Aggregation Surface (`[[adr-0007]]` §4):** CLI (`cli_query_args.rs`, `cli_query_convert.rs`), MCP `kb_query` (`mcp_schemas.rs`, `mcp_tools.rs`), and HTTP `/api/v2/rpc` `query` (`daemon_http.rs`) share identical `WhereClause` semantics (string expressions, `{target, op, value}` objects with snake_case or symbolic `op`, and legacy pairs), dotted `--sort`, and `--group-by` protocol facets.
- **Aggregation Rendering (`render.rs`, `mcp_summary.rs`):** Emits full `QueryOutcome.aggregations` JSON envelopes and human-text `agg[<unit>:<kind>]: sum=... avg=... min=... max=... (n=..., entries=...)` summary lines in `fes query --format text` and MCP tool summaries.

## Unreadable-KB Warnings & `--from-index` Surface Parity (`lib.rs`, `cli_args.rs`, `render*.rs`, `mcp_*.rs`)

- **Rolled-Up Stderr Warnings & JSON Diagnostics (`lib.rs`, `render.rs`, `render_orient.rs`, `render_schema.rs`):** In `Text` and `Markdown` formats, `run_cli_from` emits at most one rolled-up summary line on stderr (`format_unreadable_kbs_warning`) when `Outcome::unreadable_kbs()` is non-empty, while `Json` / `Jsonl` keep stderr clean and return structured `unreadable_kbs` arrays.
- **Cross-KB Link Qualification & Lint Triage Surfaces (`cli_args.rs`, `cli_query_args.rs`, `cli_convert.rs`, `cli_query_convert.rs`, `render_schema.rs`, `render_markdown.rs`, `mcp_schemas.rs`, `mcp_tools.rs`, `mcp_summary.rs`, `daemon_http.rs`):** Adds `fes migrate --qualify-cross-kb-links` (rendering `links_qualified`, `links_ambiguous_skipped`, `links_missing_skipped`, and `qualified_links` in text/JSON/markdown/MCP) and `fes lint --summary` / MCP `kb_lint.summary` / HTTP `/api/v2` `lint.summary` (rendering `broken_links` classification tags/hints and pre-limit `per_kb` rollups cleanly while preserving the 15-tool MCP contract).
- **CLI & MCP `--from-index` Fallback (`cli_args.rs`, `cli_convert.rs`, `mcp_schemas.rs`, `mcp_tools.rs`, `mcp_summary.rs`):** Adds `--from-index` to `fes get` (single, multi-ID, and `-` stdin batches) and `fes orient`, and `from_index` to MCP `kb_get` (including `ids` batch) and `kb_orient` (15 static tools unchanged). Marks cached outputs with `[from_index]` / `source: index (cached)` (`Text`), `Source: \`index\`` (`Markdown`), and `from_index: true` (`JSON` / MCP `structuredContent`), while preserving `--cold-copy` prose-only output.
- **M3.6 Semantic/Hybrid Search & Embedding Sync Parity (`cli_args.rs`, `cli_query_args.rs`, `cli_query_convert.rs`, `cli_convert.rs`, `daemon_http.rs`, `mcp_schemas.rs`, `mcp_tools.rs`, `mcp_summary.rs`, `render*.rs`):** Exposes `fes query --mode lexical|semantic|hybrid` and `--rerank`, `fes sync --embed [-k <kb>]`, `/api/v2` discovery & `/api/v2/rpc` params for `query` (`mode`, `rerank`) and `sync` (`embed`), `not_searched` + snippet + embedding-stat rendering across `text`/`json`/`markdown` formats, and MCP `kb_query` (`mode`, `rerank`) while strictly preserving the static 15-tool ADR-0003 MCP contract; honors `FES2_EMBEDDER=hash` for offline deterministic backends and compiles with `semantic` default feature (`--no-default-features` yields a lean lexical-only build refusing semantic/rerank/embed with `INVALID_ARGUMENT`).
- **Delete Meta Preservation Flag (`cli_args.rs`, `cli_convert.rs`, `mcp_write_schemas.rs`, `mcp_write_tools.rs`):** Exposes `--purge-meta` on `fes delete` and optional `purge_meta` boolean on MCP `kb_delete` (preserving strictly 15 static MCP tools), retaining `.kb/meta/` deletion tombstones by default.
