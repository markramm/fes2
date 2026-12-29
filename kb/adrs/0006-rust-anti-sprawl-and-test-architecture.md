---
id: adr-0006
adr_number: "0006"
title: "Boring Rust anti-sprawl guardrails, red-first test gates, and Small/Medium/Large test tiers"
type: adr
status: accepted
date: "2026-12-16"
deciders:
  - mark
related_adrs:
  - adr-0001
  - adr-0003
  - adr-0005
tags:
  - rust
  - testing
  - quality
  - architecture
---

# ADR-0006: Boring Rust anti-sprawl guardrails and Small/Medium/Large test architecture

## Context

In AI-assisted codebases, unchecked implementation speed produces god objects (Pyrite v1's `KBService` reached 3,936 lines / 106 methods), layer leaks, silent error swallowing, and mock-heavy test suites (619 `monkeypatch` sites) that stay green while real wiring breaks. At the same time, the human architect guiding `FeS2` comes from Python, Go, and Java and requires a codebase whose module seams and public interfaces read as cleanly as Go packages.

## Decision

### 1. Six-crate Cargo DAG as compile-time layer walls

Cargo forbids circular crate dependencies. `FeS2` enforces architecture direction via six focused workspace crates: ^crate-dag

```text
fes2-surfaces  (CLI, REST+SSE, MCP, LSP — thin transport adapters ONLY)
      │
      ▼
fes2-engine    (KbHandle boundary resolver, write pipeline, orient, commit)
   │      │
   │      ▼
   │  fes2-index    (SQLite WAL index, QueryPlanner, SearchBackend, leases)
   │      │
   ▼      ▼
fes2-protocols      (pure TableSpec, validators, LintIndexLookup; NO disk/SQL)
      │
      ▼
  fes2-patch   (pure &[u8] YAML/Markdown span patcher & .kb/meta/ JSONL codec; NO disk/DB I/O)
      │
      ▼
  fes2-model   (pure domain structs, TypeSpec, Request, Outcome, FesError; NO I/O)
```

- `fes2-surfaces/Cargo.toml` does **not** depend on `rusqlite`, `fes2-index`, or `fes2-patch`: surface handlers physically cannot reach past `fes2-engine`.
- **Capability handle newtype:** `pub struct KbHandle(..)` has a private field constructible *only* by `fes2-engine`'s boundary resolver. Every inner engine, index, and protocol function accepts `&KbHandle`, never `kb_name: &str`.

### 2. "Boring Rust" subset & compiler/Clippy gates

Enforced across the workspace from commit 1 (`[workspace.lints]` + `clippy.toml` + `scripts/check-code-health`):

- **Zero silent panics or swallows in library crates:** `deny` on `unsafe_code`, `clippy::unwrap_used`, `clippy::expect_used`, `clippy::panic`, `clippy::todo`, `clippy::unimplemented`, and `unused_must_use`. Test modules (`#[cfg(test)]`) may opt in to `expect("reason")` for readable test failures.
- **Exhaustive domain matching:** `FesError`, `Request`, and `Outcome` transport mappings forbid `_ =>` wildcard catch-alls (`clippy::wildcard_enum_match_arm = "deny"` on mapping modules) so adding a variant forces compiler errors at every surface.
- **Hard size budgets:**
  - Functions: `<= 100` lines (`too-many-lines-threshold = 100` in `clippy.toml`).
  - Parameters: `<= 6` arguments (`too-many-arguments-threshold = 6`; group related parameters into typed request structs).
  - Source files: `<= 600` lines per `.rs` file (enforced by `scripts/check-code-health`), preventing god-module accumulation.
- **Go-like readability rules:**
  - Prefer plain structs, enums, and traits over custom declarative or procedural macros.
  - Pass owned domain types across module/crate boundaries; reserve lifetimes (`'a`) for localized zero-copy parsers inside `fes2-patch`.
  - Keep crate internals `pub(crate)`; every `pub` item in `*/src/lib.rs` carries a doc comment (`#![warn(missing_docs)]`), and `scripts/check-api-surface` prints any diff to `pub` signatures for human review.

### 3. High-signal testing (zero internal mocks; independent & differential oracles)

1. **No internal mocking (`mockall` banned):** Creating a real `TempDir` + SQLite WAL `TestWorld` takes `~1ms`. Tests drive the real `Engine` or compiled `fes2` binary end to end.
2. **Independent patch oracles (`proptest`):** Every `fes2-patch` property test asserts byte-equality on untouched spans **and** parses the patched document through both a YAML 1.2 parser and a strict YAML 1.1 compatibility checker.
3. **Rebuild-equivalence state-machine oracle (`proptest`):** Random sequences of `create`, `patch`, `move`, `delete`, and `meta` operations assert `canonical_dump(incremental_sqlite) == canonical_dump(fresh_rebuild_from_disk)`.
4. **Mutation signal verification (`cargo-mutants`):** `cargo mutants --in-diff` verifies that mutating changed logic actually turns at least one Small or Medium test red.

### 4. Small / Medium / Large test tiers, incremental runs, and Red-First gates

| Tier | Scope | Budget | When Run |
| :--- | :--- | :--- | :--- |
| **Small** | In-crate `#[cfg(test)]` unit & pure `proptest` (`fes2-model`, `fes2-patch`, validators, query AST—zero subprocesses) | **`< 0.5s`** | Inner edit loop; `scripts/test-changed` |
| **Medium** | `cargo nextest` integration suite against `TestWorld`: Protocol conformance matrix, rebuild-equivalence state machine, CLI/REST/MCP parity snapshots (`insta`), doc/tutorial command runner | **`< 4.0s`** | **Pre-push hook** + every PR |
| **Large** | `cargo nextest --profile large`: 28k-file corpus latency/memory benchmarks, 16-process concurrent WAL lease + `fes2 commit` stress tests, live `serve` SSE + `mcp` stdio E2E, `cargo mutants --in-diff`, and Milestone Hallway Agent Tests | **`30s – 2m`** | Scheduled / nightly + **mandatory release gate** |

- **Fast changed-only testing (`scripts/test-changed`, `< 2s`):** Maps `git diff` files to owning workspace crates + reverse dependents via `cargo metadata` and runs `cargo nextest` on only affected crates.
- **Unforgeable ~2s Red-First Gate (`scripts/verify-red <test_filter>`):** For every bugfix or behavioral change, runs the new test against `merge-base` in a disposable worktree (sharing `CARGO_TARGET_DIR`) to confirm it **compiles and fails on an assertion** on base while passing on `HEAD`, recording a receipt verified by pre-push (`--refactor` opt-out allowed only when `cargo mutants --in-diff` passes on existing tests).
- **Fast Pre-Push Hook (`~5s` total):** `cargo fmt --check` $\to$ `cargo clippy --workspace --all-targets -- -D warnings` $\to$ `scripts/check-code-health` (600-line cap + `lib.rs` API diff + `verify-red` receipt) $\to$ `cargo nextest run --profile prepush`.

## Consequences

- Architectural drift, oversized files, and swallowed errors fail compilation or pre-push in under 5 seconds.
- A non-Rust architect can audit every architectural change by reading crate `lib.rs` diffs and KB ADRs without wading through implementation noise.

## Amendment, 2026-12-29: a seventh crate that grades from outside

The workspace gains `fes2-conformance`, which runs the shared KB format conformance suite against any tool ([[conformance-runner-as-a-rust-library]]). It is not a layer. A grader that shares code with what it grades passes its bugs, so:

- it depends on no `fes2` crate, in its tests included, and no crate depends on it;
- it does not use `serde_json`, because Cargo builds a shared crate once with everyone's features, which could change the program being graded.

`scripts/check-code-health` enforces both, and fails for a crate it has no rules for. The six-crate DAG and every other rule here stand.

## Implementation Status

- **Shipped (`M1`–`M3`):** 6-crate Cargo DAG (`fes2-model` -> `fes2-surfaces`), `[workspace.lints]` (`unsafe_code = "forbid"`, `unwrap_used`/`expect_used`/`panic`/`todo`/`unimplemented`/`too_many_lines`/`too_many_arguments`/`wildcard_enum_match_arm = "deny"`), `clippy.toml` size thresholds, `scripts/check-code-health` (600-line `.rs` cap + crate DAG + forbidden external dep check), `scripts/verify-red`, zero internal mocking, real `TempDir` + SQLite WAL integration suites, and `proptest` patcher / rebuild-equivalence oracles.
- **Evolved in code:** there is no shared `TestWorld` builder; suites use real engines on a `TempDir`, with small helpers in each crate's `tests/common`.
- **Changed since:** `scripts/verify-red` no longer shares `CARGO_TARGET_DIR` between the base and the working tree. Cargo took the base's build as up to date for the working tree and tested the wrong code, so the base builds in `target/verify-red-base`.
- **Shipped since:** protected pins, `scripts/heavy_lock`, release rehearsal and macOS CI (`[[m4-protected-pins-macos-ci-release-rehearsal-and-heavy-lock]]`), and the doc-test runner (`[[m4-executable-docs-runner-and-user-kb-compat-corpus]]`).
- **Not built:** `scripts/test-changed`, `scripts/check-api-surface`, a `cargo-mutants` gate, and `cargo nextest` profiles. CI runs plain `cargo test`.
