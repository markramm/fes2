---
id: target-types-hint-for-cross-kb-types
title: "Say how to name another KB in the unknown `target_type` error"
type: backlog_item
effort: S
kind: feature
milestone: M4
priority: medium
rank: 40
status: accepted
summary: "The error for an unknown target_type does not mention the qualified kb:type form, so users drop the constraint."
touches:
  - fes2-model
  - fes2-surfaces
tags:
  - hallway-friction
  - schema
  - multi-kb
---

# Say how to name another KB in the unknown `target_type` error

## Problem

`target_types: [faction]` on a field that points at another KB fails with `references unknown target_type 'faction'`. The qualified form, `target_types: ["lore:faction"]`, loads and is linted, but neither the error nor `fes guide schema` mentions it. In a four-KB test, the user removed `target_types` from every cross-KB field instead.

## Scope

1. When an unqualified `target_type` is unknown, suggest the `<kb>:<type>` form (`validate_target_types` in `crates/fes2-model/src/schema/validate.rs`).
2. Add the qualified form, with an example, to `fes guide schema`.

## Acceptance Criteria

- The `SCHEMA_MISMATCH` error for an unknown unqualified type suggests `<kb>:<type>`.
- `fes guide schema` shows a cross-KB `target_types` example.
- Qualified types keep working as they do today.
