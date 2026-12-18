---
id: graph-reachable-ignores-symmetric-relation-direction
title: graph.reachable follows only the stored direction on symmetric relations
type: backlog_item
effort: S
kind: bug
milestone: M3
priority: medium
rank: 0
status: proposed
touches:
  - fes2-index
tags:
  - graph
---

# graph.reachable follows only the stored direction on symmetric relations

## Problem

`graph.reachable(rel)` follows edges in the stored direction only, even for a relation declared symmetric (`inverse == name`, which `docs/kb-yaml-reference.md` §4 says defaults to `topology: symmetric`).

## Reproduction (main @ f7c6fb2)

`kb.yaml`: `relations: { related_events: { inverse: related_events } }`, field `related_events: { type: ref_list, inverse: related_events }`. Entry A lists `related_events: [N, ...]`.

```bash
fes query --where 'graph.reachable(related_events)=pt:A'   # total=3 (includes N)
fes query --where 'graph.reachable(related_events)=pt:N'   # total=0 (A missing)
fes query --where 'graph.upstream_of(related_events)=pt:N' # total=2 (includes A)
fes neighbors pt:N                                         # shows "incoming --related_events--> A"
```

For a symmetric relation, reachability should not depend on which side wrote the link.

## Acceptance

- For `topology: symmetric` relations, `graph.reachable`, `ancestors_of`/`descendants_of` and `upstream_of`/`downstream_of` traverse both directions (or the directional ones refuse with a clear message), honouring `graph.max_depth` and `ReadScope`.
- Tests cover a symmetric relation written on one side only.
- Related: [[m2b-graph-paths-connective-endpoints-and-schema]].
