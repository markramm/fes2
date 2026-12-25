---
id: fes2-protocols
title: "fes2-protocols: protocol binding checks, gate lint, and entry projection"
type: component
summary: "Pure functions that check `protocols:` bindings in kb.yaml, lint protocol gates, and project parsed entries into typed rows. No SQLite or filesystem access."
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

The crate is a set of free functions. ADR-0002 §4 planned a Rust `Protocol` trait with one file per protocol; that was not built. A protocol is a name in `KNOWN_PROTOCOLS` plus the code that handles it in the functions below.

- **`KNOWN_PROTOCOLS`:** `temporal`, `locatable`, `claimable`, `verifiable`, `connective`, `identifiable`, `quantifiable` (with `financial` as an alias) and `synthesizing`.
- **`validate_schema_protocols(&KbSchema)`:** Checks the slot bindings of `temporal`, `locatable`, `quantifiable`/`financial` and `claimable` when the schema loads. Unknown slots on the other protocols are lint warnings, from `lint_protocol_slots.rs` in `[[fes2-engine]]`.
- **`lint_protocol_gates(...)`:** Checks an entry against its type's `claimable` ready gates (`no_unresolved_blockers` and `has_section:<Heading>`).
- **`LintIndexLookup`:** The crate's only trait. `[[fes2-index]]` implements it, so lint can read an indexed field without reversing the crate DAG.
- **`project_entry_protocols*`:** Projection, described below.

**Where the rest of a protocol lives:** Binding structs and slot parsing are in `[[fes2-model]]` (`protocol_bindings*.rs`). SQL tables and `--where` predicates are in `[[fes2-index]]`. Claims, leases, gates and queue verbs are in `[[fes2-engine]]`. Adding a protocol means touching all four crates.

## Protocol Projection Engine (`src/project.rs`)

- **Pure Projection Entrypoint (`project_entry_protocols` / `project_entry_protocols_with_policy`):** Deterministically projects `ParsedEntry` + `MetaRecord` slices into `ProtocolProjections` per `[[adr-0007]]` and `[[adr-0008]]` without SQLite/filesystem access:
  - `temporal` -> `TemporalRow` (`parse_temporal_bounds` normalizing `YYYY`, `YYYY-MM`, `YYYY-MM-DD`, and RFC3339 timestamps into half-open UTC epoch `[start_s, end_excl_s)` with `end_open: true` / `i64::MAX` open-end semantics and `precision`).
  - `locatable` -> `LocationRow` (`point|address|jurisdiction|area` precision, `normalize_address` trimming trailing `,.;` and collapsing ASCII whitespace, finite `[-90, 90]` / `[-180, 180]` coordinate checks).
  - `quantifiable` (`financial` schema alias) -> `QuantityRow` (fixed-scale `value_micros: i64`, uppercase `unit`, `kind`, extensive vs. rate `summable` flag defaulting `false` for `per_diem|rate|ratio|percent|pct`, optional `as_of`/`period`/`denominator`).
  - `identifiable` -> `IdentifierRow` (uppercase whitespace-collapsed `normalized` tokens per lowercase `scheme`).
  - `synthesizing` -> `HubSpokeRow` (`spokes`/`sources`/`inputs` or default `depends_on`/`supports`, splitting cross-KB `kb:id` handles).
  - `connective` (`project_connective.rs`) -> `EdgeRow` (projects `from`/`to`, `src`/`dst`, or `endpoints` hyperedge pairs with optional `role`, `relation`, `weight`, `epistemic_role`, and `symmetric` expansion into deduplicated `source_kind = "connective"` rows carrying `via_kb` and `via_id`).
  - Universal `aliases` & `verifications` (projected unconditionally without explicit type protocol opt-in): `AliasRow` (deduplicated lowercase normalized `aliases`) and `VerificationRow` (`fresh|stale|superseded|unverified` via `evaluate_verification`). `is_promoting_verification(rec, &EpistemicPolicySpec)` enforces positive verdicts, non-empty provenance (rejecting empty `source_tier` and `source_ref`), cross-KB `<kb>:<id>` / `kb:<id>` anti-laundering via `is_kb_self_citation_ref` (while allowing external URLs and schemes like `proviso:`, `doi:`, `sha256:`), Tier `3` / unknown-tier rejection, and `kb.yaml` `epistemic.require_primary_tier` (`1A`/`1B`/`2`) enforcement.
