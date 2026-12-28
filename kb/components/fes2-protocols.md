---
id: fes2-protocols
title: "fes2-protocols: checks protocol bindings and projects entries into index rows"
type: component
summary: "Validates the protocol bindings a type declares in kb.yaml and projects an entry's frontmatter into the rows the index stores; no I/O."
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

A type in `kb.yaml` can bind protocols such as `temporal`, `locatable` or `claimable`, each naming the fields that play the protocol's roles. This crate checks those bindings against the type's fields and projects an entry's frontmatter into the rows the index stores for each protocol. It depends on [[fes2-model]] and [[fes2-patch]]; the index and the engine build on it. See [[adr-0002]] and [[adr-0007]].

## What it promises

- It does no I/O. Projection takes a parsed entry and its meta records and returns rows; writing them is the index's job.
- Lint checks that need the index go through the `LintIndexLookup` trait, which [[fes2-index]] implements, so this crate never depends on the index.
- Aliases and verification rows are projected for every entry, whether or not its type binds a protocol.
- A verification record promotes an entry only when it passes the KB's epistemic policy, which can refuse a citation that points back into a KB. See [[adr-0008]].

## Where the rest of a protocol lives

[[adr-0002]] planned a Rust `Protocol` trait with one file per protocol. That was not built: a protocol is a name in `KNOWN_PROTOCOLS` plus the code that handles it in four crates. Binding structs and slot parsing are in [[fes2-model]] (`protocol_bindings/`). Tables and `--where` predicates are in [[fes2-index]] (`protocol/`, `query/`). Claims, leases, gates and queue verbs are in [[fes2-engine]] (`queue/`). Adding a protocol means touching all four.

## Layout

- `lib.rs`: validates the bindings in a schema (`validate_schema_protocols`) and evaluates `claimable` ready-gates for lint (`lint_protocol_gates`).
- `project/mod.rs`: the projection entry points.
- `project/rows.rs`: the row types, one per protocol table.
- `project/fields.rs`, `project/normalize.rs`: reading frontmatter values for a binding's slots, and turning date and address text into stored forms.
- `project/connective.rs`: graph edges from a `connective` binding.
- `project/verification.rs`: whether a verification record promotes an entry.

## Where to start reading

1. `crates/fes2-protocols/src/lib.rs`: `KNOWN_PROTOCOLS` and `validate_schema_protocols`.
2. `crates/fes2-protocols/src/project/mod.rs`: `project_entry_protocols`.
3. `crates/fes2-protocols/src/project/rows.rs`: what a projection produces.
