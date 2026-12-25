---
id: cross-kb-target-types-schema-validation
title: "Support cross-KB `kb:type` in `target_types` (or clarify KB-local validation)"
type: backlog_item
summary: "Declaring `target_types: [faction]` on a cross-KB ref field fails schema load with `SCHEMA_MISMATCH`, forcing multi-KB libraries to drop type constraints on cross-KB links."
effort: M
kind: feature
priority: high
rank: 0
status: accepted
touches:
  - fes2-model
  - fes2-engine
tags:
  - schema
  - multi-kb
  - hallway-friction
milestone: M4
---

# Support cross-KB `kb:type` in `target_types`

## Problem

During a 4-KB narrative test (`lore`, `cast`, `story`, `science`), cross-KB reference fields could not declare `target_types`:

- **Command:** `fes status` (after declaring `affiliated_with: { type: ref_list, target_types: [faction], inverse: roster }` in `cast/kb.yaml` referencing `lore` entries).
- **Observed (exit 1):**
  ```json
  {
    "error": {
      "code": "SCHEMA_MISMATCH",
      "message": "type 'character' field 'affiliated_with' references unknown target_type 'faction'",
      "retryable": false
    }
  }
  ```
- **Workaround:** Strip `target_types` completely from every cross-KB `ref` and `ref_list` field across `lore/kb.yaml`, `cast/kb.yaml`, and `story/kb.yaml`, losing schema documentation and lint validation on cross-KB edges.

## Scope

1. Allow qualified `kb:type` entries in `target_types` (e.g., `target_types: [lore:faction]`), validated at library level rather than single-KB load.
2. When an unqualified `target_type` is unknown in the current KB, emit a clearer hint noting that `target_types` is KB-local (and naming sibling KBs that declare that type, if any).
3. Document cross-KB `target_types` behavior in `fes guide schema`.

## Acceptance Criteria

- In a multi-KB library, `target_types: [<other-kb>:<type>]` loads cleanly and lints mis-typed cross-KB links.
- Unqualified unknown `target_types` produce an actionable hint mentioning KB-local scope (and matching sibling KB types when present).
- `fes guide schema` documents the cross-KB `target_types` rule with an example.
