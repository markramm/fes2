---
id: m3-2-conditional-state-rules-nested-schema-and-dedupe
title: "M3.2: Conditional per-state field rules, nested object sub-schemas, and open dedupe keys"
type: backlog_item
summary: "Add declarative state_requirements (per-state required fields and dotted nested paths), object sub-schema validation, and atomic open-entry dedupe key enforcement across create, patch, lint, and schema."
effort: M
kind: feature
milestone: M3
priority: high
rank: 5
status: accepted
subtask_of: m3-migration-and-production-cutover
touches:
  - fes2-model
  - fes2-index
  - fes2-engine
tracks:
  - adr-0002
  - adr-0003
tags:
  - m3
  - schema
  - validation
  - state-machine
---

# M3.2: Conditional per-state field rules, nested object sub-schemas, and open dedupe keys

## Goal

Move state-dependent field invariants and open-key deduplication into declarative `kb.yaml` v2 schemas so editorial pipelines, typed human-ask queues, and operator UIs enforce complete write-time contracts without external Python plugins.

## Scope

- **`state_requirements` in `StateMachineSpec` (`fes2-model`):** Allow each state to declare required top-level or dotted nested paths (e.g. `claim.summary`, `schedule.due_date`) and optional value-match conditions (e.g. matching record in a structured list field).
- **Nested `object` sub-schemas (`fes2-model`, `fes2-engine`):** Extend `FieldSpec` so `type: object` (and list-of-object items) can declare nested property types, `enum` options, and `required` flags validated recursively.
- **Atomic `unique_while_open` / `dedupe_key` (`fes2-engine`, `fes2-index`):** Support a schema-declared dedupe key field/path on queue or ask types; under `KbWriteLock`, refuse duplicate creates pointing at an active non-settled entry sharing the same key with structured conflict/existing-ID metadata.
- **Write vs. Lint & `fes schema` parity:** Ensure `create`, `patch`, and `lint` share one validation core and `fes schema` prints `state_requirements`, nested object shapes, and dedupe keys cleanly.

## Acceptance Criteria

- Attempting `create` or `patch` into a state missing any declared `state_requirements` field/nested path fails cleanly with structured `FieldViolation` details; adding the required fields or reverting passes both write validation and `fes lint`.
- Creating two non-settled entries with the same declared `dedupe_key` returns a structured refusal naming the existing open entry ID; once settled, a new entry may reuse the key.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
