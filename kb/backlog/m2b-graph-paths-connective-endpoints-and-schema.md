---
id: m2b-graph-paths-connective-endpoints-and-schema
title: "Add graph.paths, connective ref_list endpoints/lint, neighbor provenance, and topology schema output"
type: backlog_item
summary: "Follow-up from m2b-3 Stage 2/3: implement bounded graph.paths, connective ref_list endpoints and slot validation, neighbor weight/via provenance, and topology visibility in fes schema."
effort: S
kind: feature
milestone: M2
priority: low
rank: 10
status: proposed
subtask_of: m2b-protocols-query-algebra-and-rest-sse
touches:
  - fes2-model
  - fes2-protocols
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0007
---

# Add graph.paths, connective ref_list endpoints/lint, neighbor provenance, and topology schema output

## Goal

Follow up on remaining >= S ergonomic and specification items surfaced during Stage 2 Hallway Testing and Code Review of `[[m2b-3-unified-idx-edge-topologies-and-graph-queries]]`.

## Scope

- Implement bounded elementary `graph.paths(...)` with explicit depth and result caps (`[[adr-0007]]` §3).
- Support single-field `ref_list` `protocols.connective.endpoints` expansion, validate `connective` slot/field/`epistemic_role` references in `validate_schema_protocols`, and reject `symmetric: true` combined with `topology: tree` or `dag`.
- Surface `connective` `weight` and `via_kb`/`via_id` provenance in `fes neighbors --json` and `graph.*` query hits.
- Display relation `topology` / `parent` / `symmetric` metadata and bound `protocols.connective` schemas in `fes schema`.

## Acceptance Criteria

- `graph.paths` computes bounded simple paths without exploding on cyclic FTM networks and honors `ReadScope`.
- `kb.yaml` validation catches invalid `connective` bindings and `symmetric` tree/dag contradictions, while `fes schema` exposes relation topology metadata.
- `fes neighbors --json` surfaces `weight` and `via` entry provenance on connective edges, covered by unit and surface parity tests.
