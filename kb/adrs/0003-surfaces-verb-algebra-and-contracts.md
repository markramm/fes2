---
id: adr-0003
adr_number: "0003"
title: "Headless surfaces, static tool schemas, role-profiled orient, library trust, and path-scoped Git commits"
type: adr
status: accepted
date: "2026-12-16"
deciders:
  - mark
related_adrs:
  - adr-0001
  - adr-0002
  - adr-0004
  - adr-0005
  - adr-0009
tags:
  - surfaces
  - cli
  - rest
  - mcp
  - lsp
  - contracts
  - security
---

# ADR-0003: Headless surfaces, static tool schemas, role-profiled `orient`, and safe Git commits

## Context

Production stacks connect to KBs through three live paths:
1. **Skill scripts & terminal commands** calling the CLI repeatedly in tight loops.
2. **Custom domain UIs & CLI agent queue watchers** querying REST and watching live SSE events.
3. **Interactive coding/research agents** calling MCP tools or bundled skills, and humans editing `.md` files in VS Code / Obsidian / Neovim.

A cold-read audit of the initial draft surfaced five surface-level hazards to prevent up front:
- Advancing `HEAD` via raw Git tree plumbing without updating `.git/index` leaves `.git/index` staging silent reverts in live checkouts (`H1`).
- Auto-indexing untrusted `.fes2-library.toml` paths escaping the directory enables arbitrary file indexing/overwrite (`H5`).
- Polymorphic read+write MCP tools break `readOnlyHint` annotations, while dynamically hiding/showing tools by `$PWD` destabilizes schemas and `--help` (`M1`).
- Browser `EventSource` SSE cannot send custom `X-Fes2-Token` headers, and localhost servers require `Host`/`Origin` DNS-rebinding defenses (`M5`).
- Empty search/queue results and idempotent no-op patches must never exit `1` (`L1`).

## Decision

### 1. Headless single-binary distribution (`fes2` + `fes` alias)

**FeS2** compiles to one static Rust distribution installing `fes2` (canonical name in MCP configs, scripts, and docs) and `fes` (3-key interactive CLI alias invoking the identical entrypoint):

- **CLI (`fes2` / `fes`):** Sub-5ms cold startup. JSON output when stdout is not a TTY (or `--format json|yaml|text`), human `text` on interactive terminals (`FES2_FORMAT` overrides). Deterministic exit codes:
  - `0` — `done` or `noop` (every requested effect succeeded, empty query/queue result returned cleanly, idempotent patch wrote zero bytes, or `lint` check passed)
  - `1` — `error` (domain refusal, failed `lint` check, or 0-succeeded error batch)
  - `2` — `usage_error` (bad CLI flag/syntax; still emits structured JSON when `--format json` or piped)
  - `3` — `partial` (some batch items succeeded and some failed)
  - `4` — `claim_lost` (atomic `orient --claim` or `queue claim` lost a race; emits zero task context on stdout)
- **Persistent Service Daemon (`fes2 serve`, Milestone 2; expanded in `[[adr-0009]]`):**
  - Serves as the shared long-running backend on a workstation (Unix socket / `127.0.0.1` loopback) or trusted team server (TLS / Tailscale + authenticated `Principal` context), while local CLI continues falling back cleanly to direct SQLite WAL when stopped and supports thin remote client mode (`FES2_URL`).
  - Uses wire-serializable `Request` + tagged RPC envelopes and exposes `/api/v2/*` REST, `/api/v2/events` SSE, and Streamable HTTP `/mcp` over the single `Engine::execute` chokepoint.
  - Enforces loopback `Host` (`127.0.0.1[:port]` / `localhost[:port]`) and exact bound `Origin` guards (`http://<bound-addr>`, plus optional explicit allowlist) against DNS-rebinding and cross-port localhost CSRF, plus `Content-Type: application/json` enforcement (`415`) on `POST /api/v2/rpc` and `POST /mcp`.
  - Protected by a `0600` local token (`$XDG_STATE_HOME/fes2/serve.token`): accepted via `Authorization: Bearer <tok>` / `X-Fes2-Token` for CLI/script callers, or exchanged via `POST /auth/session` (Bearer header or JSON body; `GET /auth/session` returns `405` and `?token=` query params return `400`) for a server-minted, TTL-bounded ephemeral `HttpOnly; SameSite=Strict` `fes2_session` cookie (never exposing the static master token as a cookie) so browser UIs can open standard `EventSource("/api/v2/events")` SSE streams without leaking tokens in URLs. Host-level operations (`init`, `migrate`, `feedback`) require local admin authorization and are rejected over HTTP RPC with `PERMISSION_DENIED`.
  - Runs an OS `notify` file watcher updating SQLite WAL within milliseconds of CLI or editor writes and pushing typed SSE events.
- **Static, Split Read/Write MCP Server (`fes2 mcp`, Milestone 2):**
  - Stdio and loopback-authenticated HTTP `/mcp` transports.
  - **Static 15-tool schema** (never mutating `tools/list` by `$PWD`; calling a `queue_*` tool on a KB without `claimable` returns `PROTOCOL_NOT_BOUND`), strictly separating read-only tools (`readOnlyHint: true`) from mutating tools (`readOnlyHint: false`, `destructiveHint` on `kb_delete`): ^mcp-static-15
    - *Read tools (8):* `kb_orient`, `kb_query`, `kb_get`, `kb_section`, `kb_neighbors`, `kb_meta_list`, `kb_lint`, `queue_inspect` (`board` / `ready` / `oldest` / `retest_due` / `claims`).
    - *Write tools (7):* `kb_create`, `kb_patch`, `kb_move`, `kb_delete`, `kb_meta_append` (logs, verifications, sweeps, comments), `queue_act` (`claim` / `heartbeat` / `release` / `transition` / `submit` / `review` / `absorb`, plus `orient_and_claim`), `kb_feedback` (agent usability friction capture, `[[adr-0005]]`).
  - Sets `isError: true` on all refusals, rejects unknown arguments on write tools (`did_you_mean`), and discloses `ignored_arguments` on read tools.
- **Onboarding & Editor Tooling:**
  - `fes2 init --template <software|research|task|empty> --path <dir> [--name <kb>]` (M1)
  - `fes2 skill install --target claude|codex|cursor|antigravity` & `fes2 mcp-setup [--project]` (M2)
  - `fes2 lsp` over stdio for VS Code / Zed / Neovim (M4).

### 2. Library discovery, `$XDG_CACHE_HOME` index default, and clone containment

- Operator config (`~/.config/fes2/config.toml` or `$FES2_CONFIG`) defines named libraries (`[libraries.prod]`, `[libraries.dev]`, `default_library = "prod"`) and `trusted_library_files = [...]`.
- Walking up from `$PWD` checks for `.fes2-library.toml`.
- **Containment rule (`H5`):** By default, SQLite index files live in `$XDG_CACHE_HOME/fes2/<library>-<path_hash8>.db` (`~/Library/Caches/fes2/...` on macOS)—never inside Git repositories or parent folders. A `.fes2-library.toml` file may only reference `[kbs.*].path` directories beneath its own containing folder **unless** that `.fes2-library.toml` path is listed in `trusted_library_files` in `~/.config/fes2/config.toml` (via `fes2 library trust`, modeled on `direnv allow`). Untrusted escaping paths fail closed with `UNTRUSTED_LIBRARY_PATH`.
- Every JSON response carries `"library": "<active-library>"`. Cross-KB IDs resolve by explicit `-k <kb>` or `<kb>:<id>`; bare `<id>` matching >1 readable KB refuses with `AMBIGUOUS_ENTRY_ID` and `candidate_kbs`.

### 3. Role-profiled `orient` contract

- `fes2 orient` (no profile) returns readable KBs, merged `TypeSpec`s, active protocols, folder `context` descriptions, `kb_authored` vs. `engine_guidance`, and operational contracts.
- `fes2 orient <profile> <id> [-k <kb>] [--budget W] [--claim WHO --ttl 45m]`:
  - Profile names map 1:1 to roles (`dev`, `reviewer`, `research-worker`, `reviser`, `fact-checker`—no redundant `--role` flag).
  - If `--claim` is passed, acquires the SQLite WAL lease first; on contention, exits `4` (`CLAIM_LOST`) with empty stdout.
  - Sections evaluate in declared order up to `cap_words` each under the total `budget_words` ceiling (later sections trim first when budget fills, recording exact omitted word counts and file paths in `left_out`).
  - `keep:` acts as a lenient field projection (fields absent on a target type are omitted without error). `meta_tail:` tails the last `N` `.kb/meta/` records per `kind`. `follow:` traverses 1- or 2-hop `relations` paths (`"touches -> implements"`), annotating transitive entries with `via`.
  - Reports exact 1-based frontmatter field line spans and body start line so workers editing long `.md` files jump straight to the target offset.

### 4. Safe path-scoped Git commit (`fes2 commit`, Milestone 2)

- Ordinary writes (`create`, `patch`, `move`, `delete`, `meta`, `queue`) **never** run Git commits automatically.
- `fes2 commit <ids-or-paths...> -m "<msg>" [-k <kb>]` (Milestone 2, out of M1 scope) resolves each entry ID to its current `.md` path, any prior moved/deleted path, and `.kb/meta/<encoded-id>.jsonl`, verifies every path stays inside the KB root, and runs path-scoped commit logic equivalent to `git commit --only -- <paths>` (acquiring `.git/index.lock` briefly so **both** `HEAD` and those exact entries in `.git/index` advance together while leaving unrelated staged hunks in `.git/index` untouched and `git status` clean). Returns `{ commit_sha, committed_paths }`.

### 5. Canonical refusal envelope

One Rust `FesError` enum maps exhaustively (no `_ =>` wildcard) across CLI, REST, and MCP:

```json
{
  "library": "prod",
  "outcome": "error",
  "error_code": "SCHEMA_VIOLATION",
  "error": "record_kind: 'memo' is not one of [contract, filing, grant, bond]",
  "retryable": false,
  "suggestion": "Choose one of the declared options in domain-kb/kb.yaml.",
  "errors": [
    { "field": "record_kind", "rule": "enum", "got": "memo", "allowed": ["contract", "filing", "grant", "bond"] }
  ]
}
```

## Consequences

- `git status` and `.git/index` never desynchronize when parallel workers commit specific entries.
- Cloning an untrusted repository with `.fes2-library.toml` cannot index or overwrite files outside that clone.
- MCP clients see a stable, static 15-tool contract with accurate `readOnlyHint` annotations.

## Implementation Status

- **Shipped (`M1`, `M2a`, `M3.1`–`M3.5`, Wave D):** Single-binary `fes2` / `fes` CLI (`text`/`json`/`jsonl`/`ids`/`yaml`/`markdown`, `batch`), loopback `fes2 serve` (`/auth/session`, `/api/v2`, `/api/v2/health`, `/api/v2/rpc`, `/api/v2/events?kb=`, `/mcp`, Unix socket via `FES2_DAEMON_SOCKET`, `Host`/`Origin`/JSON/ephemeral-cookie/local-admin security guards), static 15-tool stdio + HTTP MCP, role-profiled `orient` (`--claim`, `--cold-copy`, `{field}`, `siblings`/`hubs`/`file`), path-scoped `fes commit` (entry IDs / `<kb>:<id>` handles with moved/deleted path tracking and lock retry), `init` (`notes`/`research`/`editorial`/`software`/`empty`), `skill install`, `mcp-setup`, `kb list|add|remove|discover|import-v1`, and `library trust`.
- **Evolved in code (canonical wire contract in `docs/json-contracts.md`):** Shipped exit codes map `0` success/empty/noop, `1` domain refusal, `2` usage (`INVALID_ARGUMENT`), `3` operational (`IO_ERROR`/`INDEX_ERROR`), `4` `LEASE_HELD`, `5` findings from `fes lint` or `fes artifact verify`; errors serialize as `{"error": {"code": "...", "message": "...", "retryable": ...}}` (this ADR's `CLAIM_LOST`, `SCHEMA_VIOLATION`, `UNTRUSTED_LIBRARY_PATH` and `AMBIGUOUS_ENTRY_ID` shipped as `LEASE_HELD`, `VALIDATION_FAILED`, `LIBRARY_TRUST_VIOLATION` and `AMBIGUOUS`); cache defaults use `$FES2_CACHE_DIR` / `$XDG_CACHE_HOME/fes2/` / `~/.cache/fes2/` on both Linux and macOS.
- **Also changed:** `fes init` takes the directory as an argument (`fes init --template software [DIR]`), not `--path`, and there is no `task` template. Cold lookups measured about 10 ms on 170 entries (`docs/adr-0005-benchmark.md`) and 79 ms on 28,000 (`[[adr-0004]]`), not the sub-5ms target above.
- **Shipped since:** the OS `notify` watcher in `fes2 serve` (`[[m3-daemon-notify-watcher-and-concurrent-wal-readers]]`) and `PROTOCOL_NOT_BOUND` (`[[m3-queue-claim-validation-lease-ownership-and-cache-split-brain]]`).
- **Still planned:** remote `FES2_URL` / TLS / Tailscale daemon client (`[[m2b-6-remote-daemon-client-and-retention-lint]]`) and `fes2 lsp` (`[[m4-editor-lsp-and-polish]]`).
