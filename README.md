# FeS2 (`fes2` / `fes`)

> **Experimental.** FeS2 is an experimental rewrite based on the ideas of [Pyrite](https://github.com/pyrite-wiki/pyrite). It is not ready for use, its file format is not stable, and it has no support. Pyrite is the project; use Pyrite.

**A local-first, truth-functional knowledge substrate over plain Markdown files in Git.**

FeS2 ($\text{FeS}_2$ — iron disulfide; *Pyrite, distilled in Rust*) is a clean-sheet Rust rethink inspired by [**Pyrite**](https://github.com/pyrite-wiki/pyrite). While Pyrite continues as a living project, FeS2 distills the lessons of running multi-agent knowledge bases into a single headless binary (`fes2`, with the 3-keystroke interactive CLI alias `fes`) that keeps your knowledge human-readable on disk while making it fast to query, schema-validated, surgically patchable, and epistemically verifiable for both humans and AI agents.

```text
  Upstream Ingest & Primary Sources (e.g. Proviso, importers, scripts)
          │   typed Markdown entries + SHA-256 archive digests
          ▼
  ┌────────────────────────────────────────────────────────────────┐
  │                             FeS2                               │
  │  .md entries + .kb/meta/<id>.jsonl + SQLite WAL (FTS5/R*Tree)  │
  │  surgical blake3 CAS patcher · compiled protocols · WAL leases │
  └────────────────────────────────────────────────────────────────┘
          │   sub-5ms CLI · TTY-aware JSON/JSONL/ids · stdin batch
          │   fes2 serve (HTTP/SSE + /mcp) · static 15-tool stdio MCP
          ▼
  Downstream Actors (AI coding/research agents, editors, team UIs)
```

---

## Why FeS2?

1. **Plain `.md` files remain canonical.** Every entry is standard Markdown with slim YAML frontmatter in Git. Delete `fes2` anytime and keep 100% of your prose, links, and history.
2. **Surgical, conflict-safe writes.** Updates use whole-file `blake3` CAS (`--expect-hash`) under per-KB advisory locks (`flock`), preserving unrelated comments, key order, indentation, and formatting while quoting YAML 1.1/1.2 hazards safely.
3. **Declarative `kb.yaml` v2 schemas & compiled protocols.** Zero in-process code plugins: `kb.yaml` declares types, fields, enums, directed state machines, conditional `state_requirements`, `orient_profiles`, and compiled protocol projections (`temporal`, `locatable` R\*Tree, `quantifiable`, `identifiable`, `claimable`, `verifiable`, `connective`, `synthesizing`) over one unified `idx_edge` graph.
4. **Agent-native ergonomics.** Sub-5ms non-semantic CLI with automatic JSON output when piped (and `--json`, `--jsonl`, `--ids`, `--format markdown`, stdin `fes batch`), role-profiled `orient` (`--budget`, `--claim`, `--cold-copy`), ephemeral SQLite WAL pull-kanban leases that never dirty Git trees, path-scoped `fes commit`, lazy local hybrid semantic search (`fes sync --embed`, `--mode hybrid`, `--rerank`), and a static 15-tool MCP surface (stdio and Streamable HTTP `/mcp`).
5. **Truth-functional epistemics & Proviso composition.** Hash-anchored verifications, negative sweeps, challenges, and work logs append to per-entry `.kb/meta/<encoded-id>.jsonl` ledgers (an early architectural design actively undergoing real-world daily-use validation). Editing verified text marks only affected anchors `stale`, and failures propagate across `depends_on` (`refuted > contested > stale > compromised > verified > supported > unverified`). Pair with [**Proviso**](https://github.com/pyrite-wiki/proviso) for verifiable primary-source retrieval and typed epistemic outcomes (see [`docs/proviso-integration.md`](docs/proviso-integration.md)).

FeS2 already dogfoods itself in [`kb/`](kb/) — coordinating its own ADRs, component specs, coding standards, pull-kanban queue, and `fes lint` gates across multi-agent development.

---

## 60-Second Quickstart

Requires **Rust 1.89+** (`cargo` and a C toolchain for bundled SQLite).

<!-- doc-test: skip -->
```bash
# Build and install both `fes2` and `fes` binaries onto PATH
# (add `--no-default-features` for a lean lexical-only build without ONNX)
cargo install --path crates/fes2-surfaces
```

<!-- doc-test: expect-exit=0 expect-text="widget-latency-stayed-under-5ms" output-keys=checked_entries,error_count -->
```bash
# Initialize a KB (templates: notes, research, editorial, software, empty)
fes init ./my-kb --template research
cd my-kb

# Inspect declared types, fields, enums, relations, state machines, and profiles
fes orient
fes schema

# Create entries and query them (auto-JSON when piped; --ids pipes directly into get)
fes create -t claim --title "Widget latency stayed under 5ms" \
  --body $'## Evidence\n\nBenchmarked at 3.8ms p99. ^bench1'

fes query "latency"
fes query "latency" --ids | fes get -

# Anchor a primary-source verification to ^bench1, then check KB health
fes meta verify widget-latency-stayed-under-5ms \
  --target ^bench1 \
  --source-tier 1A \
  --source "bench-log-2026-12" \
  --note "Confirmed p99=3.8ms in raw benchmark trace"
fes lint --summary
```

### Hybrid Semantic Search, Pull-Kanban Queues & Daemon

<!-- doc-test: skip -->
```bash
# Optional: incrementally compute local passage embeddings and run hybrid RRF search
fes sync --embed
fes query "response time ceiling" --mode hybrid

# Multi-agent pull-kanban queue (ephemeral SQLite WAL leases; zero Git churn)
fes queue ready
fes orient research-worker <id> --claim worker-a --ttl 1800

# Blind-review cold copy (prose only, strips frontmatter/meta/links within word budget)
fes orient research-worker <id> --cold-copy --budget 800

# Start persistent loopback daemon (HTTP /api/v2/rpc + SSE + Streamable HTTP /mcp)
fes2 serve --bind 127.0.0.1:8787

# Install bundled agent skills and generate .mcp.json for AI coding clients
fes skill install --target claude --dir ~
fes mcp-setup --project
```

You can also inspect FeS2's own dogfooded knowledge base right in this repository:

<!-- doc-test: repo-root expect-exit=0 expect-text="backlog_item" -->
```bash
fes -C kb orient --format text
fes -C kb queue ready --format text
fes -C kb lint --summary --format text
```

---

## Capabilities: Shipped Today vs. Roadmap

| Capability | Status | Details |
| :--- | :--- | :--- |
| Three-tier storage & surgical CAS patcher | **Shipped** | `.md` + `.kb/meta/*.jsonl` + derived SQLite WAL outside Git (`$XDG_CACHE_HOME/fes2`); `blake3` `--expect-hash`, `--dry-run`, full multi-line `^block-id` spans, YAML comment/indent preservation |
| Declarative `kb.yaml` v2 schemas, state machines & lint | **Shipped** | `state_requirements`, nested `object` sub-schemas, `dedupe_key`, `ignore_globs`, `read_only`, path/link/topology/epistemic lint rules |
| Compiled protocol projections & unified graph (`idx_edge`) | **Shipped** | `temporal`, `locatable` (+ SQLite `R*Tree` Haversine), `quantifiable`/`financial` unit-partitioned aggregations, `identifiable`/`aliases`, `synthesizing`, `verifiable`; dotted `WhereClause` algebra; `tree`/`dag`/`network`/`symmetric` topologies & `graph.*` predicates |
| Truth-functional epistemics & Proviso sweep ingest | **Shipped** | 7-state lattice, `depends_on` compromise propagation, `source_tier` (`1A`/`1B`/`2`/`3`) & anti-laundering enforcement, `ReadScope` `<restricted>` redaction, `meta verify|sweep|challenge|resolve|log`, `meta sweep --from-proviso` |
| Persistent loopback daemon (`fes2 serve`) & 15-tool MCP | **Shipped** | Loopback HTTP `/api/v2/rpc` + `/api/v2/events?kb=` SSE + Streamable HTTP `/mcp` + `POST /auth/session` ephemeral cookies + Unix socket `FES2_DAEMON_SOCKET` + static 15-tool stdio `fes2 mcp` |
| Pull-kanban queues, role `orient`, path-scoped `commit` | **Shipped** | Ephemeral WAL TTL leases (`--durable` opt-in), `queue board|ready|pull-next|claim|heartbeat|release|submit|review|park|retest-due|asks|pulse`, role `orient` (`--claim`, `--cold-copy`, `siblings`/`hubs`/`file`), `fes commit` (`git commit --only`) |
| Hybrid semantic search & cross-encoder rerank | **Shipped** | Default-enabled `semantic` feature: `fes sync --embed`, `--mode semantic|hybrid`, `--rerank` over SQLite `idx_vec_chunk` BLOBs (lazy ONNX via `fastembed`; `--no-default-features` for lexical-only) |
| Lossless v1->v2 migration, registry & agent skills | **Shipped** | `fes migrate` (`--pin-ids`, `--normalize-types`, `--type-map`, `--qualify-cross-kb-links`, fail-closed `--in-place`), `fes kb list|add|remove|discover|import-v1`, `fes library trust`, `fes skill install`, `fes mcp-setup` |
| Layered artifacts, pluggable stores & remote daemon | **Planned** | `fes artifact attach|attach-layer|ingest|verify` (`proviso_manifest` `$PROVISO_ARCHIVE`), `sqlite`/`log_stream` backends, `FES2_URL` remote client, OS `notify` daemon watcher |
| Declarative collection ACLs, LSP & static site generator | **Planned** | Config-driven `PolicyAuthorizer` + verb-scoped token CLI + ephemeral TTL GC (`Authorizer` / `ReadScope` seams already enforced in core), `fes2 lsp`, static site publishing |

---

## Documentation

Browse the full task-oriented index in [`docs/README.md`](docs/README.md):

- **Architecture & 6-Crate DAG:** [`docs/architecture.md`](docs/architecture.md) · [`kb/design.md`](kb/design.md) · [`kb/adrs/`](kb/adrs/) (ADR-0001 through ADR-0010)
- **AI Agent Integrations:** [`docs/agent-integrations.md`](docs/agent-integrations.md) (Claude Code, Claude Desktop, Antigravity IDE/CLI, Codex, Cursor, Pi)
- **Proviso Integration:** [`docs/proviso-integration.md`](docs/proviso-integration.md) (verifiable primary-source retrieval, `meta sweep --from-proviso`, `pipefail` idiom)
- **JSON Wire & Security Contracts:** [`docs/json-contracts.md`](docs/json-contracts.md)
- **Migration & Shadow-Trial Guides:** [`docs/shadow-trial.md`](docs/shadow-trial.md) · [`docs/v1-cutover-and-extension-boundaries.md`](docs/v1-cutover-and-extension-boundaries.md)
- **Contributing & Community:** [`CONTRIBUTING.md`](CONTRIBUTING.md) · [`AGENTS.md`](AGENTS.md) · [`SECURITY.md`](SECURITY.md) · [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md)

## License

Dual-licensed under either of:

- Apache License, Version 2.0 ([`LICENSE-APACHE`](LICENSE-APACHE))
- MIT License ([`LICENSE-MIT`](LICENSE-MIT))

at your option.
