---
id: protocol-bindings-over-list-of-object-fields
title: Protocol bindings over list-of-object fields (claims figures and dates)
type: backlog_item
effort: S
kind: feature
milestone: M4
priority: high
rank: 0
status: accepted
touches:
  - fes2-protocols
  - fes2-index
  - fes2-model
tags:
  - protocols
---

# Protocol bindings over list-of-object fields (claims figures and dates)

## Decision (2026-12-22)

Accepted, and to be done before v0.1.0. The scope is the two remaining items below: the docs, and a lint finding when `figures`, `entries` or `slots` names a list field. On a scratch KB all three pass lint and find nothing, while `each:` finds the entry. The two open questions below stay open and are not part of this scope.

## Status (checked 2026-12-21, main @ 927d761)

The list-valued binding shipped in `e363363`. On a scratch KB, `each: claims` with a `when:` filter projects one row per matching item for `quantifiable` and `temporal`, `quantifiable.value>=200` finds the entry, and `fes` refuses a list field bound to a scalar slot (`value: claims`) with `SCHEMA_MISMATCH`.

**Remaining scope:**

1. **Docs.** `docs/kb-yaml-reference.md` §6 does not mention `each:` or `when:`, and still reads as if `entries` / `figures` / `slots` accept a list field.
2. **`figures: claims` is still silent.** Pointing `figures` at a list field passes `fes lint` with no finding and projects no rows, so `quantifiable.value>=0` returns `total=0`. The same check should cover `entries` and `slots`.

Item identity is settled in code: a row's slot is `claims[<id>]` when the item has a string `id`, otherwise `claims[<index>]`, which changes when items are reordered.

## Problem (as filed)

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

- Should a hit report which item matched?
- Parsing free-text values (`"$766 million"`, `"October 21, 2026"`): in scope, or only typed numbers and ISO dates?

## Acceptance Criteria

- A list-of-objects field projects one protocol row per matching item for `quantifiable` and `temporal`.
- Docs say plainly which shapes are supported; an unsupported shape (binding a list field to a scalar slot) is a lint error, not silent (overlaps [[m2b-protocol-slot-lint-and-schema-visibility]]).
