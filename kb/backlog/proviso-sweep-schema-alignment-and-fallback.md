---
id: proviso-sweep-schema-alignment-and-fallback
title: "Align fes meta sweep --from-proviso with real Proviso JSON contract and legacy fallback"
type: backlog_item
summary: "Fix proviso.rs to honor coverage.is_clean with legacy v0.2.0 fallback, accept extract VerifiedAbsence and investigate bundles, derive scope from probes/asked, and test against real Proviso JSON payloads."
effort: S
kind: bug
milestone: M2
priority: high
rank: 1
status: accepted
subtask_of: m2b-protocols-query-algebra-and-rest-sse
touches:
  - fes2-surfaces
tracks:
  - adr-0008
tags:
  - m2b
  - proviso
  - epistemics
  - bug
---

# Align `fes meta sweep --from-proviso` with real Proviso JSON contract and legacy fallback

## Goal

Fix `crates/fes2-surfaces/src/proviso.rs` so `fes meta sweep --from-proviso` works cleanly with real Proviso JSON payloads (`search --json`, `extract --grep --json`, and `investigate --json`) as specified in Proviso's `docs/evidence-contract.md` (`v1`) and `[[adr-0008]]` §4.

## Context

Comparing FeS2's `proviso.rs` against Proviso's actual serialization uncovered four mismatches:

1. **Missing `coverage.is_clean` in Proviso v0.2.0:** `Coverage.is_clean` was a Python `@property` dropped by `dataclasses.asdict()`, so Proviso v0.2.0 payloads never included `coverage.is_clean`, causing `fes meta sweep --from-proviso` to reject every real `VerifiedAbsence` while synthetic test fixtures passed. Proviso now emits `coverage.is_clean` explicitly (and `coverage` on `extract` outputs), but FeS2 should still fall back cleanly for v0.2.0 captures.
2. **Non-existent fallback keys:** `proviso.rs` checks `scope`, `source`, `query`, `note`, and `summary`, whereas real Proviso `VerifiedAbsence` emits `searched`, `query`, `probes[].source`, and `asked[].source` — causing `scope` to fall back to the raw query string.
3. **Dropped provenance metadata:** `copy_coverage_fields` drops `searched`, `probes`, `coverage.queried`, `coverage.responsive`, `coverage.cache_age_s`, and `extract` fields (`target`, `raw_sha256`, `archived`, `provenance.verbatim_text_layer`).
4. **`investigate` multi-source reports:** `investigate --json` emits `summary.is_complete` and nested `outcomes{}` rather than top-level `coverage`.

## Scope

- Update `crates/fes2-surfaces/src/proviso.rs`:
  - Honor `coverage.is_clean` when present, and compute fallback cleanliness (`!queried.is_empty() && rate_limited.is_empty() && errored.is_empty()`) when `coverage.is_clean` is absent on legacy v0.2.0 search payloads.
  - Accept `extract` `VerifiedAbsence` payloads (distinguishing them from blocked/OCR captures and preserving `target`, `raw_sha256`, `archived`, and `provenance.verbatim_text_layer`).
  - Handle `investigate` multi-source `VerifiedAbsence` bundles by requiring `summary.is_complete == true` (refusing incomplete bundles with an actionable `work-log` suggestion).
  - Derive default `scope` from `asked[0].source` / `probes[0].source` / `target` (for `extract`) / `investigated_sources` rather than raw `query`, and derive default `note` from `searched` + `not_searched`/`caveats`.
  - Preserve `searched`, `probes`, `coverage.{queried,responsive,cache_age_s}`, `raw_sha256`, and `archived` hashes inside `MetaRecord.data`.
- Update `SWEEP_PROVISO_HELP` in `crates/fes2-surfaces/src/cli_meta_args.rs` to match real Proviso JSON schemas and warn about Proviso exit codes `10`/`11` under `set -o pipefail`.
- Replace/augment synthetic fixture tests in a dedicated `crates/fes2-surfaces/tests/proviso_contract_integration.rs` (keeping `m2a_daemon_mcp_integration.rs` under the 600-line ADR-0006 ceiling) with real Proviso `search`, `extract`, `investigate`, and legacy v0.2.0 fixtures.

## Acceptance Criteria

- Real `proviso <source> ... --json` `VerifiedAbsence` payloads (both with `coverage.is_clean: true` and legacy v0.2.0 without `is_clean` when `queried` is non-empty and `rate_limited`/`errored` are empty) record `verdict = "supports_absence"` with meaningful `scope`, `note`, `searched`, `asked`, and `probes` in `.kb/meta/`.
- Real `proviso extract ... --grep ... --json` `VerifiedAbsence` payloads are accepted and retain `raw_sha256` and `archived` digests; OCR misses (`outcome: "Hit"`, `grep_matched: false`) and `AccessBlocker`/`RateLimited`/`AwaitingHuman`/`Held` payloads are rejected as sweeps.
- Real `proviso investigate ... --json` `VerifiedAbsence` reports are accepted iff `summary.is_complete == true`, and incomplete `investigate` reports are refused with an actionable `work-log` suggestion.
- `cargo clippy` and `cargo nextest` pass with zero regressions.
