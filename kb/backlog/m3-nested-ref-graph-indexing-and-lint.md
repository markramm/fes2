---
id: m3-nested-ref-graph-indexing-and-lint
title: "M3.x: Index nested ref/ref_list subfields into idx_edge and lint"
type: backlog_item
effort: M
kind: feature
milestone: M3
priority: medium
rank: 29
status: proposed
tags:
  - m3
  - schema
  - graph
---

# M3.x: Index nested ref/ref_list subfields into idx_edge and lint

## Goal

Index nested `ref` and `ref_list` values inside `object` and `list`-of-`object` fields into SQLite `idx_edge` during `sync`, so `fes lint --rule broken_link`, `relation_topology`, and `fes neighbors` traverse nested references seamlessly.

## Acceptance Criteria

- `fes2-index` `index_facets_and_links` recursively extracts nested `ref` and `ref_list` subfields into `idx_edge`.
- `fes lint --rule broken_link` and `fes neighbors` detect and traverse nested references.
- Covered by engine and index integration tests.
