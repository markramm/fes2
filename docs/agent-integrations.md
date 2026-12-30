# FeS2 Agent & Client Integration Guide

Copy-pasteable setup and workflow recipes for connecting **Claude Code**, **Claude Desktop**, **Antigravity IDE / CLI (`agy`)**, **OpenAI Codex**, **Cursor**, and **Pi** to FeS2 (`fes2` / `fes`).

All commands below assume `fes2` and `fes` are installed on `PATH` (see [`README.md`](../README.md#install-v010-alpha) for prebuilt `curl | sh`, `cargo-binstall`, or source builds):

```bash
# Prebuilt binary install (macOS & Linux):
curl -fsSL https://raw.githubusercontent.com/markramm/fes2/main/scripts/install.sh | sh
# Or build from source:
# cargo install --path crates/fes2
which fes fes2 && fes --version
```

If an MCP client launches without your shell `PATH` (common in GUI apps such as Claude Desktop or Cursor), pass the full binary path from `which fes2` (for example `~/.cargo/bin/fes2`) to `--command` in `fes mcp-setup` or directly in your MCP JSON config.

---

## 1. Choosing a Transport: CLI vs. 15-Tool MCP vs. `fes2 serve`

| Mode | Best For | Why Choose It |
| :--- | :--- | :--- |
| **CLI (`fes` / `fes2`) + `SKILL.md`** | Shell-capable coding agents (Claude Code, Antigravity CLI, Codex, Pi) | Fast cold calls (about 10 ms on 170 entries in our [benchmark](adr-0005-benchmark.md), about 80 ms on 28,000), zero MCP schema token overhead, automatic JSON when piped, `--ids \| fes get -`, `--jsonl \| jq`, single-session `fes batch`, and path-scoped `fes commit`. |
| **Stdio MCP (`fes2 mcp`)** | GUI & sandboxed MCP clients (Claude Desktop, Cursor, IDE chat panels) | Static 15-tool surface with typed JSON schemas and `readOnlyHint`/`destructiveHint` annotations; zero extra daemon management. |
| **Daemon (`fes2 serve`)** | Multi-agent bursts, live UIs, and shared warm index sessions | Keeps one warm SQLite WAL session serving loopback HTTP `/api/v2/rpc`, SSE `/api/v2/events?kb=<name>`, Streamable HTTP `POST /mcp`, and Unix socket fast-path (`FES2_DAEMON_SOCKET`). |

### Starting the Optional Loopback Daemon (`fes2 serve`)

```bash
# Start a loopback-only daemon with a 0600 Unix socket for CLI fast-path
fes2 serve --bind 127.0.0.1:8787 --socket "${XDG_RUNTIME_DIR:-/tmp}/fes2.sock"
```

- Bearer token is created with `0600` permissions at `$XDG_STATE_HOME/fes2/serve.token` (override with `--token-file`).
- Point shell agents at the warm socket: `export FES2_DAEMON_SOCKET="${XDG_RUNTIME_DIR:-/tmp}/fes2.sock"` (if the daemon stops or the socket is unreachable, `fes` fails loudly with `IO_ERROR` [exit `3`]; unset `FES2_DAEMON_SOCKET` or pass `FES2_NO_DAEMON=1` to use direct local SQLite WAL access).
- Point Streamable HTTP MCP clients at `http://127.0.0.1:8787/mcp` with headers `Authorization: Bearer <token>` and `Content-Type: application/json`.

### MCP Protocol Versions

Checked on 2026-12-29 against the [MCP specification](https://modelcontextprotocol.io/specification/versioning). `initialize` supports `2024-11-05`, `2025-03-26`, `2025-06-18` and `2025-11-25`, over stdio and HTTP; Streamable HTTP starts with `2025-03-26`. The current revision, `2026-07-28`, replaces `initialize` with per-request metadata and is not supported yet: a client that also speaks an older version falls back to it.

Over HTTP, FeS2 answers each `POST` with one JSON document. It opens no `GET` stream (`405`) and assigns no session ID. Exact rules are in [`docs/json-contracts.md`](json-contracts.md) §5.

---

## 2. Client-by-Client Setup

### Claude Code

Claude Code works best with **CLI + bundled skill** (fastest, lowest context overhead) and optionally project-scoped **MCP**.

1. **Install the bundled FeS2 skill** (writes `~/.claude/skills/fes2/SKILL.md`, or omit `--dir ~` for project-local `.claude/skills/fes2/SKILL.md`):
   ```bash
   fes skill install --target claude --dir ~
   ```
2. **Optional — configure stdio MCP in `.mcp.json`:**
   ```bash
   # Project-scoped (pins -C <workspace>)
   fes mcp-setup --project

   # Or print a config-driven snippet honoring ~/.config/fes2/config.toml
   fes mcp-setup --no-cwd
   ```
   Or register via Claude Code's CLI:
   ```bash
   claude mcp add fes2 -- fes2 mcp -C "$(pwd)"
   ```
3. **Optional — Streamable HTTP MCP against `fes2 serve`:**
   ```bash
   TOKEN="$(cat "${XDG_STATE_HOME:-$HOME/.local/state}/fes2/serve.token")"
   claude mcp add --transport http fes2 http://127.0.0.1:8787/mcp \
     --header "Authorization: Bearer $TOKEN"
   ```

---

### Claude Desktop

Claude Desktop does not execute arbitrary shell commands, so connect it via **stdio MCP** (`fes2 mcp`).

1. Print a ready-to-paste snippet (use the full path from `which fes2` if `~/.cargo/bin` is not in Desktop's GUI `PATH`):
   ```bash
   fes mcp-setup --command "$(which fes2)" -C /path/to/your/kb-workspace
   ```
2. Merge the `mcpServers.fes2` block into Claude Desktop's config file:
   - **macOS:** `~/Library/Application Support/Claude/claude_desktop_config.json`
   - **Linux:** `~/.config/Claude/claude_desktop_config.json`
   - **Windows:** `%APPDATA%\Claude\claude_desktop_config.json`

   ```json
   {
     "mcpServers": {
       "fes2": {
         "command": "/path/to/fes2",
         "args": ["mcp", "-C", "/path/to/your/kb-workspace"]
       }
     }
   }
   ```
   To resolve multi-KB libraries from `~/.config/fes2/config.toml` instead of a single folder, omit `-C` (generated by `fes mcp-setup --no-cwd --command "$(which fes2)"`) and optionally set `"env": { "FES2_LIBRARY": "personal" }`.

---

### Antigravity IDE & CLI (`agy`)

Antigravity supports both **bundled skills** (CLI-first) and **MCP**.

1. **Install the bundled FeS2 skill** (writes `~/.gemini/skills/fes2/SKILL.md`, or omit `--dir ~` for workspace-local `.gemini/skills/fes2/SKILL.md`):
   ```bash
   fes skill install --target antigravity --dir ~
   ```
2. **Optional — configure stdio MCP:**
   Generate the snippet with `fes mcp-setup --command "$(which fes2)"` (or `--no-cwd` for `~/.config/fes2/config.toml` libraries) and add the `fes2` server entry to your Antigravity MCP configuration (`~/.gemini/antigravity/mcp_config.json` or project `.mcp.json`):
   ```json
   {
     "mcpServers": {
       "fes2": {
         "command": "/path/to/fes2",
         "args": ["mcp", "-C", "/path/to/your/kb-workspace"]
       }
     }
   }
   ```
3. **Optional — Streamable HTTP MCP against `fes2 serve`:** Point an HTTP MCP server entry at `http://127.0.0.1:8787/mcp` with `Authorization: Bearer <token>`.

---

### OpenAI Codex

Codex supports **Agent Skills (`SKILL.md`)**, direct CLI execution, and stdio/HTTP MCP.

1. **Install the bundled FeS2 skill** (writes `~/.agents/skills/fes2/SKILL.md`, or omit `--dir ~` for repo-local `.agents/skills/fes2/SKILL.md`):
   ```bash
   fes skill install --target codex --dir ~
   ```
2. **Optional — register stdio MCP in Codex:**
   ```bash
   codex mcp add fes2 -- fes2 mcp -C "$(pwd)"
   ```
   Or add to `~/.codex/config.toml`:
   ```toml
   [mcp_servers.fes2]
   command = "fes2"
   args = ["mcp", "-C", "/path/to/your/kb-workspace"]
   ```
   For multi-KB user config resolution, use `args = ["mcp"]` and configure `~/.config/fes2/config.toml`.

---

### Cursor

Cursor supports **Project Rules (`.cursor/rules/fes2.mdc`)** for CLI/workflow guidance plus **MCP**.

1. **Install the bundled Cursor rule** into your KB or repository root (writes `<project>/.cursor/rules/fes2.mdc`):
   ```bash
   fes skill install --target cursor --dir /path/to/your/project
   ```
2. **Configure stdio MCP** in `<project>/.cursor/mcp.json` (or `~/.cursor/mcp.json` for global access):
   ```json
   {
     "mcpServers": {
       "fes2": {
         "command": "/path/to/fes2",
         "args": ["mcp", "-C", "/path/to/your/kb-workspace"]
       }
     }
   }
   ```
   You can print the exact JSON block with `fes mcp-setup --command "$(which fes2)" -C /path/to/your/kb-workspace`.

---

### Pi

Pi excels at **CLI-first `bash` workflows** with zero MCP tool-schema overhead.

1. **Install the native FeS2 skill for Pi** (or install the zero-dependency Pi skill package directly via `package.json`; all 5 targets share the unified core workflow — exit-code table, non-TTY auto-JSON rule, `--outline` -> `section` -> `--replace-block`, disjoint CAS hashes, `fes lint --summary --json`, and Proviso handoffs — while Pi stays CLI-first without MCP bloat):
   ```bash
   # Project-local (.pi/skills/fes2/SKILL.md)
   fes skill install --target pi

   # Or user-global (~/.pi/agent/skills/fes2/SKILL.md)
   fes skill install --target pi --global

   # Or install directly as a Pi package from GitHub (includes both the skill and the `fes2-worker` extension):
   pi install https://github.com/markramm/fes2
   ```
2. **Optional durable worker workflow (bundled extension):** When installed via `pi install`, `extensions/fes2-worker.ts` activates automatically in any workspace with `.fes2-library.toml`, `kb/kb.yaml`, or `kb.yaml` (zero overhead elsewhere). It adds `/fes-board` (interactive TUI queue overlay), `/fes-desk` (multi-KB overview), `/fes-claim`, `/fes-status`, `/fes-submit`, `/fes-release`, automatic `turn_end` WAL lease heartbeats, graceful `session_shutdown` release, and a `tool_call` guard that redirects raw `edit`/`write` on KB files to `fes patch --expect-hash`.
3. **Drive FeS2 directly from Pi's shell tool** using `--json`, `--jsonl`, `--ids`, and `fes batch` (below). Because `fes` automatically emits JSON whenever stdout is piped, Pi scripts compose cleanly with `jq` and `xargs` without extra boilerplate.

---

## 3. Static 15-Tool MCP Reference

Both `fes2 mcp` (stdio) and `fes2 serve` (`POST /mcp`) expose the exact same static 15-tool surface (`ADR-0003`; see [`docs/json-contracts.md`](json-contracts.md) §5 for full parameter rules). Every tool returns both structured JSON (`structuredContent`) and complete, token-compact Text/Markdown projections in `content[0].text` (untruncated entry bodies/outlines, full section spans, budgeted orient briefs, all query hits up to `limit` with snippets while keeping `content_hash` in `structuredContent`, full schemas, stale diffs, and commit/sync summaries):

| Tool | Hints | Purpose |
| :--- | :--- | :--- |
| `kb_orient` | `readOnlyHint: true` *(never writes or leases over MCP; claim via `queue_act(action='claim')`)* | Schema overview, full `SchemaOutcome` with `orient_profile_details` via `schema_only: true` / `entry_type`, role-profiled budgeted context, `cold_copy` |
| `kb_query` | `readOnlyHint: true` | Lexical FTS5 / semantic / hybrid RRF search, optional `rerank`, `kb`/`kbs` filtering, dotted `where` + `graph.*`, facets |
| `kb_get` | `readOnlyHint: true` | Read single (`id`) or batch (`ids`) entries with `content_hash`, `frontmatter_hash`, `body_hash`, `outline`, spans, and `EpistemicSummary` |
| `kb_section` | `readOnlyHint: true` | Read full heading subtree or `^block-id` span with `value_hash` and `content_hash` for verification anchoring |
| `kb_neighbors` | `readOnlyHint: true` | Incoming/outgoing typed graph edges (`depth`, `direction`, `relations`) with neighbor epistemic states |
| `kb_meta_list` | `readOnlyHint: true` | List companion `.kb/meta/` records and live verification freshness, filter to stale records (`stale_only: true`), or inspect structured prior-vs-current stale diffs (`stale_diff: true`, optional `record_id`) |
| `kb_lint` | `readOnlyHint: true` | Schema, path, link, topology, gate, and epistemic staleness checks (`summary: true`) |
| `queue_inspect` | `readOnlyHint: true` | `board`, `ready`, `check_ready`, `review_queue`, `oldest`, `retest_due`, `asks`, `pulse` (with strict per-action parameter validation) |
| `kb_create` | write | Create schema-validated `.md` entry (`dry_run` supported) |
| `kb_patch` | write | Byte-preserving frontmatter/section/block patch with `expect_hash` / `expect_body_hash` / `expect_frontmatter_hash` CAS and `dry_run` |
| `kb_move` | write | Move an entry to a new relative `.md` path inside its KB |
| `kb_delete` | `destructiveHint: true` | Delete entry (retains `.kb/meta/` with tombstone unless `purge_meta: true`) |
| `kb_meta_append` | write | Append `verification` (with typed `source_tier`, `source_hash`, `layer_hash`, `source_locator`, `source_excerpt`, `as_of`), `sweep`, `challenge`, `work_log`, `pass_log`, `review`, `absorption`, `comment`, ingest Proviso JSON payloads (`from_proviso`), or resolve a challenge (`challenge_id`) |
| `queue_act` | write | `pull_next`, `claim`, `heartbeat`, `release`, `submit`, `review` (`approved`/`changes_requested`, aliases `approve`/`request_changes`), `park`, `unpark`, `absorb`, `transition`, path-scoped Git `commit` (`ids`/`id`, `message`, `dry_run`), and index `sync` (`kb`, `embed`) with strict per-action parameter validation |
| `kb_feedback` | write *(local stdio only)* | Record usability friction reports (`ADR-0005`; rejected with `PERMISSION_DENIED` over HTTP token auth) |

---

## 4. Verified Shell Piping & Multi-Agent Recipes

Every CLI command prints concise text on interactive TTYs and **switches automatically to JSON when piped** (override anytime with `--format text|json|jsonl|ids|yaml|markdown`, `-j`/`--json`, `--jsonl`, `--ids`, or `FES2_FORMAT`).

### Search, Hydrate & Filter Pipelines

```bash
# Bulk-hydrate matching entries via --ids piped into `fes get -`
fes query "latency" --ids | fes get -

# Stream one JSON hit per line into jq
fes query -t claim --include-fields --jsonl | jq -r '[.entry_ref, .epistemic_state, .title] | @tsv'

# Extract a specific block and its sha256 value_hash before verifying
fes section claim-1 ^bench1 --json | jq '{start_line, end_line, value_hash}'
```

### Pull-Kanban Claim -> CAS Patch -> Verify -> Scoped Commit

```bash
# 1. Inspect ready work and atomically lease + orient in one call (exit 4 = LEASE_HELD)
fes queue ready
fes orient dev task-1 --claim worker-a --ttl 1800

# 2. Capture whole-file blake3 CAS hash, preview diff, then patch cleanly
HASH="$(fes get task-1 --json | jq -r '.content_hash')"
fes patch task-1 --expect-hash "$HASH" --append tags=reviewed --dry-run
fes patch task-1 --expect-hash "$HASH" --append tags=reviewed

# 3. Record work log / submit for review and commit ONLY this entry + its .kb/meta/
fes queue submit task-1 --worker worker-a --note "Completed implementation and tests"
fes commit task-1 -m "Complete task-1"
```

### Single-Session `fes batch` (Code Mode)

Run multiple read/write operations in one engine session by piping JSON argv arrays (one command per line) to `fes batch`:

```bash
fes batch <<'EOF'
["orient"]
["query", "latency", "--limit", "5"]
["lint", "--summary"]
EOF
```

Every line runs in the outer command's directory and daemon mode, so `-C` and `--no-daemon` go on `fes batch` itself (`fes -C other-kb batch`). On a line they fail that step with `INVALID_ARGUMENT`. Output flags on a line are accepted and have no effect: each step's result is JSON.

### Key Environment Variables

| Variable | Effect |
| :--- | :--- |
| `FES2_CONFIG` | Path to operator KB registry TOML (defaults to `~/.config/fes2/config.toml`) |
| `FES2_LIBRARY` | Active named library profile from `config.toml` |
| `FES2_CACHE_DIR` | Derived SQLite cache & shared `leases.db` directory (defaults to `$XDG_CACHE_HOME/fes2` or `~/.cache/fes2`) |
| `FES2_DAEMON_SOCKET` | Optional Unix socket path published by `fes2 serve --socket` for zero-stat CLI routing |
| `FES2_FORMAT` | Default output format (`text`, `json`, `jsonl`, `ids`, `yaml`, `markdown`) |
| `FES2_ACTOR` | Default actor/author recorded on `meta` and `queue` operations (falls back to `FES2_AUTHOR`, `USER`, `"agent"`) |
| `FES2_MODEL_CACHE_DIR` | Local ONNX embedding/reranker weight cache (defaults to `$XDG_CACHE_HOME/fes2/models` or `~/.cache/fes2/models`) |
| `FES2_EMBEDDER` | Set to `hash` for deterministic offline smoke runs without downloading ONNX weights |
