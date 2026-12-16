---
id: m2b-protocol-slot-lint-and-schema-visibility
title: "Protocol slot lint validation, invalid temporal/coord warnings, and fes schema/orient protocol visibility"
type: backlog_item
summary: "Validate protocol slot keys in kb.yaml, warn on invalid temporal/coord frontmatter in fes lint, display protocols in fes schema/orient, and clarify fes sync --rebuild."
effort: S
kind: feature
milestone: M2
priority: medium
rank: 7
status: accepted
touches:
  - fes2-protocols
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0002
tags:
  - m2b
  - protocols
  - lint
  - ux
---

# Protocol slot lint validation, invalid temporal/coord warnings, and `fes schema`/`orient` protocol visibility

## Goal

Close schema-validation and developer/agent UX gaps surfaced during Stage 2 Hallway Testing and Code Review of `[[m2b-1-protocol-table-projections]]` so protocol misconfigurations fail loudly rather than dropping rows silently.

## Scope

- Extend `validate_slot_references` in `fes2-protocols` to validate protocol slot keys across `temporal` (`valid_from`/`valid_until`), `quantifiable`/`financial`, `identifiable`, and `synthesizing` (`draws_on`/`hubs`/`spokes_reviewed_not_cited`).
- Emit `fes lint` warnings when `kb.yaml` declares unknown protocol slot keys or when frontmatter carries invalid `temporal` dates/intervals or out-of-range `locatable` coordinates.
- Display compiled `protocols:` bindings on types in `fes schema` (text and JSON) and `fes orient`.
- Align `fes sync --help` and add an explicit `--rebuild` flag if full-reindex invocation is needed.

## Acceptance Criteria

- Unknown protocol slot keys in `kb.yaml` and unparseable `temporal` / out-of-range `locatable` values in entry frontmatter surface deterministic findings in `fes lint`.
- `fes schema` (text + JSON) and `fes orient` include type `protocols:` bindings without breaking existing consumers.
- Automated unit and CLI integration tests verify the new warnings, `fes schema`/`orient` output, and `fes sync --help`.
