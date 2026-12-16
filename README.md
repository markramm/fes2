# FeS2

**$\text{FeS}_2$ — Pyrite, distilled in Rust.** Headless, single-binary knowledge and work-queue engine for humans and AI agents.

Ships the canonical `fes2` binary alongside a 3-key interactive `fes` CLI alias, localhost REST + SSE daemon (`fes2 serve`), static 15-tool MCP server (`fes2 mcp`), bundled agent skills (`fes2 skill install`), and built-in editor LSP (`fes2 lsp`).

## Two-Repo Workspace Layout

This parent folder (`pyrite-rust/`) holds two independent Git repositories:

- **`fes2/`** *(this repo)* — 6-crate Rust workspace, Small/Medium/Large `cargo-nextest` suites, `proptest` oracles, and hallway usability logs ([`feedback/`](feedback/README.md)).
- **`../fes2-kb/`** — Project knowledge base holding governing principles, ADRs, enforced standards, crate component specs, and the pull-kanban milestone backlog.

## Governing Design Docs (in `../fes2-kb/`)

- **[`design.md`](../fes2-kb/design.md)** — Twelve core principles, non-goals, and architecture map.
- **[`ADR-0001`](../fes2-kb/adrs/0001-three-tier-storage-and-companion-meta.md)** — Slim `.md` entries, `.kb/meta/<encoded-id>.jsonl` hash-anchored companion ledger, SQLite WAL index + TTL leases, and byte-preserving YAML 1.1/1.2 patching.
- **[`ADR-0002`](../fes2-kb/adrs/0002-declarative-schemas-and-extensible-protocols.md)** — 100% declarative `kb.yaml` v2 schemas, sequences, transitions, and the 4-seam Protocol architecture.
- **[`ADR-0003`](../fes2-kb/adrs/0003-surfaces-verb-algebra-and-contracts.md)** — CLI, loopback-hardened REST+SSE, static 15-tool MCP, role-profiled `orient`, path-scoped `commit`, and library path containment.
- **[`ADR-0004`](../fes2-kb/adrs/0004-search-seam-epistemic-verdicts-and-spike.md)** — `SearchBackend` trait, epistemic `match`/`searched`/`not_searched` verdicts, and the ~28k-file benchmark spike.
- **[`ADR-0005`](../fes2-kb/adrs/0005-agents-as-users-and-interface-modeling.md)** — Agents as first-class users: Persona Interface Models (separate from Domain Model), Agent User Interviews, and Zero-Coaching Hallway Testing.
- **[`ADR-0006`](../fes2-kb/adrs/0006-rust-anti-sprawl-and-test-architecture.md)** — 6-crate DAG layer walls, "Boring Rust" lints (`<= 100` lines/fn, `<= 600` lines/file, no `unwrap`/`panic`/`unsafe`), red-first gates (`scripts/verify-red`), and Small/Medium/Large test tiers.
