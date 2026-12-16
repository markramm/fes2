# FeS2 (`fes2` / `fes`)

**A local-first, truth-functional knowledge substrate over plain Markdown files in Git.**

FeS2 ($\text{FeS}_2$ — iron disulfide; *Pyrite, distilled in Rust*) keeps your knowledge human-readable on disk while making it fast to query, schema-validated, surgically patchable, and epistemically verifiable for both humans and AI agents.

```text
  Ingest & Scrapers (e.g. Proviso, importers, scripts)
          │   typed Markdown entries + SHA-256 artifact refs
          ▼
  ┌──────────────────────────────────────────────────────────┐
  │                         FeS2                             │
  │  .md entries + .kb/meta/<id>.jsonl + SQLite WAL (FTS5)   │
  │  surgical CAS patcher · schema linter · epistemic lattice│
  └──────────────────────────────────────────────────────────┘
          │   sub-5ms CLI · TTY-aware JSON / JSONL / ids · stdin batch
          ▼
  Downstream Tools (AI agents, note-takers, team UIs, custom scripts)
```

---

## Why FeS2?

1. **Plain `.md` files remain canonical.** Every entry is standard Markdown + YAML frontmatter on disk. Delete `fes2` anytime and keep 100% of your prose, structure, and Git history.
2. **Metadata *about* entries lives separately.** Hash-anchored verifications, negative sweeps, challenges, resolutions, reviews, and work logs append to per-entry `.kb/meta/<encoded-id>.jsonl` ledgers—keeping diffs small and avoiding merge conflicts inside YAML headers.
3. **Surgical, conflict-safe writes.** Updates use whole-file `blake3` CAS (`--expect-hash`) under per-KB advisory locks (`File::lock`), preserving unrelated comments, key order, and formatting while quoting YAML 1.1/1.2 hazards safely.
4. **Truth-functional epistemics.** Anchors bind to `"field:<name>"`, `"^block-id"`, `"#heading"`, or `"quote"`. Editing verified text marks only stale verifications as `stale`; unresolved challenges mark `contested`; failures propagate across `depends_on` (`refuted > contested > stale > compromised > verified > supported > unverified`).
5. **Dual human + agent ergonomics.** `fes` outputs clean text on interactive TTYs and automatically switches to JSON when piped (or respects `--format`, `--json`, `--jsonl`, `--ids`, and `FES2_FORMAT`).

---

## 60-Second Quickstart

Requires **Rust 1.89+** (`cargo` and a C toolchain for bundled SQLite).

```bash
# Build and install both `fes2` and `fes` binaries locally
cargo install --offline --path crates/fes2-surfaces

# Initialize a KB (templates: notes, research, software, empty)
fes init ./my-kb --template research
cd my-kb

# Inspect declared types, fields, enums, relations, and state machines
fes schema

# Create entries and query them (pipe to jq with zero extra flags)
fes create -t claim --title "Widget latency stayed under 5ms" \
  --body $'## Evidence\n\nBenchmarked at 3.8ms p99. ^bench1'

fes query "latency"
fes query "latency" --ids | fes get -

# Anchor a verification to a block, then challenge & resolve it
fes meta verify widget-latency-stayed-under-5ms \
  --target ^bench1 --source "bench-log-2026-12" --note "Confirmed p99=3.8ms"
fes lint
```

You can also inspect FeS2's own dogfooded knowledge base right in this repository:

```bash
cargo run -p fes2-surfaces --bin fes -- orient --format text
cargo run -p fes2-surfaces --bin fes -- lint --format text
```

---

## What Ships Today vs. Roadmap

| Capability | Status | Details |
| :--- | :--- | :--- |
| Three-tier storage (`.md`, `.kb/meta/*.jsonl`, derived SQLite FTS5 WAL) | **Shipped (M1)** | Incremental stat-based sync; cache outside Git (`$XDG_CACHE_HOME/fes2`) |
| Surgical YAML/Markdown patcher + `blake3` CAS + `--dry-run` diffs | **Shipped (M1)** | `create`, `patch` (`--set`/`--append`/`--remove`/`--unset`/sections/blocks), `move`, `delete --dry-run` |
| Declarative `kb.yaml` v2 schemas, state machines & lint | **Shipped (M1)** | Enum, ref, target type, required field, path, orphan meta & corrupt frontmatter checks |
| Hash-anchored meta ledger & truth-functional epistemics | **Shipped (M1)** | `meta verify`, `sweep`, `challenge`, `resolve`, `log`, `list`; `depends_on` compromise propagation |
| Dual CLI (`fes2` / `fes`), `orient`, `schema`, `query`, `neighbors`, `batch` | **Shipped (M1)** | Auto-JSON when piped, `--body-file`/`--content-file` (`-` stdin), JSON-argv `batch` |
| Service daemon (`fes2 serve`), WAL claim leases, role `orient`, `commit`, static 15-tool MCP, `ADR-0008` epistemics | **Shipped (M2a)** | Loopback REST/SSE + Streamable HTTP `/mcp` + Unix socket CLI routing; `queue` + `orient --claim`; path-scoped `commit`; `--source-tier` & `--from-proviso`; `mcp-setup` & `skill install` |
| Protocol table projections & dotted query algebra (`M2b-1`, `M2b-2`) | **Shipped (M2b)** | SQLite protocol projections (`temporal`, `locatable` R\*Tree, `quantifiable`/`financial`, `identifiable`/`aliases`, `synthesizing`, `verifiable`), structured `WhereClause` algebra, tuple correlation, projected `--sort`/`--group-by`, and unit-partitioned summable aggregations |
| Graph topologies (`M2b-3`) | **Shipped (M2b)** | Consolidated `idx_edge` (`tree`/`dag`/`network`/`symmetric` topologies), bounded BFS/Tarjan SCC `graph.*` query predicates, `relation_topology` lint, and `via_kb` `ReadScope` isolation |
| Layered artifacts (`M2b-4`), `CollectionStore` backends (`M2b-5`), & remote mode (`M2b-6`) | **Planned / In Progress (M2b)** | See [`kb/backlog/m2b-protocols-query-algebra-and-rest-sse.md`](kb/backlog/m2b-protocols-query-algebra-and-rest-sse.md) |
| v1->v2 migration CLI (`fes migrate`) & trial readiness (`M3.1`) | **Shipped (M3 / M3.1)** | Schema inference, `--pin-ids` (`--dry-run` diffs), full editorial `pass_log` extraction into `.kb/meta/`, `editorial-reviser`/`editorial-fact-checker`/`research-worker` profiles, bundled `skill install`/`mcp-setup`, and [shadow-trial runbook](docs/shadow-trial.md) |
| Large-corpus hybrid/semantic search spike & full cutover | **Planned (M3)** | See [`kb/backlog/m3-migration-and-production-cutover.md`](kb/backlog/m3-migration-and-production-cutover.md) and [`kb/backlog/spike-search-backend-benchmark.md`](kb/backlog/spike-search-backend-benchmark.md) |
| Built-in LSP server (`fes2 lsp`) | **Planned (M4)** | See [`kb/backlog/m4-editor-lsp-and-polish.md`](kb/backlog/m4-editor-lsp-and-polish.md) |

---

## Documentation & Workspace Crates

- **Design overview:** [`kb/design.md`](kb/design.md)
- **Architecture Decision Records:** [`kb/adrs/`](kb/adrs/) (ADR-0001 through ADR-0010)
- **Workspace crates** (strict DAG leaf -> top):
  - `fes2-model` — pure domain types, schema parser, error contracts
  - `fes2-patch` — byte-preserving frontmatter/Markdown patcher & blake3 anchor hashing
  - `fes2-protocols` — declarative relation/gate validation traits
  - `fes2-index` — derived SQLite FTS5 + facet + epistemic index
  - `fes2-engine` — library containment, write locking, CAS dispatch
  - `fes2-surfaces` — thin CLI (`fes2` & `fes` binaries)
- **Contributing:** See [`CONTRIBUTING.md`](CONTRIBUTING.md).

## License

Dual-licensed under either of:

- Apache License, Version 2.0 ([`LICENSE-APACHE`](LICENSE-APACHE))
- MIT License ([`LICENSE-MIT`](LICENSE-MIT))

at your option.
