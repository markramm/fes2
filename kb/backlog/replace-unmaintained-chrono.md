---
id: replace-unmaintained-chrono
title: "Replace chrono, which RustSec lists as unmaintained"
type: backlog_item
effort: M
kind: chore
priority: medium
rank: 0
status: proposed
tags:
  - dependencies
---

# Replace chrono, which RustSec lists as unmaintained

## Problem

`cargo deny` reports `chrono` as unmaintained (RUSTSEC-2026-0543, all versions, no safe upgrade). FeS2 depends on it directly in `fes2-model`, `fes2-index` and `fes2-engine` (48 uses in `src`), and through `schemars`' `chrono04` feature. The advisory is ignored in `deny.toml` so the `Dependencies` workflow can pass; that entry should not stay.

## Proposed

Replace `chrono` with `jiff` or `time`, the two alternatives the advisory names.

- Timestamps on the wire and in `.kb/meta/*.jsonl` are RFC 3339 strings. Their text must not change: the meta-format conformance vectors pin it.
- `schemars` needs a matching feature for the new type, or the schema for timestamp fields is written by hand.

## Acceptance criteria

- `chrono` is not in `Cargo.lock`.
- The RUSTSEC-2026-0543 entry is removed from `deny.toml` and the `Dependencies` workflow passes.
- Meta-format conformance tests and `docs/json-contracts.md` examples pass unchanged.
