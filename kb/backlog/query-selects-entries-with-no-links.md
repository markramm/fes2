---
id: query-selects-entries-with-no-links
title: query selects entries with no links
type: backlog_item
summary: "A host has to ask for every entry's neighbors to find the ones with no links."
effort: S
kind: feature
priority: low
rank: 0
status: proposed
touches:
  - fes2-surfaces
  - fes2-index
tags:
  - interop
---

# query selects entries with no links

## Problem

Found in [[spike-drive-fes2-as-an-engine-from-outside]]. Pyrite's index interface can list entries that nothing links to and that link to nothing. FeS2 cannot: a host has to page through the KB and ask for each entry's neighbors. A graph in one call is covered by [[m4-graph-snapshot-rpc-and-stage0-virtual-vaults]].

## Acceptance Criteria

- `query` can select entries with no links, counting only links from KBs the caller may read.
- It combines with other filters, paging and counts, on the CLI, RPC and MCP.
