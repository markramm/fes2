---
id: fes2-model
title: "fes2-model: Pure domain types, schema specs, interface envelopes, and FesError"
type: component
summary: "Zero-I/O leaf crate holding TypeSpec, entry/meta structs, persona request/outcome projections, and the exhaustive FesError enum."
kind: crate
repo_path: "crates/fes2-model"
owner: core
implements:
  - adr-0001
  - adr-0002
  - adr-0003
  - adr-0004
  - adr-0005
  - adr-0006
  - adr-0007
tags:
  - crate
  - model
  - contracts
---

# `fes2-model`

Leaf crate of the workspace DAG (`depends_on: []`). Holds **zero** filesystem, SQLite, Git, or network dependencies and compiles in under one second.

## Public Seam (`src/lib.rs`)

- **Domain & Schema Types:** `EntryId` (enforcing `ADR-0001` §2 ID grammar), `TypeSpec`, `FieldSpec`, `RelationSpec` (including `RelationTopology` `tree|dag|network|symmetric` and `TreeParent` `dst|src` with `effective_topology`), `StateMachineSpec`, `ProtocolBinding`, `MetaRecord`, `MetaTarget` (`Field`, `Block`, `Heading`, `Quote`).
- **Persona Interface Envelopes (`ADR-0005`):** Typed `Request` and `Outcome` structs for `orient`, `query` (including epistemic `MatchVerdict`, `searched`, `not_searched`), `get`, `section`, `neighbors`, `create`, `patch`, `move`, `delete`, `meta`, `queue`, `lint`, `commit`, `feedback`, and `migrate`.
- **Queue Workflow Contracts (`queue_workflows.rs`, `templates.rs`):** Adds typed inspection requests/outcomes (`QueueCheckReadyRequest`/`QueueCheckReadyOutcome`, `QueueReviewQueueRequest`/`QueueReviewQueueOutcome`, `QueueOldestRequest`/`QueueOldestOutcome` with `QueueOldestItem`, `QueueRetestDueRequest`/`QueueRetestDueOutcome` with `QueueParkedItem`, `QueueAsksRequest`/`QueueAsksOutcome` with `QueueAskSpec` and `QueueAskItem`), action requests/outcomes (`QueuePullNextRequest`/`QueuePullNextOutcome`, `QueueSubmitRequest`, `QueueReviewRequest`/`QueueReviewOutcome` with `ReviewVerdict::{Approved, ChangesRequested}`, `QueueParkRequest`, `QueueAbsorbRequest`), and `parked_awaiting`/`retest_after`/`ask` schema fields on `InitTemplate::{Research, Software}`.
- **Canonical Refusals:** Exhaustive `FesError` and `ErrorCode` enums carrying `retryable`, `suggestion`, `did_you_mean`, `candidate_kbs`, and per-field `FieldViolation` items.

## Query Algebra & Aggregation Contracts (`where_clause.rs`, `outcome.rs`)

- **Structured `WhereClause` & `WhereOperator` (`[[adr-0007]]` §4):** Deserializes transparently from structured `{target, op, value}` objects (snake_case operators plus symbolic aliases `=`, `!=`, `<`, `<=`, `>`, `>=`), string expressions (`TARGET>=VAL`, `IN`, `WITHIN`, `OVERLAPS`), and legacy `(field, op_val)` pairs, normalizing `.overlaps` / `.within` sugar, validating parenthesized graph target syntax (`graph.<op>(<rel1>,<rel2>)`), and rejecting unsupported operators (`==`, `~`, empty `IN []`).
- **Fixed-Point `QuantityAggregation` (`outcome.rs`):** `QueryOutcome.aggregations` maps `"<UNIT>:<kind>"` keys to `QuantityAggregation { unit, kind, count, entry_count, sum_micros, sum, avg, min_micros, min, max_micros, max }`.
