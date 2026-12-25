---
id: val-red-first-and-prepush-suite
title: "Red-first test receipt and <5s Small+Medium pre-push gate"
type: validation
category: testing
check_command: "scripts/verify-red --check-receipt && cargo nextest run --profile prepush"
pass_criteria: "Behavioral changes carry a verified red-on-merge-base test receipt (or --refactor verified by cargo-mutants --in-diff); all Small and Medium tests pass in under 5 seconds with zero internal mocks."
validates:
  - adr-0006
  - fes2-model
  - fes2-patch
  - fes2-index
  - fes2-protocols
  - fes2-engine
  - fes2-surfaces
tags:
  - testing
  - red-first
  - nextest
---

# Red-first test receipt and Small+Medium pre-push gate

Enforces `[[adr-0006]]` §3–§4 before every push:

- **Red-first proof:** `scripts/verify-red <test_filter>` executes the new or updated test against `merge-base` in a disposable worktree (sharing `CARGO_TARGET_DIR`) to confirm it compiles and fails with an assertion failure on base while passing on `HEAD`.
- **Zero internal mocks:** No test mocks internal crates (`fes2-patch`, `fes2-index`, `fes2-protocols`); integration tests drive a real engine on a `TempDir` with SQLite WAL.
- **Speed budget:** Small (`<0.5s`) + Medium (`<4.0s`) `cargo nextest` suites complete inside the ~5-second pre-push budget.
