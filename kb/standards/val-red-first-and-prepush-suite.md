---
id: val-red-first-and-prepush-suite
title: "Red-first test receipt and pre-push test suite"
type: validation
category: testing
check_command: "scripts/verify-red --check-receipt && cargo test --workspace --no-default-features"
pass_criteria: "Behavioral changes carry a verified red-on-merge-base test receipt; all tests pass, and integration tests use the real engine."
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
---

# Red-first test receipt and pre-push test suite

Enforces `[[adr-0006]]` §3–§4 before every push:

- **Red-first proof:** `scripts/verify-red <test_filter>` executes the new or updated test against `merge-base` in a disposable worktree (built in its own target directory) to confirm it compiles and fails with an assertion failure on base while passing on `HEAD`.
- **No internal mocks in integration tests:** They drive a real engine on a `TempDir` with SQLite WAL.
- **Suite:** `cargo test --workspace --no-default-features` passes. ADR-0006 planned `cargo nextest` tiers with a 5-second budget; those were not built.
