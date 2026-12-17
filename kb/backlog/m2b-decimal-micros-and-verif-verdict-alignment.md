---
id: m2b-decimal-micros-and-verif-verdict-alignment
title: "Exact decimal-string value_micros parsing, negative verification state alignment, and projection rustdoc"
type: backlog_item
summary: "Parse decimal strings directly into value_micros above f64 integer range, reconcile eval_verification_state for resolved/negative verdicts, and add ADR-0006 §2 rustdoc."
effort: S
kind: refactor
milestone: M2
priority: low
rank: 42
status: proposed
touches:
  - fes2-protocols
  - fes2-index
tracks:
  - adr-0002
  - adr-0006
  - adr-0008
tags:
  - m2b
  - protocols
  - epistemics
subtask_of: m2b-protocols-query-algebra-and-rest-sse
---

# Exact decimal-string `value_micros` parsing, negative verification state alignment, and projection rustdoc

## Goal

Eliminate `f64` precision loss on large fixed-point quantities, align `idx_verification.state` with resolved and negative-verdict semantics, and document all public projection structs and readers per `[[adr-0006]]` §2.

## Scope

- Implement exact decimal-string parsing into `i64` `value_micros` in `fes2-protocols` so quantities exceeding `~$9B` retain exact micro-fractions when stored as YAML/JSON numbers or strings.
- Reconcile `eval_verification_state` in `fes2-protocols` for `rec.resolved` and negative `rec.verdict` values (`wrong`, `overstated`, `understated`) alongside `[[adr-0008]]` epistemic truth-functional semantics.
- Add concise ADR-0006 §2 doc comments to public protocol row structs (`TemporalRow`, `LocationRow`, `QuantityRow`, `IdentifierRow`, `AliasRow`, `HubSpokeRow`, `VerificationRow`, `ProtocolProjections`) and `SqliteIndex::query_*` readers.

## Acceptance Criteria

- Values such as `"99999999999.123456"` project exact `value_micros` without `f64` rounding drift.
- `idx_verification.state` behavior for `resolved: true` and negative verdicts matches ADR-0008 and is covered by unit + SQLite integration tests.
- All public protocol row structs and `query_*` readers carry concise rustdoc comments and `clippy`/tests pass cleanly.
