---
id: graph-walk-reports-when-it-hits-the-visit-cap
title: Graph walks report when they hit the visit cap
type: backlog_item
summary: "A walk that reaches 50,000 entries returns a partial result with no sign that it was cut short."
effort: S
kind: bug
priority: medium
rank: 13
status: accepted
touches:
  - fes2-index
tags:
  - graph
  - doc-pass-leads
---

# Graph walks report when they hit the visit cap

## Problem

`run_bounded_bfs` in `crates/fes2-index/src/query/graph_algo.rs` stops adding entries once it has seen `MAX_GRAPH_VISITED` (50,000) of them. It then returns the partial set as if it were complete. Nothing in the result says the walk was cut short, so a caller on a large library reads a truncated neighbourhood as the whole one.

## Wanted

The walk reports that it hit the cap, and every surface that shows the result (CLI text and JSON, MCP, REST) passes that on, in the same way other bounded results already carry a `truncated` flag.

## Acceptance Criteria

- A test builds a graph larger than the cap (with the cap lowered for the test) and sees the truncation reported.
- A walk that stays under the cap reports no truncation, and its output is unchanged.
- The cap and the flag are described where the graph queries are documented.
