---
id: fes2-engine
title: "fes2-engine: KbHandle boundary resolver, locked write pipeline, orient, query planner, and commit"
type: component
summary: "Single public facade enforcing library containment, per-KB write locks, whole-file blake3 CAS, persona projections, and path-scoped Git commits."
kind: crate
repo_path: "crates/fes2-engine"
owner: core
implements:
  - adr-0001
  - adr-0002
  - adr-0003
  - adr-0004
  - adr-0005
  - adr-0006
  - adr-0009
depends_on:
  - fes2-model
  - fes2-patch
  - fes2-index
  - fes2-protocols
tags:
  - crate
  - engine
  - facade
---

# `fes2-engine`

The single application chokepoint (`depends_on: [fes2-model, fes2-patch, fes2-index, fes2-protocols]`). All internal wiring stays `pub(crate)`.

## Public Seam (`src/lib.rs`)

- **`KbHandle` & Library Trust Boundary (`ADR-0003` §2, `ADR-0006` §1):** Loads `$FES2_CONFIG` (or `~/.config/fes2/config.toml`) and walk-up `.fes2-library.toml` (`library.rs`), expands `~/` in `trusted_library_files` and `[libraries.<name>]` paths, resolves explicit `FES2_LIBRARY` selection (returning `KbNotFound` with `did_you_mean` candidate library names when unknown) ahead of local `kb.yaml`/`.fes2-library.toml` discovery and `default_library`, enforces `trusted_library_files` path containment, and mints the opaque `KbHandle` required by all inner operations.
- **`Engine::execute(Request) -> Result<Outcome, FesError>`:**
  - Acquires per-KB `flock` + verifies whole-file `blake3` CAS + runs `TypeSpec` & `Protocol` validation + `fsync`/atomic `rename` + synchronous SQLite index projection on every write.
  - **Conditional State Rules, Nested Schemas & Open Dedupe (`validate.rs`, `validate_state_rules.rs`, `ops_write.rs`, `ops_schema.rs`):**
    - `validate_field_recursive` enforces nested `object.properties` (missing required subfields, undeclared nested fields unless `permissive`, `null` handling, and open/freeform `object` when `properties` is empty) and `list.items` (`list`-of-`object`, nested `select`/`ref`/`ref_list` value checks) across `create`, `patch`, `queue transition`, and `lint`.
    - `validate_state_requirements` resolves dotted paths (`resolve_dotted_path`) from `StateMachineSpec.state_requirements` for the active/target state, enforcing presence/`non_empty` and single-item `any_item_matches` predicates.
    - `check_unique_while_open` (under `KbWriteLock` in `exec_create` and `exec_patch`) and `lint_kb_unique_while_open` (in `ops_lint.rs`, emitting `duplicate_dedupe_key` findings) enforce `TypeSpec.unique_while_open` against non-settled entries via `DedupeSpec::effective_settled_states`.
    - `ops_schema.rs` (`summarize_schema_types`) formats recursive `Object{...}` and `List[...]` field summaries and projects `state_machine` and `unique_while_open` into `KbTypeSummary`.
  - Supports starter schema templates including `InitTemplate::Editorial` (`templates.rs` in `fes2-model`) with `editorial-reviser` / `editorial-fact-checker` `orient_profiles`, alongside `InitTemplate::Research` (`research-worker`, `triage`, `investigator`).
  - Executes persona-oriented UX projections (`ADR-0005`): role-profiled, word-budgeted `orient` (with 2-hop traversal, line offsets, `left_out`, and atomic `--claim`), epistemic `query` planning, `queue` workflows, `lint` (including `lint_topology.rs` `relation_topology` enforcement for `tree` `parent: dst|src` degree `<= 1` and `tree`/`dag` acyclicity over non-wikilink `idx_edge` rows within `ReadScope`, plus `duplicate_dedupe_key`), `feedback`, `migrate` (including `ops_migrate_pin.rs` for idempotent, BOM/CRLF-preserving `--pin-ids` pre-flight pinning and `ops_migrate_logs.rs` for lossless v1 `PassLog` / `WorkLog` companion ledger extraction plus `ops_migrate_schema.rs` role-profile synthesis), and Milestone 2's path-scoped `commit`.
  - Milestone 2 evolution (`[[adr-0009]]`): attaches authenticated `Principal` context on `Engine::execute`, adds `CollectionStore` storage abstraction beneath `KbHandle` for non-`.md` backends (`sqlite`, `log_stream`), and hosts a serialized write coordinator inside `EngineSession` for `fes2 serve`.
