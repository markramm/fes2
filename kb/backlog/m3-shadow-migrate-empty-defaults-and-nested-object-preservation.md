---
id: m3-shadow-migrate-empty-defaults-and-nested-object-preservation
title: "Shadow blocker: stop migrate from injecting empty defaults ('', ['']) and JSON-stringifying nested YAML objects"
type: backlog_item
kind: bug
status: proposed
milestone: M3
priority: high
rank: 17
effort: M
touches:
  - fes2-engine
  - fes2-model
tracks:
  - adr-0001
  - adr-0002
tags:
  - m3
  - migrate
  - shadow-trial
  - blocker
---

# Shadow blocker: stop `migrate` from injecting empty defaults (`""`, `[""]`) and JSON-stringifying nested YAML objects

## Goal

Ensure `fes migrate` preserves clean frontmatter semantics on v1 triage and operational KBs without manufacturing spurious empty values or flattening nested YAML structures into opaque JSON strings.

## Scope

1. **Omit unset optional fields instead of materializing empty defaults:**
   - During shadow migration of a 2,009-entry v1 triage KB, `fes migrate` materialized `8,256` empty scalar fields (`key: ""`) and `1,950` empty-string list elements (`key: [""]`).
   - Non-empty lists containing a single empty string (`[""]`) evaluate truthy in downstream completeness/readiness checks and add widespread diff noise across untouched entries.
   - Omit unset optional fields and empty placeholder defaults rather than injecting `""` or `[""]` into migrated frontmatter.
2. **Preserve nested YAML objects natively:**
   - During migration of the same v1 KB, `77` structured nested YAML mappings (for example `deadline: { date: ..., source: ..., lost: ... }`) were flattened and serialized as raw JSON strings (`"{...}"`) in frontmatter.
   - Preserve nested YAML mappings as structured YAML `object` values and synthesize `type: object` (with observed sub-properties where applicable) in the generated v2 `kb.yaml`.

## Acceptance Criteria

- Migrating a v1 KB with optional scalar/list fields and nested YAML maps writes zero synthetic `""` scalars or `[""]` list items.
- Nested YAML mappings survive migration as native YAML maps rather than JSON-encoded strings, and pass `fes lint` `schema_validation`.
