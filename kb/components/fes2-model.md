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

- **Domain & Schema Types:** `EntryId` (enforcing `ADR-0001` §2 ID grammar), `TypeSpec` (with optional `unique_while_open: Option<DedupeSpec>`), `FieldSpec` (recursive `properties` for `object` and `items: Option<Box<FieldItemSpec>>` for `list`/`ref_list`), `FieldItemSpec` (`item_type`, `options`, `target_types`, `properties`, `items`), `RelationSpec` (including `RelationTopology` `tree|dag|network|symmetric` and `TreeParent` `dst|src` with `effective_topology`), `StateMachineSpec` (including `state_requirements: BTreeMap<String, Vec<StateRequirementSpec>>`), `StateRequirementSpec` (`path`, `non_empty`, `message`, `any_item_matches`), `DedupeSpec` (`path`, `settled_states`, `effective_settled_states`), `ProtocolBinding`, `MetaRecord`, `MetaTarget` (`Field`, `Block`, `Heading`, `Quote`).
- **Schema Self-Validation (`schema_validate.rs`):** `KbSchema::validate_self` validates `version: 2`, relation topology/`parent` invariants, recursive `FieldSpec.properties` / `FieldItemSpec` shapes (non-empty `select` options, `properties` on `object` only, `items` on `list`/`ref_list` only, local/cross-KB `target_types`), `state_requirements` declared states and dotted paths, and `unique_while_open` dotted paths and `settled_states`.
- **Persona Interface Envelopes (`ADR-0005`):** Typed `Request` and `Outcome` structs for `orient`, `query` (including epistemic `MatchVerdict`, `searched`, `not_searched`), `get`, `section`, `neighbors`, `create`, `patch`, `move`, `delete`, `meta`, `queue`, `lint` (`KNOWN_LINT_RULES` including `"duplicate_dedupe_key"`), `schema` (`SchemaOutcome`, `KbTypeSummary` carrying `state_machine` and `unique_while_open`), `commit`, `feedback`, and `migrate`.
- **Canonical Refusals:** Exhaustive `FesError` and `ErrorCode` enums carrying `retryable`, `suggestion`, `did_you_mean`, `candidate_kbs`, and per-field `FieldViolation` items.

## Query Algebra & Aggregation Contracts (`where_clause.rs`, `outcome.rs`)

- **Structured `WhereClause` & `WhereOperator` (`[[adr-0007]]` §4):** Deserializes transparently from structured `{target, op, value}` objects (snake_case operators plus symbolic aliases `=`, `!=`, `<`, `<=`, `>`, `>=`), string expressions (`TARGET>=VAL`, `IN`, `WITHIN`, `OVERLAPS`), and legacy `(field, op_val)` pairs, normalizing `.overlaps` / `.within` sugar, validating parenthesized graph target syntax (`graph.<op>(<rel1>,<rel2>)`), and rejecting unsupported operators (`==`, `~`, empty `IN []`).
- **Fixed-Point `QuantityAggregation` (`outcome.rs`):** `QueryOutcome.aggregations` maps `"<UNIT>:<kind>"` keys to `QuantityAggregation { unit, kind, count, entry_count, sum_micros, sum, avg, min_micros, min, max_micros, max }`.
