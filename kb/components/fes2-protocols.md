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
