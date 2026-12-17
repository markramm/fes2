---
id: fes2-protocols
title: "fes2-protocols: Compiled Rust Protocol trait, 8 first-party protocols, and conformance harness"
type: component
summary: "Self-contained pure Protocol modules (temporal, locatable, claimable, verifiable, connective, identifiable, quantifiable/financial, synthesizing) and shared conformance tests."
kind: crate
repo_path: "crates/fes2-protocols"
owner: core
implements:
  - adr-0002
  - adr-0006
  - adr-0007
  - adr-0008
depends_on:
  - fes2-model
  - fes2-patch
tags:
  - crate
  - protocols
  - conformance
---

# `fes2-protocols`

Pure protocol definitions implementing `ADR-0002`, `ADR-0007`, and `ADR-0008` (`depends_on: [fes2-model, fes2-patch]`; no SQLite or filesystem dependency).

## Public Seam (`src/lib.rs`)

- **Read-Only Lint Lookup (`LintIndexLookup`):** Narrow trait implemented by `[[fes2-index]]` so protocol lint checks never invert the crate DAG.
- **`Protocol` Trait (4 Pure Seams per `[[adr-0007]]`):**
  1. `validate_binding(&ProtocolBinding, &TypeSpec)` & `validate_entry(&BoundSlots, &EntryView)`
  2. `table_spec() -> TableSpec` & `project_rows(&BoundSlots, &EntryView, &[MetaRecord]) -> Vec<ProtocolRow>`
  3. Typed `WhereClause` predicate / sort / aggregation descriptors consumed by `QueryPlanner`
  4. `lint_entry(&ProtocolLintContext<'_>, &ProtocolBinding) -> Vec<LintFinding>`
- **First-Party Modules (one file each, `<= 600` lines):** `temporal.rs`, `locatable.rs`, `claimable.rs`, `verifiable.rs`, `connective.rs`, `identifiable.rs`, `quantifiable.rs` (`financial` alias), `synthesizing.rs`.
- **Protocol Conformance Suite:** Reusable test harness asserting byte-immutability on index, incremental-vs.-rebuild SQLite equivalence, library isolation, and typed `FesError` refusals across every registered `Protocol`.

## Protocol Projection Engine (`src/project.rs`)

- **Pure Projection Entrypoint (`project_entry_protocols` / `project_entry_protocols_with_policy`):** Deterministically projects `ParsedEntry` + `MetaRecord` slices into `ProtocolProjections` per `[[adr-0007]]` and `[[adr-0008]]` without SQLite/filesystem access:
  - `temporal` -> `TemporalRow` (`parse_temporal_bounds` normalizing `YYYY`, `YYYY-MM`, `YYYY-MM-DD`, and RFC3339 timestamps into half-open UTC epoch `[start_s, end_excl_s)` with `end_open: true` / `i64::MAX` open-end semantics and `precision`).
  - `locatable` -> `LocationRow` (`point|address|jurisdiction|area` precision, `normalize_address` trimming trailing `,.;` and collapsing ASCII whitespace, finite `[-90, 90]` / `[-180, 180]` coordinate checks).
  - `quantifiable` (`financial` schema alias) -> `QuantityRow` (fixed-scale `value_micros: i64`, uppercase `unit`, `kind`, extensive vs. rate `summable` flag defaulting `false` for `per_diem|rate|ratio|percent|pct`, optional `as_of`/`period`/`denominator`).
  - `identifiable` -> `IdentifierRow` (uppercase whitespace-collapsed `normalized` tokens per lowercase `scheme`).
  - `synthesizing` -> `HubSpokeRow` (`spokes`/`sources`/`inputs` or default `depends_on`/`supports`, splitting cross-KB `kb:id` handles).
  - `connective` (`project_connective.rs`) -> `EdgeRow` (projects `from`/`to`, `src`/`dst`, or `endpoints` hyperedge pairs with optional `role`, `relation`, `weight`, `epistemic_role`, and `symmetric` expansion into deduplicated `source_kind = "connective"` rows carrying `via_kb` and `via_id`).
  - Universal `aliases` & `verifications` (projected unconditionally without explicit type protocol opt-in): `AliasRow` (deduplicated lowercase normalized `aliases`) and `VerificationRow` (`fresh|stale|superseded|unverified` via `evaluate_verification`). `is_promoting_verification(rec, &EpistemicPolicySpec)` enforces positive verdicts, non-empty provenance (rejecting empty `source_tier` and `source_ref`), cross-KB `<kb>:<id>` / `kb:<id>` anti-laundering via `is_kb_self_citation_ref` (while allowing external URLs and schemes like `proviso:`, `doi:`, `sha256:`), Tier `3` / unknown-tier rejection, and `kb.yaml` `epistemic.require_primary_tier` (`1A`/`1B`/`2`) enforcement.
