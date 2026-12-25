---
id: m2b-protocol-slot-lint-and-schema-visibility
title: "Protocol slot lint validation, invalid temporal/coord warnings, and fes schema/orient protocol visibility"
type: backlog_item
summary: "Validate protocol slot keys in kb.yaml, warn on invalid temporal/coord frontmatter in fes lint, display protocols in fes schema/orient, and clarify fes sync --rebuild."
effort: S
kind: feature
milestone: M4
priority: medium
rank: 41
status: done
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
subtask_of: m4-api-ui-readiness-and-public-launch
---

# Protocol slot lint validation, invalid temporal/coord warnings, and `fes schema`/`orient` protocol visibility

## Status (checked 2026-12-21, main @ 927d761)

**Shipped.** The state before this work: on a scratch KB, `fes lint` reported nothing for an unknown slot key on `temporal`, `quantifiable`, `synthesizing`, `verifiable` or `identifiable`, for `date: "not-a-date"` bound to `temporal.point`, or for `lat: "999"` bound to `locatable`. Querying `synthesizing.source` returned "unknown synthesizing protocol column" with no `synthesizing.spoke` suggestion.

**Partly shipped:** `fes schema` text marks bound fields (`date:Text (protocol: temporal)`), and `fes query --help` names some dotted `--group-by` fields.

## Goal

Close schema-validation and developer/agent UX gaps surfaced during Stage 2 Hallway Testing and Code Review of `[[m2b-1-protocol-table-projections]]` so protocol misconfigurations fail loudly rather than dropping rows silently.

## Scope

- Extend `validate_slot_references` in `fes2-protocols` to validate protocol slot keys across `temporal` (`valid_from`/`valid_until`), `quantifiable`/`financial`, `identifiable`, and `synthesizing` (`draws_on`/`hubs`/`spokes_reviewed_not_cited`).
- Emit `fes lint` warnings when `kb.yaml` declares unknown protocol slot keys, unsupported multi-slot `quantifiable`/`financial` shapes (bare list `[{...}]` or non-`entries` nested map `{ ceiling: {...} }`) that would otherwise drop rows silently, or frontmatter carrying invalid `temporal` dates/intervals or out-of-range `locatable` coordinates.
- Display compiled `protocols:` bindings on types in `fes schema` (text and JSON) and `fes orient`.
- Emit a `did_you_mean` hint (`synthesizing.spoke`) when a caller queries `synthesizing.source`, and document the dotted `group_by` allowlist in `fes query --help` and MCP `kb_query` schema descriptions.
- Align `fes sync --help` and add an explicit `--rebuild` flag if full-reindex invocation is needed.
- Also cover `verifiable` and `connective` in `validate_slot_references` so all 9 protocols have exhaustive slot validation (removing the `_ => &[]` fallback).

## Acceptance Criteria

- Unknown protocol slot keys or unsupported multi-slot `quantifiable`/`financial` shapes in `kb.yaml`, as well as unparseable `temporal` / out-of-range `locatable` values in entry frontmatter, surface deterministic findings in `fes lint`.
- `fes schema` (text + JSON) and `fes orient` include type `protocols:` bindings without breaking existing consumers.
- Querying `synthesizing.source` suggests `synthesizing.spoke` via `did_you_mean`, and `fes query --help` / MCP `kb_query` list supported dotted `group_by` targets.
- Automated unit and CLI integration tests verify the new warnings, hints, `fes schema`/`orient` output, and `fes sync --help`.
