---
id: val-clippy-and-size-budgets
title: "Workspace Clippy denials, 600-line file cap, and crate DAG check"
type: validation
category: style
check_command: "cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && scripts/check-code-health"
pass_criteria: "Zero warnings or lint violations; no unsafe/unwrap/expect/panic/todo in library crates; all functions <= 100 lines and <= 6 parameters; all .rs files <= 600 lines; crate dependency graph matches ADR-0006."
validates:
  - adr-0006
  - fes2-model
  - fes2-patch
  - fes2-index
  - fes2-protocols
  - fes2-engine
  - fes2-surfaces
tags:
  - rust
  - lint
  - anti-sprawl
---

# Workspace Clippy denials, 600-line file cap, and crate DAG check

Enforces `[[adr-0006]]` §1–§2 mechanically on every pre-push and CI run:

1. **No panics or swallowed errors in library crates:** `unsafe_code`, `clippy::unwrap_used`, `clippy::expect_used`, `clippy::panic`, `clippy::todo`, and `unused_must_use` are denied at compile time.
2. **Exhaustive enum dispatch:** Transport adapters mapping `FesError`, `Request`, and `Outcome` forbid `_ =>` wildcard match arms.
3. **Bounded module & function size:** Functions stay `<= 100` lines and `<= 6` arguments (`clippy.toml`); `.rs` files stay `<= 600` lines (`scripts/check-code-health`).
4. **Strict crate DAG:** `fes2-surfaces` depends only on `fes2-engine` and `fes2-model`.
