---
id: neighbors-and-group-by-refuse-unknown-names
title: neighbors and group_by refuse unknown names
type: backlog_item
summary: A misspelled relation returns edges=0 and a misspelled group_by field counts every entry as unset.
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
touches:
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tags:
  - agent-ux
  - query
---

# neighbors and group_by refuse unknown names

## Problem

Two read calls accept a misspelled name and answer as if it were real:

- `kb_neighbors` with an unknown name in `relations` returns `edges=0`. An agent reads that as "nothing blocks this item".
- `kb_query` with an unknown `group_by` field returns one facet, `(unset)`, that counts every entry. It reads as "no entry has this field set".

The same typos are refused elsewhere, with a suggestion: `where` with `graph.reachable(blockd_by)`, `where` with an unknown field, and `group_by` with an unknown protocol column such as `locatable.contry`. [[query-errors-instead-of-silent-zero-on-unknown-targets]] (done) added the checks for `where`; these two calls were not in its list.

## Reproduction (main @ 3e0c7a5, MCP over stdio)

In a new KB from `fes init --template software`, where `i-low` has `blocked_by: [i-high]`:

```text
kb_neighbors {"id":"i-low","relations":["blocked_by"]}             -> edges=1
kb_neighbors {"id":"i-low","relations":["blockd_by"]}              -> edges=0
kb_query {"where":["graph.reachable(blockd_by)=q:i-high"]}         -> INVALID_ARGUMENT, did you mean 'blocked_by'?
kb_query {"group_by":"priorty","limit":0}                          -> facets[priorty]: (unset)=4
```

The CLI does the same with `fes neighbors i-low --relation blockd_by` and `fes query --group-by priorty --limit 0`.

## Acceptance Criteria

- An unknown relation in `kb_neighbors` and an unknown field in `group_by` return `INVALID_ARGUMENT`, with `did_you_mean` when a close name exists, over CLI, MCP and HTTP.
- Names that are declared, or that the index holds without a declaration, still work. So do inverse names such as `blocks` and the body link kinds.
- A known relation with no edges still returns `edges=0` without an error.
