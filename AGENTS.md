# AGENTS.md

Entry point for any AI agent working on **FeS2** (`fes2`, interactive CLI alias `fes`).

## Project structure (two sibling Git repositories)

The parent workspace contains two independent Git repositories:

1. **`../fes2-kb/`** — Project knowledge base: design principles, ADRs, programmatic validations, conventions, and pull-kanban backlog.
2. **`./` (`fes2/`)** — Rust implementation repository and agent hallway feedback log (`feedback/`).

Keep KB updates committed in `../fes2-kb/` and code/test/feedback changes committed in `fes2/`. Never stage files with `git add -A`, `git add -u`, or `git add .`—always stage explicit file paths (`git add <path>`).

## Start here before writing code

1. Read [`../fes2-kb/design.md`](../fes2-kb/design.md) — `FeS2`'s twelve design principles, non-goals, and architecture map.
2. Read the governing ADRs in [`../fes2-kb/adrs/`](../fes2-kb/adrs/):
   - [`0001-three-tier-storage-and-companion-meta.md`](../fes2-kb/adrs/0001-three-tier-storage-and-companion-meta.md) — `.md` entries, `.kb/meta/<encoded-id>.jsonl` hash-anchored companion ledger, SQLite WAL derived index & TTL leases, and byte-preserving YAML 1.1/1.2 patch rules.
   - [`0002-declarative-schemas-and-extensible-protocols.md`](../fes2-kb/adrs/0002-declarative-schemas-and-extensible-protocols.md) — `kb.yaml` v2 schemas, sequences, transitions, and the 4-seam Protocol architecture.
   - [`0003-surfaces-verb-algebra-and-contracts.md`](../fes2-kb/adrs/0003-surfaces-verb-algebra-and-contracts.md) — CLI (`fes2`/`fes`), loopback-hardened REST+SSE, static 15-tool MCP, LSP, role-profiled `orient`, path-scoped `commit`, and library containment.
   - [`0004-search-seam-epistemic-verdicts-and-spike.md`](../fes2-kb/adrs/0004-search-seam-epistemic-verdicts-and-spike.md) — `SearchBackend` trait, epistemic `match`/`searched`/`not_searched` verdicts, and the 28k-file benchmark spike.
   - [`0005-agents-as-users-and-interface-modeling.md`](../fes2-kb/adrs/0005-agents-as-users-and-interface-modeling.md) — Persona-driven Interface Modeling (distinct from Domain Model), Agent User Interviews, and Zero-Coaching Hallway Testing.
   - [`0006-rust-anti-sprawl-and-test-architecture.md`](../fes2-kb/adrs/0006-rust-anti-sprawl-and-test-architecture.md) — 6-crate DAG layer walls, "Boring Rust" lints, zero internal mocks, red-first gates (`scripts/verify-red`), and Small/Medium/Large `cargo-nextest` tiers.
   - [`0007-protocol-table-projections-unified-graph-topologies-and-query-algebra.md`](../fes2-kb/adrs/0007-protocol-table-projections-unified-graph-topologies-and-query-algebra.md) — Protocols as fixed-schema index table projections, unified `locatable`/`quantifiable`, `idx_edge` topologies (`tree`/`dag`/`network`), and dotted query algebra (`proposed`).
   - [`0008-truth-functional-epistemic-engine-source-tiers-and-artifact-bridge.md`](../fes2-kb/adrs/0008-truth-functional-epistemic-engine-source-tiers-and-artifact-bridge.md) — Canonical `EpistemicState` lattice, primary-source tiering, double-ended meta anchoring, and Proviso + artifact digest bridge (`proposed`).
3. Check the enforced standards in [`../fes2-kb/standards/`](../fes2-kb/standards/) and active milestone items in [`../fes2-kb/backlog/`](../fes2-kb/backlog/).

## Non-negotiable engineering rules

- **Respect user bytes:** Never parse an existing `.md` file into a struct and re-serialize its frontmatter. Every edit goes through `fes2-patch` under per-KB `flock` and whole-file `blake3` `content_hash` CAS.
- **Boring, Go-legible Rust:** Follow [`conv-boring-rust-and-small-seams`](../fes2-kb/standards/conv-boring-rust-and-small-seams.md): narrow documented `pub` interfaces in `lib.rs`, `pub(crate)` internals, no `unwrap`/`expect`/`panic`/`unsafe` in library crates, functions `<= 100` lines / `<= 6` args, files `<= 600` lines.
- **Red-first & real-world tests:** No internal mocking. Prove behavioral tests fail on `merge-base` (`scripts/verify-red`) before passing on `HEAD`, and run `proptest` patch + rebuild-equivalence oracles.
- **Agents are users:** Log tool usability friction (including silent workarounds and what worked well) as one file per report in [`feedback/`](feedback/README.md), redacting any real investigative subjects to `<person-a>` / `<vendor-b>`.
