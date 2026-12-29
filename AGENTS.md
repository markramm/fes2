# AGENTS.md

Entry point for any AI agent working on **FeS2** (`fes2`, interactive CLI alias `fes`).

## Project layout

This repository contains both the Rust implementation and its own dogfooded project knowledge base (`kb/`):

- **`kb/`** — Project knowledge base: design principles, ADRs, component specs, programmatic validations, conventions, and pull-kanban backlog.
- **`crates/`** — 6-crate Rust workspace (`fes2-model`, `fes2-patch`, `fes2-protocols`, `fes2-index`, `fes2-engine`, `fes2`), plus `fes2-conformance`, which grades FeS2 from outside and shares no code with it.
- **`docs/`** — Public architecture, agent integration, Proviso integration, wire-contract, and migration guides ([`docs/README.md`](docs/README.md)).
- **`feedback/`** — Agent hallway usability friction reports (`feedback/README.md`).

Never stage files with `git add -A`, `git add -u`, or `git add .` — always stage explicit file paths (`git add <path>`).

## Start here before writing code

1. Read [`kb/design.md`](kb/design.md) — `FeS2`'s twelve design principles, substrate positioning, non-goals, and architecture map.
2. Read the governing ADRs in [`kb/adrs/`](kb/adrs/) (all ten accepted; the body of each is the decision as made, and its `Implementation Status` section says what the code does today):
   - [`0001-three-tier-storage-and-companion-meta.md`](kb/adrs/0001-three-tier-storage-and-companion-meta.md) — `.md` entries, `.kb/meta/<encoded-id>.jsonl` hash-anchored companion ledger, SQLite WAL derived index & TTL leases, and byte-preserving YAML 1.1/1.2 patch rules.
   - [`0002-declarative-schemas-and-extensible-protocols.md`](kb/adrs/0002-declarative-schemas-and-extensible-protocols.md) — `kb.yaml` v2 schemas, sequences, transitions, and the 4-seam Protocol architecture.
   - [`0003-surfaces-verb-algebra-and-contracts.md`](kb/adrs/0003-surfaces-verb-algebra-and-contracts.md) — CLI (`fes2`/`fes`), loopback-hardened REST+SSE, static 15-tool MCP, LSP, role-profiled `orient`, path-scoped `commit`, and library containment.
   - [`0004-search-seam-epistemic-verdicts-and-spike.md`](kb/adrs/0004-search-seam-epistemic-verdicts-and-spike.md) — `SearchBackend` trait, epistemic `match`/`searched`/`not_searched` verdicts, and the large-corpus benchmark spike.
   - [`0005-agents-as-users-and-interface-modeling.md`](kb/adrs/0005-agents-as-users-and-interface-modeling.md) — Persona-driven Interface Modeling (distinct from Domain Model), Agent User Interviews, and Zero-Coaching Hallway Testing.
   - [`0006-rust-anti-sprawl-and-test-architecture.md`](kb/adrs/0006-rust-anti-sprawl-and-test-architecture.md) — 6-crate DAG layer walls, "Boring Rust" lints, zero internal mocks, red-first gates (`scripts/verify-red`), and Small/Medium/Large test tiers.
   - [`0007-protocol-table-projections-unified-graph-topologies-and-query-algebra.md`](kb/adrs/0007-protocol-table-projections-unified-graph-topologies-and-query-algebra.md) — Protocols as fixed-schema index table projections, unified `locatable`/`quantifiable`, `idx_edge` topologies (`tree`/`dag`/`network`/`symmetric`), and dotted query algebra.
   - [`0008-truth-functional-epistemic-engine-source-tiers-and-artifact-bridge.md`](kb/adrs/0008-truth-functional-epistemic-engine-source-tiers-and-artifact-bridge.md) — Canonical `EpistemicState` lattice, primary-source tiering, double-ended meta anchoring, and Proviso + artifact digest bridge.
   - [`0009-service-daemon-topology-pluggable-stores-and-layered-artifacts.md`](kb/adrs/0009-service-daemon-topology-pluggable-stores-and-layered-artifacts.md) — Persistent `fes2 serve` daemon topology (local/remote CLI, HTTP `/mcp`, REST+SSE), per-KB `CollectionStore` backends, and layered OCR/log artifacts.
   - [`0010-collection-durability-ephemeral-retention-and-cross-collection-access-control-seams.md`](kb/adrs/0010-collection-durability-ephemeral-retention-and-cross-collection-access-control-seams.md) — Collection durability classes, ephemeral TTL retention lint, and cross-collection access control seams (`Authorizer` / `ReadScope`).
3. Check the enforced standards in [`kb/standards/`](kb/standards/), wire contracts in [`docs/json-contracts.md`](docs/json-contracts.md), and active milestone items in [`kb/backlog/`](kb/backlog/).

## Dogfooding `kb/` via `fes`

Use `fes` (never hand-edit YAML frontmatter) when querying or updating this repository's knowledge base:

```bash
fes -C kb orient --format text                     # Schema, types, relations, orient_profiles
fes -C kb queue ready --format text                # Dispatchable backlog items
fes -C kb orient dev <backlog-id> --claim <worker> # Atomically claim + load budgeted context
fes -C kb lint --summary --format text             # Must exit 0 with 0 errors, 0 warnings
```

See [`CONTRIBUTING.md`](CONTRIBUTING.md) for local build, test, clippy, and code-health check commands.

## Non-negotiable engineering rules

- **Respect user bytes:** Never parse an existing `.md` file into a struct and re-serialize its frontmatter. Every edit goes through `fes2-patch` under per-KB `flock` and whole-file `blake3` `content_hash` CAS.
- **Boring, Go-legible Rust:** Follow [`conv-boring-rust-and-small-seams`](kb/standards/conv-boring-rust-and-small-seams.md): narrow documented `pub` interfaces in `lib.rs`, `pub(crate)` internals, no `unwrap`/`expect`/`panic`/`unsafe` in library crates, functions `<= 100` lines / `<= 6` args, files `<= 600` lines.
- **Red-first & real-world tests:** No internal mocking. Prove behavioral tests fail on `merge-base` (`scripts/verify-red`) before passing on `HEAD`, and run `proptest` patch + rebuild-equivalence oracles.
- **Stop at protected pins (`scripts/protected_pins.json`):** Files classified under `guards`, `goldens`, `contract_tests`, and shrink-only `ratchets` in [`scripts/protected_pins.json`](scripts/protected_pins.json) are enforced in CI by [`scripts/check-protected-pins.py`](scripts/check-protected-pins.py) (`--verify-manifest` and `--diff <base>..<head>`). Additive hardening is welcome, but **never** delete a protected pin, remove a `#[test]` function, add `#[ignore]`, or grow a ratchet allowlist to make a change pass — stop, report the conflict to the maintainer, and wait for an explicit override (`--allow-pin-change` / `PR_ALLOW_PIN_CHANGE=1`).
- **One cycle for every change, ending in cleanup:** code, review and test, fix what they find, push the branch and open the PR, then remove the worktree. The work is not finished while its worktree is still on disk. Do the same for each later round of PR fixes. Steps: [`CONTRIBUTING.md`](CONTRIBUTING.md#the-cycle-for-every-change).
- **Serialize heavy local runs across worktrees (`scripts/heavy_lock`):** When running full workspace tests, `scripts/verify-red`, or benchmarks while other agent worktrees are active, wrap the command with `scripts/heavy_lock -- <cmd>` (kernel-released exclusive `flock` on `$XDG_CACHE_HOME/fes2/heavy.lock`, falling back to `~/.cache/fes2/heavy.lock`, automatically released on exit or crash/SIGKILL).
- **Agents are users:** Log tool usability friction (including silent workarounds and what worked well) as one file per report in [`feedback/`](feedback/README.md), redacting any real investigative subjects to `<person-a>` / `<vendor-b>`.
