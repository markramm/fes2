---
id: protocol-bindings-over-list-of-object-fields
title: Protocol bindings over list-of-object fields (claims figures and dates)
type: backlog_item
effort: M
kind: feature
milestone: M4
priority: high
rank: 0
status: proposed
touches:
  - fes2-protocols
  - fes2-index
  - fes2-model
tags:
  - protocols
---

# Protocol bindings over list-of-object fields (claims figures and dates)

## Problem

Protocols bind to scalar fields. In `quantifiable`, `figures:` / `entries:` / `slots:` is a fixed list of bindings written in `kb.yaml` (`crates/fes2-protocols/src/project.rs`, `project_quantities`), not a pointer to a list field in the entry. So an entry with a variable number of facts in a list of objects cannot be projected: binding `figures: figures` to a `list` of `{value, unit, kind}` objects indexed nothing, and `quantifiable.value>=0` returned `total=0` with no lint warning.

Research and timeline KBs keep most typed facts in such lists. In a production timeline KB, each event's `claims` list carries items with `type: date | figure | quote`, a `value`, a `span` and a `source_kind`. Those dates and figures are exactly what `temporal` and `quantifiable` are for, but today they cannot reach `idx_temporal` or `idx_quantity`.

The docs ("Bind a single figure or a list under `entries` / `figures` / `slots`") read as if list fields are supported.

## Proposal

A list-valued binding form, for example:

```yaml
protocols:
  quantifiable:
    each: claims                 # list-of-objects field
    when: { type: figure }       # optional item filter
    value: value                 # paths relative to the item
    unit: unit
    kind: qualifier
  temporal:
    each: claims
    when: { type: date }
    point: value
```

Each matching item projects one row, keyed `(kb, id, slot = "claims[<item id or index>]")`, so same-row correlation and aggregations keep working. This also makes claims filterable as typed data (`quantifiable.value>=1000000`, `temporal.overlaps=2026-10` over claim dates) without a separate claims query language, which [[opt-in-claims-and-meta-on-get-and-standalone-claims-call]] deferred.

## Open questions for the maintainer

- Item identity for the slot: a declared item key (`id`) or list index (unstable under edits)?
- Should a hit report which item matched?
- Parsing free-text values (`"$766 million"`, `"October 21, 2026"`): in scope, or only typed numbers and ISO dates?

## Acceptance Criteria

- A list-of-objects field projects one protocol row per matching item for `quantifiable` and `temporal`.
- Docs say plainly which shapes are supported; an unsupported shape (binding a list field to a scalar slot) is a lint error, not silent (overlaps [[m2b-protocol-slot-lint-and-schema-visibility]]).
